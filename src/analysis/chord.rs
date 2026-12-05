//! Live adaptation of Mauch & Dixon (ISMIR 2010), §§2.2–2.5: log-frequency
//! spectrum, local whitening, harmonic-note NNLS, then chroma. Chordino is the
//! implementation reference; live rejection/smoothing are application heuristics,
//! not its offline HMM/beat/key model. See docs/input-analysis.md.
use super::{RATE, WINDOW, pitch_class};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::sync::Arc;

const FIRST_LOG: usize = 34;
const LAST_LOG: usize = 108;
const BINS: usize = (LAST_LOG - FIRST_LOG) * 3 + 1;
const FIRST_NOTE: usize = 35; // B1: includes common seven-string/drop tunings.
const NOTES: usize = 88 - FIRST_NOTE + 1;
const TYPES: [Quality; 10] = [
    Quality::Major,
    Quality::Minor,
    Quality::Seventh,
    Quality::MajorSeventh,
    Quality::MinorSeventh,
    Quality::Sus2,
    Quality::Sus4,
    Quality::Diminished,
    Quality::Augmented,
    Quality::Power,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Major,
    Minor,
    Seventh,
    MajorSeventh,
    MinorSeventh,
    Sus2,
    Sus4,
    Diminished,
    Augmented,
    Power,
}
impl Quality {
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Major => "",
            Self::Minor => "m",
            Self::Seventh => "7",
            Self::MajorSeventh => "maj7",
            Self::MinorSeventh => "m7",
            Self::Sus2 => "sus2",
            Self::Sus4 => "sus4",
            Self::Diminished => "dim",
            Self::Augmented => "aug",
            Self::Power => "5",
        }
    }
    pub fn intervals(self) -> &'static [usize] {
        match self {
            Self::Major => &[0, 4, 7],
            Self::Minor => &[0, 3, 7],
            Self::Seventh => &[0, 4, 7, 10],
            Self::MajorSeventh => &[0, 4, 7, 11],
            Self::MinorSeventh => &[0, 3, 7, 10],
            Self::Sus2 => &[0, 2, 7],
            Self::Sus4 => &[0, 5, 7],
            Self::Diminished => &[0, 3, 6],
            Self::Augmented => &[0, 4, 8],
            Self::Power => &[0, 7],
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chord {
    pub root: usize,
    pub quality: Quality,
    pub similarity: f32,
}
impl Chord {
    pub fn name(self) -> String {
        if self.quality == Quality::MinorSeventh {
            // Identical pitch classes: a short frame cannot infer the musical
            // context that distinguishes Am7 from C6 (and their transpositions).
            format!(
                "{}m7 / {}6",
                pitch_class(self.root),
                pitch_class(self.root + 3)
            )
        } else {
            format!("{}{}", pitch_class(self.root), self.quality.suffix())
        }
    }
}

pub(super) struct Recognizer {
    fft: Arc<dyn Fft<f32>>,
    work: Vec<Complex32>,
    scratch: Vec<Complex32>,
    window: [f32; WINDOW],
    kernel: Vec<Vec<(usize, f32)>>,
    dictionary: Vec<[f32; BINS]>,
    gram: Vec<f32>,
    neighborhood: [f32; 19],
    pending: Option<(usize, Quality)>,
    stable: u32,
    smoothed: [f32; 12],
    smoothed_independent: [f32; 12],
}
impl Recognizer {
    pub(super) fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(WINDOW);
        let scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
        // Integrate cosine interpolation on both scales. Sparse kernels are
        // prepared once, never calculated in the real-time audio callback.
        let bin_hz = RATE as f32 / WINDOW as f32;
        let kernel = (0..BINS)
            .map(|bin| {
                let centre = hz(FIRST_LOG as f32 + bin as f32 / 3.0);
                let lo = centre * 2.0_f32.powf(-1.0 / 36.0);
                let hi = centre * 2.0_f32.powf(1.0 / 36.0);
                let start = ((lo / bin_hz).floor() as usize).saturating_sub(1).max(1);
                let end = ((hi / bin_hz).ceil() as usize + 1).min(WINDOW / 2 - 1);
                (start..=end)
                    .filter_map(|index| {
                        let mut weight = 0.0;
                        for step in 0..32 {
                            let fraction = -1.0 + (step as f32 + 0.5) / 16.0;
                            let frequency = (index as f32 + fraction) * bin_hz;
                            if frequency <= 0.0 {
                                continue;
                            }
                            let pitch_distance = 36.0 * (frequency / centre).log2();
                            if pitch_distance.abs() < 1.0 {
                                let linear = 0.5 + 0.5 * (std::f32::consts::PI * fraction).cos();
                                let log = 0.5 + 0.5 * (std::f32::consts::PI * pitch_distance).cos();
                                weight += linear * log / ((2.0_f32.ln() / 36.0) * frequency)
                                    * bin_hz
                                    / 16.0;
                            }
                        }
                        (weight > 1e-8).then_some((index, weight))
                    })
                    .collect()
            })
            .collect();
        let dictionary: Vec<[f32; BINS]> = (0..NOTES)
            .map(|note| {
                let mut profile = [0.0; BINS];
                for harmonic in 1..=20 {
                    let centre = 3.0
                        * ((FIRST_NOTE + note - FIRST_LOG) as f32
                            + 12.0 * (harmonic as f32).log2());
                    for (bin, value) in profile.iter_mut().enumerate() {
                        let distance = (bin as f32 - centre) / 1.5;
                        if distance.abs() < 1.0 {
                            *value += (0.5 + 0.5 * (std::f32::consts::PI * distance).cos())
                                * 0.7_f32.powi(harmonic - 1);
                        }
                    }
                }
                let sum: f32 = profile.iter().sum();
                for value in &mut profile {
                    *value /= sum.max(1e-10);
                }
                profile
            })
            .collect();
        let gram = (0..NOTES * NOTES)
            .map(|index| {
                dictionary[index / NOTES]
                    .iter()
                    .zip(&dictionary[index % NOTES])
                    .map(|(a, b)| a * b)
                    .sum()
            })
            .collect();
        let mut neighborhood =
            std::array::from_fn(|i| 0.54 - 0.46 * (std::f32::consts::TAU * i as f32 / 18.0).cos());
        let sum: f32 = neighborhood.iter().sum();
        for value in &mut neighborhood {
            *value /= sum;
        }
        Self {
            fft,
            scratch,
            work: vec![Complex32::default(); WINDOW],
            window: std::array::from_fn(|i| {
                0.54 - 0.46 * (std::f32::consts::TAU * i as f32 / (WINDOW - 1) as f32).cos()
            }),
            kernel,
            dictionary,
            gram,
            neighborhood,
            pending: None,
            stable: 0,
            smoothed: [0.0; 12],
            smoothed_independent: [0.0; 12],
        }
    }
    pub(super) fn reset(&mut self) {
        self.pending = None;
        self.stable = 0;
        self.smoothed.fill(0.0);
        self.smoothed_independent.fill(0.0);
    }
    pub(super) fn detect(
        &mut self,
        input: &[f32; WINDOW],
        reference: f32,
    ) -> (Option<Chord>, [f32; 12]) {
        let mean = input.iter().sum::<f32>() / WINDOW as f32;
        for (i, bin) in self.work.iter_mut().enumerate() {
            *bin = Complex32::new((input[i] - mean) * self.window[i], 0.0);
        }
        self.fft
            .process_with_scratch(&mut self.work, &mut self.scratch);
        let magnitude: [f32; WINDOW / 2] =
            std::array::from_fn(|i| self.work[i].norm() / WINDOW as f32);
        let spectrum: [f32; BINS] = std::array::from_fn(|i| {
            self.kernel[i]
                .iter()
                .map(|&(bin, weight)| magnitude[bin] * weight)
                .sum()
        });
        let shift = 36.0 * (reference / 440.0).log2();
        let tuned: [f32; BINS] = std::array::from_fn(|i| {
            let position = (i as f32 + shift).clamp(0.0, (BINS - 1) as f32);
            let index = position as usize;
            spectrum[index] * (1.0 - position.fract())
                + spectrum[(index + 1).min(BINS - 1)] * position.fract()
        });
        let floor = tuned.iter().copied().fold(0.0_f32, f32::max).max(1e-8) * 0.01;
        // Chordino uses a HALF-octave smoother, then smooths each bin's
        // squared residual from its OWN local mean. A full octave and a shared
        // centre mean can mask a quiet third beside a strong root/fifth.
        let mean: [f32; BINS] = std::array::from_fn(|bin| {
            let centre = bin.clamp(9, BINS - 10);
            tuned[centre - 9..=centre + 9]
                .iter()
                .zip(self.neighborhood)
                .map(|(a, b)| a * b)
                .sum()
        });
        let residual: [f32; BINS] = std::array::from_fn(|i| (tuned[i] - mean[i]).powi(2));
        let whitened: [f32; BINS] = std::array::from_fn(|bin| {
            let centre = bin.clamp(9, BINS - 10);
            let variance: f32 = residual[centre - 9..=centre + 9]
                .iter()
                .zip(self.neighborhood)
                .map(|(a, b)| a * b)
                .sum();
            (tuned[bin] - mean[bin]).max(0.0) / variance.sqrt().max(floor).powf(0.7)
        });
        let (activation, fit) = self.nnls(&whitened);
        // Undo dictionary L1 normalization to recover fundamental-strength
        // units before comparing notes from different octaves.
        let notes: [f32; NOTES] = std::array::from_fn(|note| {
            let fundamental = (FIRST_NOTE + note - FIRST_LOG) * 3;
            activation[note] * self.dictionary[note][fundamental]
        });
        let mut cleaned = notes;
        for note in 0..NOTES {
            let mut allowance = 0.0_f32;
            for (parent, &parent_strength) in notes.iter().enumerate().take(note) {
                let centre = (FIRST_NOTE + parent - FIRST_LOG) * 3;
                if tuned[centre - 1..=centre + 1]
                    .iter()
                    .copied()
                    .fold(0.0_f32, f32::max)
                    < floor * 3.0
                {
                    continue;
                }
                let ratio = 2.0_f32.powf((note - parent) as f32 / 12.0);
                let harmonic = ratio.round() as i32;
                if !(3..=10).contains(&harmonic) || matches!(harmonic, 4 | 8) {
                    continue;
                }
                if (12.0 * (ratio / harmonic as f32).log2()).abs() > 0.35 {
                    continue;
                }
                // Conservative novelty check: a weak upper NNLS activation
                // inside an existing bass note's harmonic allowance is not
                // independent evidence for adding a chord tone. Real notes
                // outside that harmonic series are unaffected.
                allowance = allowance.max(parent_strength * 0.7_f32.powi(harmonic - 1));
            }
            cleaned[note] = (notes[note] - allowance).max(0.0);
        }
        let mut chroma = [0.0_f32; 12];
        let mut independent = [0.0_f32; 12];
        for (note, amplitude) in notes.into_iter().enumerate() {
            // Reference's Hann treble window (A0–G#7), not a flat folding of
            // bass noise and high partials into equally weighted pitch classes.
            let midi = FIRST_NOTE + note;
            let weight = (std::f32::consts::PI * (midi as f32 - 20.5) / 84.0)
                .sin()
                .powi(2);
            chroma[midi % 12] += amplitude * weight;
            independent[midi % 12] += cleaned[note] * weight;
        }
        let maximum = chroma.iter().copied().fold(0.0_f32, f32::max);
        if maximum > 0.0 {
            for value in &mut chroma {
                *value /= maximum;
            }
            for value in &mut independent {
                *value /= maximum;
            }
        }
        for (smoothed, value) in self.smoothed.iter_mut().zip(chroma) {
            *smoothed += 0.4 * (value - *smoothed);
        }
        for (smoothed, value) in self.smoothed_independent.iter_mut().zip(independent) {
            *smoothed += 0.4 * (value - *smoothed);
        }
        chroma = self.smoothed;
        independent = self.smoothed_independent;
        let maximum = chroma.iter().copied().fold(0.0_f32, f32::max);
        if maximum > 0.0 {
            for x in &mut chroma {
                *x /= maximum;
            }
            for x in &mut independent {
                *x /= maximum;
            }
        }
        let candidate = if fit >= 0.35 {
            classify(&chroma, &independent)
        } else {
            None
        };
        let key = candidate.map(|chord| (chord.root, chord.quality));
        if key.is_some() && key == self.pending {
            self.stable += 1;
        } else {
            self.pending = key;
            self.stable = 1;
        }
        let displayed = candidate.map_or(independent, |chord| {
            chord_evidence(&chroma, &independent, chord.root, chord.quality)
        });
        (candidate.filter(|_| self.stable >= 2), displayed)
    }
    /// Bounded cyclic coordinate descent for the convex NNLS objective. The
    /// solver differs from Chordino's Lawson–Hanson implementation, not the
    /// non-negative harmonic-mixture model. Work never grows with input length.
    fn nnls(&self, spectrum: &[f32; BINS]) -> ([f32; NOTES], f32) {
        let mut gradient: [f32; NOTES] = std::array::from_fn(|i| {
            self.dictionary[i]
                .iter()
                .zip(spectrum)
                .map(|(a, b)| a * b)
                .sum()
        });
        let mut x = [0.0_f32; NOTES];
        // Chordino's significant-note shortlist requires fundamental-band
        // evidence. Do not invent virtual low notes solely from upper partials.
        let supported: [bool; NOTES] = std::array::from_fn(|note| {
            let centre = (FIRST_NOTE + note - FIRST_LOG) * 3;
            spectrum[centre - 1..=centre + 1].iter().any(|&x| x > 0.0)
        });
        for _ in 0..48 {
            let mut largest = 0.0_f32;
            for note in 0..NOTES {
                if !supported[note] {
                    continue;
                }
                let next =
                    (x[note] + gradient[note] / self.gram[note * NOTES + note].max(1e-10)).max(0.0);
                let delta = next - x[note];
                x[note] = next;
                largest = largest.max(delta.abs());
                if delta != 0.0 {
                    for (i, value) in gradient.iter_mut().enumerate() {
                        *value -= self.gram[i * NOTES + note] * delta;
                    }
                }
            }
            if largest < 1e-4 {
                break;
            }
        }
        let mut residual = 0.0;
        let mut energy = 0.0;
        for (bin, &observed) in spectrum.iter().enumerate() {
            let modeled: f32 = x
                .iter()
                .enumerate()
                .map(|(note, value)| value * self.dictionary[note][bin])
                .sum();
            residual += (observed - modeled).powi(2);
            energy += observed.powi(2);
        }
        (x, (1.0 - residual / energy.max(1e-10)).clamp(0.0, 1.0))
    }
}

