use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::{
    f32::consts::{PI, TAU},
    sync::{Arc, OnceLock},
};

const WINDOW: usize = 4096;
pub const LATENCY_FRAMES: usize = 1536;
const HOP: usize = 256;
const NYQUIST: usize = WINDOW / 2;
const CENTER: usize = WINDOW - LATENCY_FRAMES / 2;
const ZERO: Complex32 = Complex32::new(0.0, 0.0);
const PHASE_PER_BIN: f32 = TAU * HOP as f32 / WINDOW as f32;
type StereoBin = [Complex32; 2];

struct Transforms {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
}

fn transforms() -> &'static Transforms {
    static TRANSFORMS: OnceLock<Transforms> = OnceLock::new();
    TRANSFORMS.get_or_init(|| {
        let mut planner = FftPlanner::new();
        Transforms {
            forward: planner.plan_fft_forward(WINDOW),
            inverse: planner.plan_fft_inverse(WINDOW),
        }
    })
}

/// Phase-locked spectral peak shifting, after Laroche and Dolson,
/// "New phase-vocoder techniques for real-time pitch-shifting", section 2.
/// https://www.ece.uvic.ca/~peterd/48409/Dobson1999.pdf
pub struct PitchShift {
    ratio: f32,
    mix: f32,
    cursor: usize,
    input: Vec<[f32; 2]>,
    output: Vec<[f32; 2]>,
    analysis: Vec<f32>,
    synthesis: Vec<f32>,
    work: Vec<Complex32>,
    scratch: Vec<Complex32>,
    spectrum: Vec<StereoBin>,
    previous: Vec<StereoBin>,
    shifted: Vec<StereoBin>,
    power: Vec<f32>,
    peaks: Vec<usize>,
    rotations: Vec<f32>,
    previous_energy: f32,
}

