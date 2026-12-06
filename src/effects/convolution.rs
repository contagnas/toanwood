use crate::{BLOCK, Result, SAMPLE_RATE, wav};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::sync::Arc;

const FFT: usize = BLOCK * 2;
const BINS: usize = BLOCK + 1;
const ZERO: Complex32 = Complex32 { re: 0.0, im: 0.0 };

/// Uniform partitioned overlap-add. All spectra and scratch memory are prepared
/// before playback; long reverb IRs cost O(partitions * block), not O(IR * block).
pub struct Convolver {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    impulse: Vec<[Complex32; BINS]>,
    history: Vec<[Complex32; BINS]>,
    work: Vec<Complex32>,
    sum: Vec<Complex32>,
    scratch: Vec<Complex32>,
    overlap: [f32; BLOCK],
    position: usize,
}
impl Convolver {
    pub fn new(impulse: &[f32]) -> Self {
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(FFT);
        let inverse = planner.plan_fft_inverse(FFT);
        let parts = impulse.len().div_ceil(BLOCK).max(1);
        // Real inputs have conjugate-symmetric spectra. Keep only DC through
        // Nyquist in the impulse and history and reconstruct before inversion.
        let mut spectra = vec![[ZERO; BINS]; parts];
        let mut partition = [ZERO; FFT];
        for (p, spectrum) in spectra.iter_mut().enumerate() {
            partition.fill(ZERO);
            for (i, bin) in partition.iter_mut().take(BLOCK).enumerate() {
                bin.re = impulse.get(p * BLOCK + i).copied().unwrap_or(0.0);
            }
            forward.process(&mut partition);
            spectrum.copy_from_slice(&partition[..BINS]);
        }
        let scratch_len = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        Self {
            forward,
            inverse,
            impulse: spectra,
            history: vec![[ZERO; BINS]; parts],
            work: vec![ZERO; FFT],
            sum: vec![ZERO; FFT],
            scratch: vec![ZERO; scratch_len],
            overlap: [0.0; BLOCK],
            position: 0,
        }
    }
    pub fn process(&mut self, input: &[f32; BLOCK], output: &mut [f32; BLOCK]) {
        self.work.fill(ZERO);
        for (x, bin) in input.iter().zip(&mut self.work) {
            bin.re = *x;
        }
        self.forward
            .process_with_scratch(&mut self.work, &mut self.scratch);
        self.history[self.position].copy_from_slice(&self.work[..BINS]);
        let sum = &mut self.sum[..BINS];
        sum.fill(ZERO);
        let (recent, older) = self.history.split_at(self.position + 1);
        // Visit the newest partition first and wrap once around the history.
        for (history, ir) in recent
            .iter()
            .rev()
            .chain(older.iter().rev())
            .zip(&self.impulse)
        {
            for ((sum, x), h) in sum.iter_mut().zip(history).zip(ir) {
                *sum += x * h;
            }
        }
        self.sum[0].im = 0.0;
        self.sum[BLOCK].im = 0.0;
        for bin in 1..BLOCK {
            self.sum[FFT - bin] = self.sum[bin].conj();
        }
        self.inverse
            .process_with_scratch(&mut self.sum, &mut self.scratch);
        for (i, sample) in output.iter_mut().enumerate() {
            *sample = self.sum[i].re / FFT as f32 + self.overlap[i];
            self.overlap[i] = self.sum[BLOCK + i].re / FFT as f32;
        }
        self.position = (self.position + 1) % self.history.len();
    }
}

pub fn load_ir(bytes: &[u8], cabinet: bool) -> Result<[Vec<f32>; 2]> {
    let (rate, frames) = wav::decode_ir(bytes)?;
    let start = if cabinet {
        frames
            .iter()
            .position(|f| f[0].abs().max(f[1].abs()) > 0.00001)
            .ok_or("Impulse response is silent")?
    } else {
        0
    };
    let max_frames = if cabinet {
        rate as usize / 4
    } else {
        rate as usize * 5
    };
    let end = frames.len().min(start + max_frames);
    let frames = wav::resample(&frames[start..end], rate, SAMPLE_RATE);
    let energy = frames
        .iter()
        .map(|f| (f64::from(f[0]).powi(2) + f64::from(f[1]).powi(2)) * 0.5)
        .sum::<f64>();
    if energy <= 1e-12 || !energy.is_finite() {
        return Err("Impulse response is empty, silent or out of range".into());
    }
    let gain = energy.sqrt().recip() as f32;
    Ok(std::array::from_fn(|ch| {
        frames.iter().map(|f| f[ch] * gain).collect()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partitioned_matches_direct_across_boundaries() {
        let ir: Vec<_> = (0..403).map(|i| (i as f32 * 0.13).sin() * 0.01).collect();
        let input: Vec<_> = (0..1024).map(|i| (i as f32 * 0.031).cos()).collect();
        let mut c = Convolver::new(&ir);
        let mut result = Vec::new();
        for chunk in input.chunks_exact(BLOCK) {
            let mut out = [0.0; BLOCK];
            c.process(chunk.try_into().unwrap(), &mut out);
            result.extend(out);
        }
        for (i, actual) in result.iter().enumerate() {
            let expected: f32 = ir
                .iter()
                .enumerate()
                .take(i + 1)
                .map(|(j, h)| h * input[i - j])
                .sum();
            assert!(
                (actual - expected).abs() < 1e-5,
                "sample {i}: {actual} != {expected}"
            );
        }
    }
}
