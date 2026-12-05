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
    if input.is_empty() {
        return Vec::new();
    }
    let length = (input.len() as u64 * u64::from(target) / u64::from(source)) as usize;
    (0..length)
        .map(|i| {
            let position = i as f64 * f64::from(source) / f64::from(target);
            let a = position as usize;
            let b = (a + 1).min(input.len() - 1);
            let t = position.fract() as f32;
            std::array::from_fn(|ch| input[a][ch] * (1.0 - t) + input[b][ch] * t)
        })
        .collect()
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