impl PitchShift {
    /// The shifter delays mixed audio by 1536 samples. Zero shift and dry-only
    /// settings return None so the caller can pass through immediately.
    pub fn new(semitones: f32, octaves: f32, mix: f32) -> Option<Self> {
        let shift = octaves.clamp(-2.0, 2.0) + semitones.clamp(-12.0, 12.0) / 12.0;
        let mix = mix.clamp(0.0, 1.0);
        if !shift.is_finite() || !mix.is_finite() || shift == 0.0 || mix == 0.0 {
            return None;
        }
        let fft = transforms();
        let analysis: Vec<_> = (0..WINDOW).map(|i| hann(i, WINDOW)).collect();
        // Use only the end of the analysis frame for overlap-add to keep
        // the playback delay short while resolving the lower guitar notes.
        let mut synthesis: Vec<_> = (0..LATENCY_FRAMES)
            .map(|i| hann(i, LATENCY_FRAMES))
            .collect();
        for i in 0..HOP {
            let overlaps = (i..LATENCY_FRAMES).step_by(HOP);
            let sum: f32 = overlaps
                .clone()
                .map(|n| analysis[WINDOW - LATENCY_FRAMES + n] * synthesis[n])
                .sum();
            for n in overlaps {
                synthesis[n] /= sum * WINDOW as f32;
            }
        }
        Some(Self {
            ratio: shift.exp2(),
            mix,
            cursor: 0,
            input: vec![[0.0; 2]; WINDOW],
            output: vec![[0.0; 2]; WINDOW],
            analysis,
            synthesis,
            work: vec![ZERO; WINDOW],
            scratch: vec![
                ZERO;
                fft.forward
                    .get_inplace_scratch_len()
                    .max(fft.inverse.get_inplace_scratch_len())
            ],
            spectrum: vec![[ZERO; 2]; NYQUIST + 1],
            previous: vec![[ZERO; 2]; NYQUIST + 1],
            shifted: vec![[ZERO; 2]; NYQUIST + 1],
            power: vec![0.0; NYQUIST + 1],
            peaks: Vec::with_capacity(NYQUIST),
            rotations: vec![0.0; NYQUIST + 1],
            previous_energy: 0.0,
        })
    }

    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        for frame in frames {
            let i = self.cursor;
            let dry = self.input[(i + WINDOW - LATENCY_FRAMES) % WINDOW];
            self.input[i] = *frame;
            let wet = std::mem::take(&mut self.output[i]);
            *frame = std::array::from_fn(|ch| dry[ch] * (1.0 - self.mix) + wet[ch] * self.mix);
            self.cursor = (i + 1) % WINDOW;
            if self.cursor % HOP == 0 {
                self.render_window();
            }
        }
    }

    fn render_window(&mut self) {
        let fft = transforms();
        for i in 0..WINDOW {
            let [left, right] = self.input[(self.cursor + i) % WINDOW];
            // Zero-phase windowing keeps neighboring bins coherent when interpolated.
            self.work[(i + WINDOW - CENTER) % WINDOW] =
                Complex32::new(left, right) * self.analysis[i];
        }
        fft.forward
            .process_with_scratch(&mut self.work, &mut self.scratch);

        // Pack stereo into a single complex FFT, then recover each real spectrum.
        for k in 1..NYQUIST {
            let a = self.work[k];
            let b = self.work[WINDOW - k].conj();
            let spectrum = [(a + b) * 0.5, (a - b) * Complex32::new(0.0, -0.5)];
            self.power[k] = spectrum[0].norm_sqr() + spectrum[1].norm_sqr();
            self.spectrum[k] = spectrum;
        }
        self.shift_peaks();

        for k in 1..NYQUIST {
            let [left, right] = self.shifted[k];
            let imaginary_right = Complex32::i() * right;
            self.work[k] = left + imaginary_right;
            self.work[WINDOW - k] = (left - imaginary_right).conj();
        }
        for k in [0, NYQUIST] {
            self.work[k] = Complex32::new(2.0 * self.shifted[k][0].re, 2.0 * self.shifted[k][1].re);
        }
        fft.inverse
            .process_with_scratch(&mut self.work, &mut self.scratch);
        for i in 0..LATENCY_FRAMES {
            let out = &mut self.output[(self.cursor + i) % WINDOW];
            let frame = self.work[(i + WINDOW - LATENCY_FRAMES / 2) % WINDOW] * self.synthesis[i];
            out[0] += frame.re;
            out[1] += frame.im;
        }
    }

    fn shift_peaks(&mut self) {
        self.shifted.fill([ZERO; 2]);
        self.peaks.clear();
        let floor = 1e-5 * self.power.iter().copied().fold(0.0, f32::max);
        for k in 1..NYQUIST {
            if self.power[k] > floor
                && self.power[k] > self.power[k - 1]
                && self.power[k] >= self.power[k + 1]
            {
                self.peaks.push(k);
            }
        }

        let energy: f32 = self.power.iter().sum();
        if energy > self.previous_energy * 4.0 {
            // A new attack establishes its own phase instead of inheriting the tail.
            self.rotations.fill(0.0);
        }
        let mut start = 1;
        let mut rotation = self
            .peaks
            .first()
            .map(|&peak| self.rotations[peak])
            .unwrap_or(0.0);
        for (i, &peak) in self.peaks.iter().enumerate() {
            let next = self.peaks.get(i + 1).copied();
            let end = next.map_or(NYQUIST, |next| (peak + next) / 2 + 1);
            let next_rotation = next.map(|next| self.rotations[next]).unwrap_or(0.0);

            // Estimate the fractional peak position from its phase advance.
            // Summing the inter-frame products keeps both channels phase-locked.
            let [left, right] = self.spectrum[peak];
            let [previous_left, previous_right] = self.previous[peak];
            let advance = (left * previous_left.conj() + right * previous_right.conj()).arg();
            let expected = peak as f32 * PHASE_PER_BIN;
            let residual = (advance - expected + PI).rem_euclid(TAU) - PI;
            let frequency = peak as f32 + (residual / PHASE_PER_BIN).clamp(-0.5, 0.5);
            let shift = (self.ratio - 1.0) * frequency;
            let corrected = (rotation + shift * PHASE_PER_BIN).rem_euclid(TAU);
            let phase = Complex32::from_polar(1.0, corrected);
            let offset = shift.floor() as isize;
            let fraction = shift - offset as f32;
            self.rotations[start..end].fill(corrected);
            if frequency * self.ratio < NYQUIST as f32 {
                for k in start..end {
                    let bin = self.spectrum[k].map(|sample| sample * phase);
                    let dest = k as isize + offset;
                    add_bin(&mut self.shifted, dest, bin, 1.0 - fraction);
                    add_bin(&mut self.shifted, dest + 1, bin, fraction);
                }
            }
            start = end;
            rotation = next_rotation;
        }
        self.previous_energy = energy;
        std::mem::swap(&mut self.previous, &mut self.spectrum);
    }
}

