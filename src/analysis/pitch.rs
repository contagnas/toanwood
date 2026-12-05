//! YIN cumulative-mean-normalized difference, first thresholded trough, and
//! parabolic refinement: de Cheveigné & Kawahara (JASA, 2002), steps 2–5.
use super::{PITCH_WINDOW, RATE};

const MAX_LAG: usize = RATE / 45;
const MIN_LAG: usize = RATE / 1400;
const FILTER: usize = 33;
#[derive(Clone, Copy, Debug)]
pub struct Pitch {
    pub hz: f32,
    pub midi: i32,
    pub cents: f32,
    pub clarity: f32,
}

pub(super) struct Yin {
    difference: [f32; MAX_LAG + 1],
    raw: [f32; MAX_LAG + 1],
    lowpass: [f32; FILTER],
}
impl Yin {
    pub(super) fn new() -> Self {
        // YIN §II.E: strong partials above Fs/4 bias parabolic refinement.
        // Band-limit the tuner only; retain upper partials for chord analysis.
        let mut lowpass = std::array::from_fn(|i| {
            let t = i as f32 - (FILTER - 1) as f32 / 2.0;
            let cutoff = 1800.0 / RATE as f32;
            let sinc = if t == 0.0 {
                2.0 * cutoff
            } else {
                (std::f32::consts::TAU * cutoff * t).sin() / (std::f32::consts::PI * t)
            };
            sinc * (0.54 - 0.46 * (std::f32::consts::TAU * i as f32 / (FILTER - 1) as f32).cos())
        });
        let sum: f32 = lowpass.iter().sum();
        for value in &mut lowpass {
            *value /= sum;
        }
        Self {
            difference: [1.0; MAX_LAG + 1],
            raw: [0.0; MAX_LAG + 1],
            lowpass,
        }
    }
    pub(super) fn detect(&mut self, input: &[f32], reference: f32) -> Option<Pitch> {
        assert_eq!(input.len(), PITCH_WINDOW);
        let length = input.len() - MAX_LAG;
        let mean = input.iter().sum::<f32>() / input.len() as f32;
        let variance = input.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / input.len() as f32;
        if !variance.is_finite() || variance < 2.5e-7 {
            return None;
        }
        let filtered: [f32; PITCH_WINDOW] = std::array::from_fn(|i| {
            self.lowpass
                .iter()
                .take(i + 1)
                .enumerate()
                .map(|(j, tap)| input[i - j] * tap)
                .sum()
        });
        self.difference[0] = 1.0;
        let mut cumulative = 0.0;
        for lag in 1..=MAX_LAG {
            let sum: f32 = (FILTER..length)
                .map(|i| (filtered[i] - filtered[i + lag]).powi(2))
                .sum();
            self.raw[lag] = sum;
            cumulative += sum;
            self.difference[lag] = if cumulative > 0.0 {
                sum * lag as f32 / cumulative
            } else {
                1.0
            };
        }
        let mut lag = MIN_LAG;
        while lag < MAX_LAG - 1 {
            if self.difference[lag] < 0.12 {
                while lag + 1 < MAX_LAG && self.difference[lag + 1] < self.difference[lag] {
                    lag += 1;
                }
                let [a, b, c] = [self.raw[lag - 1], self.raw[lag], self.raw[lag + 1]];
                let denominator = a - 2.0 * b + c;
                let correction = if denominator.abs() > 1e-10 {
                    (0.5 * (a - c) / denominator).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                let hz = RATE as f32 / (lag as f32 + correction);
                if !(45.0..=1400.0).contains(&hz) {
                    return None;
                }
                let note = 69.0 + 12.0 * (hz / reference).log2();
                return Some(Pitch {
                    hz,
                    midi: note.round() as i32,
                    cents: (note - note.round()) * 100.0,
                    clarity: 1.0 - self.difference[lag],
                });
            }
            lag += 1;
        }
        None
    }
}