fn hz(midi: f32) -> f32 {
    440.0 * 2.0_f32.powf((midi - 69.0) / 12.0)
}

fn chord_evidence(
    chroma: &[f32; 12],
    independent: &[f32; 12],
    root: usize,
    quality: Quality,
) -> [f32; 12] {
    std::array::from_fn(|note| {
        if quality.intervals().contains(&((note + 12 - root) % 12)) {
            chroma[note]
        } else {
            independent[note]
        }
    })
}

fn classify(chroma: &[f32; 12], independent: &[f32; 12]) -> Option<Chord> {
    if chroma.iter().filter(|&&x| x >= 0.18).count() < 2 {
        return None;
    }
    let mut best = None;
    let mut runner_up = 0.0_f32;
    for root in 0..12 {
        for quality in TYPES {
            let tones = quality.intervals();
            // Require independent evidence for an extension, rather than a
            // residual overtone. Do not erase ordinary chord fifths that may
            // legitimately coincide with a bass note's third harmonic.
            if tones.len() == 4 {
                let extension = (root + tones[3]) % 12;
                if independent[extension] < 0.16 || independent[extension] < 0.5 * chroma[extension]
                {
                    continue;
                }
            }
            let evidence = chord_evidence(chroma, independent, root, quality);
            if independent
                .iter()
                .enumerate()
                .any(|(note, &value)| !tones.contains(&((note + 12 - root) % 12)) && value >= 0.35)
            {
                continue;
            }
            let energy: f32 = evidence.iter().map(|x| x * x).sum();
            if energy < 1e-8 {
                continue;
            }
            if tones.iter().any(|&step| chroma[(root + step) % 12] < 0.16) {
                continue;
            }
            // A weak fifth beside one strong note is often residual harmonic
            // energy, not a second played string. Two-note chords need balanced
            // evidence; the NNLS front end cannot perfectly model every timbre.
            if quality == Quality::Power
                && (tones.iter().any(|&step| chroma[(root + step) % 12] < 0.4)
                    || chroma[(root + 3) % 12].max(chroma[(root + 4) % 12]) >= 0.1)
            {
                continue;
            }
            let sum: f32 = tones.iter().map(|&step| chroma[(root + step) % 12]).sum();
            let covered: f32 = tones
                .iter()
                .map(|&step| chroma[(root + step) % 12].powi(2))
                .sum();
            // Score energy coverage, not L1 mass: many tiny residual partials
            // must not disqualify a triad and force an added seventh instead.
            if covered / energy < 0.9 {
                continue;
            }
            let similarity = sum / (tones.len() as f32 * energy).sqrt();
            let chord = Chord {
                root,
                quality,
                similarity,
            };
            if best.is_none_or(|best: Chord| similarity > best.similarity) {
                runner_up = best.map_or(0.0, |best| best.similarity).max(runner_up);
                best = Some(chord);
            } else {
                runner_up = runner_up.max(similarity);
            }
        }
    }
    best.filter(|best| best.similarity >= 0.78 && best.similarity - runner_up >= 0.035)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn residual_harmonics_are_not_independent_seventh_evidence() {
        let mut chroma = [0.0; 12];
        for note in [0, 4, 7, 11] {
            chroma[note] = 1.0;
        }
        let mut independent = chroma;
        independent[11] = 0.0;
        assert_eq!(
            classify(&chroma, &independent).map(|c| (c.root, c.quality)),
            Some((0, Quality::Major))
        );
        assert_eq!(
            classify(&chroma, &chroma).map(|c| (c.root, c.quality)),
            Some((0, Quality::MajorSeventh))
        );
    }
    #[test]
    fn a_quiet_independent_root_must_not_be_ignored_for_a_diminished_triad() {
        let mut chroma = [0.0; 12];
        for (note, value) in [(9, 0.51), (1, 1.0), (4, 0.71), (7, 0.95)] {
            chroma[note] = value;
        }
        assert_eq!(
            classify(&chroma, &chroma).map(|c| (c.root, c.quality)),
            Some((9, Quality::Seventh))
        );
    }
    #[test]
    fn nnls_requires_fundamental_band_evidence() {
        let recognizer = Recognizer::new();
        let note = 5;
        let mut spectrum = recognizer.dictionary[note];
        let centre = (FIRST_NOTE + note - FIRST_LOG) * 3;
        spectrum[centre - 1..=centre + 1].fill(0.0);
        let (activation, _) = recognizer.nnls(&spectrum);
        assert_eq!(activation[note], 0.0);
    }
    #[test]
    fn ambiguous_pitch_sets_do_not_force_a_root_or_chord_quality() {
        for notes in [&[0, 2, 7][..], &[0, 4, 8][..], &[0][..], &[0, 1, 6][..]] {
            let mut chroma = [0.0; 12];
            for &note in notes {
                chroma[note] = 1.0;
            }
            assert_eq!(classify(&chroma, &chroma), None, "{notes:?}");
        }
    }
    #[test]
    fn harmonic_dictionary_is_nonnegative_and_normalized() {
        let detector = Recognizer::new();
        for profile in &detector.dictionary {
            assert!(profile.iter().all(|&x| x >= 0.0));
            assert!((profile.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        }
        let expected: [f32; NOTES] =
            std::array::from_fn(|i| if [5, 9, 12].contains(&i) { 1.0 } else { 0.0 });
        let spectrum = std::array::from_fn(|bin| {
            expected
                .iter()
                .enumerate()
                .map(|(i, x)| x * detector.dictionary[i][bin])
                .sum()
        });
        let (actual, fit) = detector.nnls(&spectrum);
        assert!(fit > 0.999);
        for (a, b) in actual.iter().zip(expected) {
            assert!((a - b).abs() < 0.01);
        }
    }
}