fn hann(index: usize, length: usize) -> f32 {
    0.5 - 0.5 * (TAU * index as f32 / length as f32).cos()
}

fn add_bin(spectrum: &mut [StereoBin], index: isize, bin: StereoBin, weight: f32) {
    // A lobe that crosses DC contributes to its conjugate mirror. Bins above
    // Nyquist are discarded instead of folding back into the audible spectrum.
    if let Some(target) = spectrum.get_mut(index.unsigned_abs()) {
        for (out, component) in target.iter_mut().zip(bin) {
            *out += if index < 0 {
                component.conj()
            } else {
                component
            } * weight;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    fn oscillator(hz: f64, i: usize) -> f64 {
        (std::f64::consts::TAU * hz / RATE * i as f64).sin()
    }

    fn amplitude(frames: &[[f32; 2]], channel: usize, hz: f64) -> f64 {
        let (sin, cos) = frames
            .iter()
            .enumerate()
            .fold((0.0, 0.0), |(sin, cos), (i, frame)| {
                let (a, b) = (std::f64::consts::TAU * hz / RATE * i as f64).sin_cos();
                (
                    sin + f64::from(frame[channel]) * a,
                    cos + f64::from(frame[channel]) * b,
                )
            });
        2.0 * sin.hypot(cos) / frames.len() as f64
    }

    #[test]
    fn shifts_multiple_simultaneous_notes_without_losing_the_low_strings() {
        let chord = [82.4069, 110.0, 164.8138, 246.9417, 329.6276];
        let input: Vec<_> = (0..72_000)
            .map(|i| {
                let left = chord.map(|hz| oscillator(hz, i)).into_iter().sum::<f64>() as f32 * 0.15;
                [left, -0.5 * left]
            })
            .collect();
        for semitones in [-12.0_f32, -5.0, 7.0, 12.0] {
            let mut shifter = PitchShift::new(semitones, 0.0, 1.0).unwrap();
            let mut frames = input.clone();
            for block in frames.chunks_mut(128) {
                shifter.process(block);
            }
            let frames = &frames[24_000..];
            let ratio = (f64::from(semitones) / 12.0).exp2();
            for hz in chord {
                let level = amplitude(frames, 0, hz * ratio);
                assert!(level > 0.075, "{semitones:+} semitones at {hz} Hz: {level}");
            }
            assert!(
                frames
                    .iter()
                    .all(|[left, right]| (left + 2.0 * right).abs() < 1e-5)
            );
        }
    }

    #[test]
    fn sustained_tone_has_little_modulation_or_dry_bleed() {
        let hz = 196.0;
        let ratio = (7.0_f64 / 12.0).exp2();
        let mut frames: Vec<_> = (0..72_000)
            .map(|i| [oscillator(hz, i) as f32, 0.0])
            .collect();
        PitchShift::new(7.0, 0.0, 1.0).unwrap().process(&mut frames);
        let frames = &frames[24_000..];
        let shifted = amplitude(frames, 0, hz * ratio);
        let power = frames
            .iter()
            .map(|frame| f64::from(frame[0]).powi(2))
            .sum::<f64>()
            / frames.len() as f64;
        assert!(shifted > 0.85, "{shifted}");
        assert!(shifted.powi(2) / (2.0 * power) > 0.99);
        assert!(amplitude(frames, 1, hz * ratio) < 1e-6);
    }

    #[test]
    fn discards_frequencies_that_shift_above_nyquist() {
        let mut frames: Vec<_> = (0..72_000)
            .map(|i| [oscillator(17_000.0, i) as f32, 0.0])
            .collect();
        PitchShift::new(0.0, 1.0, 1.0).unwrap().process(&mut frames);
        assert!(frames[24_000..].iter().all(|frame| frame[0].abs() < 1e-3));
    }
}
