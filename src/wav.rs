use crate::{Result, SAMPLE_RATE};
use std::io::Cursor;

pub fn decode(bytes: &[u8]) -> Result<(u32, Vec<[f32; 2]>)> {
    decode_channels(bytes, 32)
}

pub(crate) fn decode_ir(bytes: &[u8]) -> Result<(u32, Vec<[f32; 2]>)> {
    decode_channels(bytes, 2)
}

fn decode_channels(bytes: &[u8], max_channels: u16) -> Result<(u32, Vec<[f32; 2]>)> {
    let mut reader = hound::WavReader::new(Cursor::new(bytes))?;
    let spec = reader.spec();
    if spec.channels == 0
        || spec.channels > max_channels
        || spec.sample_rate < 8000
        || spec.sample_rate > 384000
    {
        return Err("unsupported WAV channel count or sample rate".into());
    }
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<std::result::Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 2.0f32.powi(i32::from(spec.bits_per_sample) - 1);
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<std::result::Result<_, _>>()?
        }
    };
    if samples.iter().any(|s| !s.is_finite()) {
        return Err("WAV contains non-finite samples".into());
    }
    let frames = samples
        .chunks_exact(spec.channels as usize)
        .map(|s| [s[0], *s.get(1).unwrap_or(&s[0])])
        .collect();
    Ok((spec.sample_rate, frames))
}

pub fn resample(input: &[[f32; 2]], source: u32, target: u32) -> Vec<[f32; 2]> {
    if source == target {
        return input.to_vec();
    }
    if input.is_empty() || source == 0 || target == 0 {
        return Vec::new();
    }
    // A windowed sinc filters before downsampling. Precompute fractional
    // phases so the offline conversion only does multiply-adds per frame.
    const PHASES: usize = 256;
    let cutoff = (f64::from(target) / f64::from(source)).min(1.0) * 0.94;
    let radius = (24.0 / cutoff).ceil() as isize;
    let kernels: Vec<Vec<f32>> = (0..PHASES)
        .map(|phase| {
            let fraction = phase as f64 / PHASES as f64;
            let weights: Vec<_> = (-radius..=radius)
                .map(|offset| {
                    let distance = offset as f64 - fraction;
                    let window = distance / radius as f64;
                    if window.abs() >= 1.0 {
                        return 0.0;
                    }
                    let angle = std::f64::consts::PI * distance * cutoff;
                    let sinc = if angle == 0.0 {
                        1.0
                    } else {
                        angle.sin() / angle
                    };
                    let window = std::f64::consts::PI * window;
                    sinc * (0.42 + 0.5 * window.cos() + 0.08 * (2.0 * window).cos())
                })
                .collect();
            let sum = weights.iter().sum::<f64>();
            weights
                .into_iter()
                .map(|weight| (weight / sum) as f32)
                .collect()
        })
        .collect();
    let length = (input.len() as u64 * u64::from(target) / u64::from(source)).max(1) as usize;
    (0..length)
        .map(|i| {
            let position = i as u64 * u64::from(source);
            let center = (position / u64::from(target)) as isize;
            let phase =
                ((position % u64::from(target)) * PHASES as u64 / u64::from(target)) as usize;
            let first = (center - radius).max(0);
            let end = (center + radius + 1).min(input.len() as isize);
            let offset = (first - center + radius) as usize;
            let mut output = [0.0; 2];
            for (frame, weight) in input[first as usize..end as usize]
                .iter()
                .zip(&kernels[phase][offset..])
            {
                output[0] += frame[0] * weight;
                output[1] += frame[1] * weight;
            }
            output
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_filters_aliases_and_keeps_shifted_stereo_impulses() {
        let stereo: Vec<_> = (0..9600)
            .map(|i| {
                [3000.0, 30000.0].map(|hz| (std::f32::consts::TAU * hz * i as f32 / 96000.0).sin())
            })
            .collect();
        let downsampled = resample(&stereo, 96000, 48000);
        assert_eq!(downsampled.len(), 4800);
        let energy = downsampled[128..4672]
            .iter()
            .fold([0.0; 2], |[left, right], sample| {
                [left + sample[0].powi(2), right + sample[1].powi(2)]
            });
        assert!((2200.0..2350.0).contains(&energy[0]));
        assert!(energy[1] < 0.001, "aliased energy: {}", energy[1]);
        let impulse = resample(&[[0.0; 2], [1.0, -0.5], [0.0; 2], [0.0; 2]], 96000, 48000);
        assert_eq!(impulse.len(), 2);
        assert!(impulse[0][0].abs() > 0.2);
        for frame in impulse {
            assert_eq!(frame[1], frame[0] * -0.5);
        }
    }
}

pub fn write(path: &std::path::Path, frames: &[[f32; 2]]) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for frame in frames {
        for sample in frame {
            writer.write_sample(*sample)?;
        }
    }
    writer.finalize()?;
    Ok(())
}
