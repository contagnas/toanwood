//! User-initiated, input-only discovery. Only level summaries leave the callback;
//! audio is neither retained nor sent to outputs, disk, or the network.
use super::{DeviceInfo, host, sample_rank};
use crate::{Result, SAMPLE_RATE};
use cpal::{
    FromSample, Sample, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const LISTEN_TIME: Duration = Duration::from_secs(2);
const MAX_CHANNELS: usize = 32;

#[derive(Clone, Debug, serde::Serialize)]
pub struct ChannelLevel {
    pub channel: usize,
    pub peak: f32,
    pub rms: f32,
}
impl ChannelLevel {
    /// A practical activity threshold, not an instrument classifier.
    pub fn has_signal(&self) -> bool {
        self.rms >= 0.001 && self.peak >= 0.003 // -60 dBFS RMS, roughly -50 dBFS peak
    }
}
#[derive(Clone, serde::Serialize)]
pub struct InputReport {
    pub device: DeviceInfo,
    pub channels: usize,
    pub levels: Vec<ChannelLevel>,
    pub error: Option<String>,
}
pub enum Event {
    Opening(String),
    Listening { devices: usize },
    Measured(InputReport),
    Warning(String),
    Finished { cancelled: bool },
}
pub struct Search {
    pub events: mpsc::Receiver<Event>,
    cancel: Arc<AtomicBool>,
    _worker: JoinHandle<()>,
}
impl Search {
    pub fn start() -> Result<Self> {
        let (tx, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker = thread::Builder::new()
            .name("toanwood-input-search".into())
            .spawn(move || {
                search(&worker_cancel, &tx);
                let _ = tx.send(Event::Finished {
                    cancelled: worker_cancel.load(Ordering::Relaxed),
                });
            })?;
        Ok(Self {
            events,
            cancel,
            _worker: worker,
        })
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        self.cancel();
        // Do not block the UI on an OS device operation. The worker owns its
        // stream and drops it on cancellation, checking every 25 ms while listening.
    }
}

fn search(cancel: &AtomicBool, tx: &mpsc::Sender<Event>) {
    let mut seen = HashSet::new();
    let enabled = Arc::new(AtomicBool::new(false));
    let mut probes = Vec::new();
    for backend in super::backends() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let devices = host(&backend).and_then(|h| Ok(h.devices()?));
        let devices = match devices {
            Ok(devices) => devices,
            Err(error) => {
                let _ = tx.send(Event::Warning(format!("{backend}: {error}")));
                continue;
            }
        };
        for device in devices {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let (Ok(id), Ok(description)) = (device.id(), device.description()) else {
                continue;
            };
            if description.direction() == cpal::DeviceDirection::Output
                || !seen.insert(id.to_string())
            {
                continue;
            }
            let info = DeviceInfo {
                id: id.to_string(),
                name: description.name().into(),
                description: description.extended().collect::<Vec<_>>().join(" · "),
                direction: "Input".into(),
                input_channels: vec![],
            };
            if tx
                .send(Event::Opening(format!("{} · {backend}", info.name)))
                .is_err()
            {
                return;
            }
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            match Probe::open(&device, Arc::clone(&enabled)) {
                // Keep every stream alive; do not wait for or close one device
                // before opening the next. Exclusive aliases may report busy.
                Ok(probe) => probes.push((info, probe)),
                Err(error) => {
                    if tx
                        .send(Event::Measured(InputReport {
                            device: info,
                            channels: 0,
                            levels: vec![],
                            error: Some(error.to_string()),
                        }))
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }
    }
    if probes.is_empty() || cancel.load(Ordering::Relaxed) {
        return;
    }
    if tx
        .send(Event::Listening {
            devices: probes.len(),
        })
        .is_err()
    {
        return;
    }
    // Callbacks were started as devices opened, but discard data until this
    // shared gate opens. All devices measure the same two-second window.
    enabled.store(true, Ordering::Release);
    let start = Instant::now();
    while start.elapsed() < LISTEN_TIME && !cancel.load(Ordering::Relaxed) {
        thread::park_timeout(Duration::from_millis(25));
    }
    enabled.store(false, Ordering::Release);
    if cancel.load(Ordering::Relaxed) {
        return;
    } // Dropping probes closes every stream.
    for (info, probe) in probes {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let report = match probe.finish() {
            Ok((channels, levels)) => InputReport {
                device: info,
                channels,
                levels,
                error: None,
            },
            Err(error) => InputReport {
                device: info,
                channels: 0,
                levels: vec![],
                error: Some(error.to_string()),
            },
        };
        if tx.send(Event::Measured(report)).is_err() {
            return;
        }
    }
}

fn probe_config(device: &cpal::Device) -> Result<(cpal::StreamConfig, cpal::SampleFormat)> {
    // Physical interfaces: inspect all advertised channels (up to the engine's
    // limit). JACK's synthetic device advertises arbitrary port counts rather
    // than hardware channels, so use its default routed port count instead.
    let jack = device.id()?.host().name() == "JACK";
    let jack_channels = if jack {
        Some(device.default_input_config()?.channels())
    } else {
        None
    };
    let config = device
        .supported_input_configs()?
        .filter(|c| {
            c.channels() > 0
                && c.channels() as usize <= MAX_CHANNELS
                && c.min_sample_rate() <= SAMPLE_RATE
                && c.max_sample_rate() >= SAMPLE_RATE
                && sample_rank(c.sample_format()) > 0
                && jack_channels.is_none_or(|channels| c.channels() == channels)
        })
        .max_by_key(|c| (c.channels(), sample_rank(c.sample_format())))
        .ok_or("no supported 48 kHz input configuration")?;
    Ok((
        cpal::StreamConfig {
            channels: config.channels(),
            sample_rate: SAMPLE_RATE,
            buffer_size: cpal::BufferSize::Default,
        },
        config.sample_format(),
    ))
}

#[derive(Default)]
struct Levels {
    frames: AtomicU64,
    peak: [AtomicU32; MAX_CHANNELS],
    mean_square: [AtomicU32; MAX_CHANNELS],
}
struct Capture {
    levels: Arc<Levels>,
    enabled: Arc<AtomicBool>,
    channels: usize,
    frames: u64,
    squares: [f64; MAX_CHANNELS],
    sums: [f64; MAX_CHANNELS],
    peaks: [f32; MAX_CHANNELS],
}
impl Capture {
    fn write<T: Sample>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        for frame in data.chunks_exact(self.channels) {
            for (ch, value) in frame.iter().enumerate() {
                let value = f32::from_sample(*value);
                if value.is_finite() {
                    self.peaks[ch] = self.peaks[ch].max(value.abs());
                    self.squares[ch] += (value as f64).powi(2);
                    self.sums[ch] += value as f64;
                }
            }
            self.frames += 1;
        }
        for ch in 0..self.channels {
            self.levels.peak[ch].store(self.peaks[ch].to_bits(), Ordering::Relaxed);
            // AC RMS excludes a constant DC offset / stuck input.
            let frames = self.frames.max(1) as f64;
            let variance = (self.squares[ch] / frames - (self.sums[ch] / frames).powi(2)).max(0.0);
            self.levels.mean_square[ch].store((variance as f32).to_bits(), Ordering::Relaxed);
        }
        self.levels.frames.store(self.frames, Ordering::Release);
    }
}
fn probe_stream<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut capture: Capture,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _| capture.write(data),
        move |error| match error.kind() {
            cpal::ErrorKind::Xrun
            | cpal::ErrorKind::RealtimeDenied
            | cpal::ErrorKind::DeviceChanged => {}
            _ => failed.store(true, Ordering::Relaxed),
        },
        Some(Duration::from_secs(3)),
    )?)
}
struct Probe {
    stream: cpal::Stream,
    levels: Arc<Levels>,
    failed: Arc<AtomicBool>,
    channels: usize,
}
impl Probe {
    fn open(device: &cpal::Device, enabled: Arc<AtomicBool>) -> Result<Self> {
        let (config, format) = probe_config(device)?;
        let channels = config.channels as usize;
        let levels = Arc::new(Levels::default());
        let failed = Arc::new(AtomicBool::new(false));
        let capture = Capture {
            levels: Arc::clone(&levels),
            enabled,
            channels,
            frames: 0,
            squares: [0.0; MAX_CHANNELS],
            sums: [0.0; MAX_CHANNELS],
            peaks: [0.0; MAX_CHANNELS],
        };
        let stream = super::dispatch!(
            format,
            probe_stream,
            device,
            config,
            capture,
            Arc::clone(&failed)
        )?;
        stream.play()?;
        Ok(Self {
            stream,
            levels,
            failed,
            channels,
        })
    }
    fn finish(self) -> Result<(usize, Vec<ChannelLevel>)> {
        let Self {
            stream,
            levels,
            failed,
            channels,
        } = self;
        drop(stream); // Close/join before reading final summaries.
        if failed.load(Ordering::Relaxed) {
            return Err("input stream failed while listening".into());
        }
        if levels.frames.load(Ordering::Acquire) == 0 {
            return Err("no samples received; check device routing".into());
        }
        Ok((
            channels,
            (0..channels)
                .map(|channel| ChannelLevel {
                    channel,
                    peak: f32::from_bits(levels.peak[channel].load(Ordering::Relaxed)),
                    rms: f32::from_bits(levels.mean_square[channel].load(Ordering::Relaxed)).sqrt(),
                })
                .collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn per_channel_levels_convert_samples_without_allocating() {
        let levels = Arc::new(Levels::default());
        let mut capture = Capture {
            levels: Arc::clone(&levels),
            enabled: Arc::new(AtomicBool::new(true)),
            channels: 2,
            frames: 0,
            squares: [0.0; MAX_CHANNELS],
            sums: [0.0; MAX_CHANNELS],
            peaks: [0.0; MAX_CHANNELS],
        };
        let samples: Vec<i16> = (0..1000)
            .flat_map(|i| [0, if i % 2 == 0 { 4096 } else { -4096 }])
            .collect();
        assert_eq!(
            crate::allocation_test::measure(|| capture.write(&samples)),
            0
        );
        assert_eq!(levels.frames.load(Ordering::Acquire), 1000);
        assert_eq!(f32::from_bits(levels.peak[0].load(Ordering::Relaxed)), 0.0);
        let rms = f32::from_bits(levels.mean_square[1].load(Ordering::Relaxed)).sqrt();
        assert!((rms - 0.125).abs() < 0.001);
        assert!(
            ChannelLevel {
                channel: 1,
                peak: 0.125,
                rms
            }
            .has_signal()
        );
        assert!(
            !ChannelLevel {
                channel: 0,
                peak: 0.0001,
                rms: 0.00001
            }
            .has_signal()
        );
    }
    #[test]
    fn dc_nan_and_silence_are_not_reported_as_activity() {
        let levels = Arc::new(Levels::default());
        let mut capture = Capture {
            levels: Arc::clone(&levels),
            enabled: Arc::new(AtomicBool::new(true)),
            channels: 3,
            frames: 0,
            squares: [0.0; MAX_CHANNELS],
            sums: [0.0; MAX_CHANNELS],
            peaks: [0.0; MAX_CHANNELS],
        };
        for _ in 0..100 {
            capture.write(&[0.25f32, f32::NAN, 0.0]);
        }
        for channel in 0..3 {
            let level = ChannelLevel {
                channel,
                peak: f32::from_bits(levels.peak[channel].load(Ordering::Relaxed)),
                rms: f32::from_bits(levels.mean_square[channel].load(Ordering::Relaxed)).sqrt(),
            };
            assert!(level.peak.is_finite() && level.rms.is_finite());
            assert!(!level.has_signal());
        }
    }
    #[test]
    fn cancelled_search_does_not_enumerate_or_open_devices() {
        let (tx, rx) = mpsc::channel();
        search(&AtomicBool::new(true), &tx);
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn every_input_obeys_the_shared_listening_window() {
        let enabled = Arc::new(AtomicBool::new(false));
        let mut captures: Vec<_> = (0..3)
            .map(|_| Capture {
                levels: Arc::new(Levels::default()),
                enabled: Arc::clone(&enabled),
                channels: 1,
                frames: 0,
                squares: [0.0; MAX_CHANNELS],
                sums: [0.0; MAX_CHANNELS],
                peaks: [0.0; MAX_CHANNELS],
            })
            .collect();
        for capture in &mut captures {
            capture.write(&[0.9f32; 100]);
        }
        assert!(captures.iter().all(|c| c.frames == 0));
        enabled.store(true, Ordering::Release);
        for (index, capture) in captures.iter_mut().enumerate() {
            let value = (index + 1) as f32 * 0.1;
            capture.write(&[value, -value]);
        }
        enabled.store(false, Ordering::Release);
        for capture in &mut captures {
            capture.write(&[0.9f32; 100]);
        }
        for (index, capture) in captures.iter().enumerate() {
            assert_eq!(capture.levels.frames.load(Ordering::Acquire), 2);
            assert_eq!(
                f32::from_bits(capture.levels.peak[0].load(Ordering::Relaxed)),
                (index + 1) as f32 * 0.1
            );
        }
    }
}
