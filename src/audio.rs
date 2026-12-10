//! Cross-platform CPAL I/O. Callbacks only copy/convert samples; a separate
//! worker owns the DSP. Bounded SPSC queues isolate device deadlines from DSP.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
mod jack_io;
pub mod scan;

use crate::{BLOCK, Result, SAMPLE_RATE, effects::db, graph::Graph};
use cpal::{
    FromSample, Sample, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::{Consumer, Observer, Producer, Split},
};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Serialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub direction: String,
    pub input_channels: Vec<usize>,
}

/// Compiled backends, including optional backends whose server is not running.
pub fn backends() -> Vec<String> {
    cpal::ALL_HOSTS
        .iter()
        .map(|id| id.name().to_owned())
        .filter(|name| name != "Null")
        .collect()
}
fn host_id(backend: &str) -> Result<cpal::HostId> {
    if backend.eq_ignore_ascii_case("default") {
        // The static build uses one audio protocol. Resolving its ID should not
        // connect to the sound server every time the UI polls for state.
        #[cfg(all(target_os = "linux", target_env = "musl"))]
        return Ok(cpal::HostId::PulseAudio);
        #[cfg(all(target_os = "linux", not(target_env = "musl")))]
        {
            static DEFAULT: std::sync::OnceLock<cpal::HostId> = std::sync::OnceLock::new();
            return Ok(*DEFAULT.get_or_init(|| cpal::default_host().id()));
        }
        #[cfg(not(target_os = "linux"))]
        return Ok(cpal::default_host().id());
    }
    let id = cpal::ALL_HOSTS
        .iter()
        .find(|id| {
            id.name().eq_ignore_ascii_case(backend) || id.to_string().eq_ignore_ascii_case(backend)
        })
        .ok_or_else(|| {
            format!(
                "backend {backend:?} is not compiled for this platform; available: {}",
                backends().join(", ")
            )
        })?;
    Ok(*id)
}
fn host(backend: &str) -> Result<cpal::Host> {
    Ok(cpal::host_from_id(host_id(backend)?)?)
}
pub fn devices(backend: &str) -> Result<Vec<DeviceInfo>> {
    let id = host_id(backend)?;
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    if id == cpal::HostId::Jack {
        return Ok(jack_io::devices());
    }
    let host = cpal::host_from_id(id)?;
    let mut result = Vec::new();
    for device in host.devices()? {
        let Ok(id) = device.id() else {
            continue;
        };
        let Ok(description) = device.description() else {
            continue;
        };
        let direction = match description.direction() {
            cpal::DeviceDirection::Input => "Input",
            cpal::DeviceDirection::Output => "Output",
            _ => "",
        };
        let mut input_channels: Vec<_> = device
            .supported_input_configs()
            .ok()
            .into_iter()
            .flatten()
            .filter(|config| {
                config.min_sample_rate() <= SAMPLE_RATE && config.max_sample_rate() >= SAMPLE_RATE
            })
            .map(|config| config.channels() as usize)
            .filter(|count| (1..=32).contains(count))
            .collect();
        input_channels.sort_unstable();
        input_channels.dedup();
        result.push(DeviceInfo {
            id: id.to_string(),
            name: description.name().into(),
            description: description.extended().collect::<Vec<_>>().join(" · "),
            direction: direction.into(),
            input_channels,
        });
    }
    Ok(result)
}
fn device(host: &cpal::Host, name: &str, input: bool) -> Result<cpal::Device> {
    if name == "default" {
        return (if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        })
        .ok_or_else(|| {
            format!(
                "no default {} device on {}",
                if input { "input" } else { "output" },
                host.id().name()
            )
            .into()
        });
    }
    if let Ok(id) = name.parse::<cpal::DeviceId>() {
        if id.host() != host.id() {
            return Err(format!(
                "device {name:?} belongs to another backend; select {}",
                id.host().name()
            )
            .into());
        }
        if let Some(device) = host.device_by_id(&id) {
            return Ok(device);
        }
    }
    if let Some(device) = host.device_by_id(&cpal::DeviceId::new(host.id(), name)) {
        return Ok(device);
    }
    // Accept exact display names and backend-specific IDs as well as stable IDs.
    let mut matches = host.devices()?.filter(|d| {
        d.id()
            .is_ok_and(|id| id.to_string() == name || id.id() == name)
            || d.description()
                .is_ok_and(|description| description.name() == name)
    });
    let found = matches.next().ok_or_else(|| {
        format!(
            "{} device {name:?} not found on {}; refresh devices and choose its ID",
            if input { "input" } else { "output" },
            host.id().name()
        )
    })?;
    if matches.next().is_some() {
        return Err(format!("device name {name:?} is ambiguous; use its full device ID").into());
    }
    Ok(found)
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub backend: String,
    pub input: String,
    pub output: String,
    /// Zero-based physical channel index; exposed as one-based in the UI/CLI.
    pub channel: usize,
    pub input_channels: usize,
    pub output_channels: usize,
    /// Requested callback frames; backends may round or vary the actual size.
    pub buffer_frames: u32,
    /// Optional extra output buffering, beyond one playback callback.
    pub latency_us: u32,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            backend: "default".into(),
            input: "default".into(),
            output: "default".into(),
            channel: 0,
            input_channels: 2,
            output_channels: 2,
            buffer_frames: BLOCK as u32,
            latency_us: 0,
        }
    }
}
#[derive(PartialEq, Eq)]
struct DeviceRoute<'a> {
    host: cpal::HostId,
    input: &'a str,
    output: &'a str,
    input_channels: usize,
    output_channels: usize,
    buffer_frames: u32,
}

impl Config {
    pub fn same_route(&self, other: &Self) -> bool {
        matches!((self.route(), other.route()), (Ok(first), Ok(second)) if first == second)
    }
    /// Automatic mode follows qualified device IDs; it does not probe or open devices.
    fn resolved_host_id(&self) -> Result<cpal::HostId> {
        let input = self
            .input
            .parse::<cpal::DeviceId>()
            .ok()
            .map(|id| id.host());
        let output = self
            .output
            .parse::<cpal::DeviceId>()
            .ok()
            .map(|id| id.host());
        if let (Some(input), Some(output)) = (input, output)
            && input != output
        {
            return Err(format!(
                "input uses {} but output uses {}; choose devices from the same backend",
                input.name(),
                output.name()
            )
            .into());
        }
        let device_host = input.or(output);
        if self.backend.eq_ignore_ascii_case("default") {
            return device_host.map_or_else(|| host_id("default"), Ok);
        }
        let selected = host_id(&self.backend)?;
        if let Some(device_host) = device_host
            && device_host != selected
        {
            return Err(format!(
                "Backend is {}, but the device ID uses {}; select Automatic or {} in Backend",
                selected.name(),
                device_host.name(),
                device_host.name()
            )
            .into());
        }
        Ok(selected)
    }
    pub fn backend_name(&self) -> Result<String> {
        Ok(self.resolved_host_id()?.name().to_owned())
    }
    pub fn validate(&self) -> Result<()> {
        self.route().map(|_| ())
    }

    fn route(&self) -> Result<DeviceRoute<'_>> {
        if !(1..=32).contains(&self.input_channels) || !(1..=32).contains(&self.output_channels) {
            return Err("channel counts must be between 1 and 32".into());
        }
        if self.channel >= self.input_channels {
            return Err("selected input channel exceeds input channel count".into());
        }
        if self.latency_us > MAX_EXTRA_LATENCY_US {
            return Err("extra buffering must be between 0 and 100 ms".into());
        }
        if !(32..=8192).contains(&self.buffer_frames) {
            return Err("callback buffer must be between 32 and 8192 frames".into());
        }
        if [&self.backend, &self.input, &self.output]
            .iter()
            .any(|s| s.trim().is_empty() || s.contains('\0'))
        {
            return Err("enter a backend and input/output device names or IDs".into());
        }
        Ok(DeviceRoute {
            host: self.resolved_host_id()?,
            input: &self.input,
            output: &self.output,
            input_channels: self.input_channels,
            output_channels: self.output_channels,
            buffer_frames: self.buffer_frames,
        })
    }
}

pub fn device_busy(error: &(dyn std::error::Error + 'static)) -> bool {
    error
        .downcast_ref::<cpal::Error>()
        .is_some_and(|error| error.kind() == cpal::ErrorKind::DeviceBusy)
}

struct Monitor {
    input_channel: AtomicU32,
    extra_frames: AtomicU32,
    clock: Instant,
    ready_since_us: AtomicU64,
}

const MAX_EXTRA_LATENCY_US: u32 = 100_000;

fn latency_frames(us: u32) -> u32 {
    (u64::from(us) * u64::from(SAMPLE_RATE) / 1_000_000) as u32
}

impl Monitor {
    fn new(channel: usize, extra_frames: usize) -> Self {
        Self {
            input_channel: AtomicU32::new(channel as u32),
            extra_frames: AtomicU32::new(extra_frames as u32),
            clock: Instant::now(),
            ready_since_us: AtomicU64::new(0),
        }
    }

    fn update(&self, config: &Config) {
        self.input_channel
            .store(config.channel as u32, Ordering::Relaxed);
        self.extra_frames
            .store(latency_frames(config.latency_us), Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Controls {
    pub input_db: AtomicU32,
    pub output_db: AtomicU32,
    pub mute: AtomicBool,
    pub analysis: Arc<crate::analysis::State>,
}
impl Controls {
    pub fn set_input(&self, value: f32) {
        self.input_db
            .store(value.clamp(-36.0, 24.0).to_bits(), Ordering::Relaxed);
    }
    pub fn set_output(&self, value: f32) {
        self.output_db
            .store(value.clamp(-60.0, 6.0).to_bits(), Ordering::Relaxed);
    }
}
#[derive(Default)]
pub struct Meters {
    pub input_peak: AtomicU32,
    input_peaks: [AtomicU32; 32],
    pub output_peak: AtomicU32,
    pub cpu_percent: AtomicU32,
    pub xruns: AtomicU64,
    pub capture_drops: AtomicU64,
    pub playback_drops: AtomicU64,
    pub underruns: AtomicU64,
    pub backend_xruns: AtomicU64,
    pub blocks: AtomicU64,
    pub clipped: AtomicU64,
    pub stopped: AtomicBool,
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    jack_shutdown: AtomicBool,
    pub input_buffer: AtomicU32,
    pub output_buffer: AtomicU32,
    pub callback_peak_us: AtomicU32,
    pub processing_peak_us: AtomicU32,
    pub input_wait_peak_us: AtomicU32,
    pub realtime_denied: AtomicU64,
    worker_policy: AtomicU32,
    pub capture_queued: AtomicU32,
    pub playback_queued: AtomicU32,
    capture_overflow: AtomicBool,
}
#[derive(Serialize)]
pub struct MeterSnapshot {
    pub input_peak: f32,
    pub input_peaks: [f32; 32],
    pub output_peak: f32,
    pub cpu_percent: f32,
    pub xruns: u64,
    pub capture_drops: u64,
    pub playback_drops: u64,
    pub underruns: u64,
    pub backend_xruns: u64,
    pub blocks: u64,
    pub clipped: u64,
    pub stopped: bool,
    pub input_buffer: u32,
    pub output_buffer: u32,
    pub callback_peak_us: u32,
    pub processing_peak_us: u32,
    pub input_wait_peak_us: u32,
    pub realtime_denied: u64,
    pub worker_policy: &'static str,
    pub capture_queued: u32,
    pub playback_queued: u32,
    pub queued_frames: u32,
}
impl Meters {
    pub fn snapshot(&self) -> MeterSnapshot {
        let capture_queued = self.capture_queued.load(Ordering::Relaxed);
        let playback_queued = self.playback_queued.load(Ordering::Relaxed);
        MeterSnapshot {
            input_peak: f32::from_bits(self.input_peak.load(Ordering::Relaxed)),
            input_peaks: std::array::from_fn(|index| {
                f32::from_bits(self.input_peaks[index].load(Ordering::Relaxed))
            }),
            output_peak: f32::from_bits(self.output_peak.load(Ordering::Relaxed)),
            cpu_percent: f32::from_bits(self.cpu_percent.load(Ordering::Relaxed)),
            xruns: self.xruns.load(Ordering::Relaxed),
            capture_drops: self.capture_drops.load(Ordering::Relaxed),
            playback_drops: self.playback_drops.load(Ordering::Relaxed),
            underruns: self.underruns.load(Ordering::Relaxed),
            backend_xruns: self.backend_xruns.load(Ordering::Relaxed),
            blocks: self.blocks.load(Ordering::Relaxed),
            clipped: self.clipped.load(Ordering::Relaxed),
            stopped: self.stopped.load(Ordering::Relaxed),
            input_buffer: self.input_buffer.load(Ordering::Relaxed),
            output_buffer: self.output_buffer.load(Ordering::Relaxed),
            callback_peak_us: self.callback_peak_us.load(Ordering::Relaxed),
            processing_peak_us: self.processing_peak_us.load(Ordering::Relaxed),
            input_wait_peak_us: self.input_wait_peak_us.load(Ordering::Relaxed),
            realtime_denied: self.realtime_denied.load(Ordering::Relaxed),
            worker_policy: match self.worker_policy.load(Ordering::Relaxed) {
                1 => "round_robin",
                2 => "realtime_denied",
                _ => "default",
            },
            capture_queued,
            playback_queued,
            queued_frames: capture_queued + playback_queued,
        }
    }
}

fn stream_config(
    device: &cpal::Device,
    input: bool,
    channels: usize,
    frames: u32,
) -> Result<(cpal::StreamConfig, cpal::SampleFormat)> {
    let supported: Vec<_> = if input {
        device.supported_input_configs()?.collect()
    } else {
        device.supported_output_configs()?.collect()
    };
    let best = supported.into_iter().filter(|c| c.channels() as usize == channels && c.min_sample_rate() <= SAMPLE_RATE && c.max_sample_rate() >= SAMPLE_RATE)
        .filter(|c| sample_rank(c.sample_format()) > 0).max_by_key(|c| sample_rank(c.sample_format()))
        .ok_or_else(|| format!("{} does not support 48 kHz with {channels} {} channels; choose a supported channel count or set the interface to 48 kHz", device.description().map(|d| d.name().to_owned()).unwrap_or_default(), if input { "input" } else { "output" }))?;
    let buffer = match best.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => frames.clamp(*min, *max),
        cpal::SupportedBufferSize::Unknown => frames,
    };
    Ok((
        cpal::StreamConfig {
            channels: channels as u16,
            sample_rate: SAMPLE_RATE,
            buffer_size: cpal::BufferSize::Fixed(buffer),
        },
        best.sample_format(),
    ))
}
fn sample_rank(format: cpal::SampleFormat) -> u8 {
    use cpal::SampleFormat::*;
    match format {
        F32 => 12,
        F64 => 11,
        I32 => 10,
        I24 => 9,
        I16 => 8,
        I64 => 7,
        U32 => 6,
        U24 => 5,
        U16 => 4,
        U64 => 3,
        I8 => 2,
        U8 => 1,
        _ => 0,
    }
}

struct Capture {
    queue: HeapProd<f32>,
    channels: usize,
    monitor: Arc<Monitor>,
    meters: Arc<Meters>,
    wake: Option<thread::Thread>,
    analysis: Option<crate::analysis::Tap>,
}
impl Capture {
    fn write<T: Sample>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        self.meters
            .input_buffer
            .store((data.len() / self.channels) as u32, Ordering::Relaxed);
        let channel = self.monitor.input_channel.load(Ordering::Relaxed) as usize;
        let mut peaks = [0.0f32; 32];
        let mut overflow = false;
        let analyse = self.analysis.as_mut().is_some_and(|tap| tap.begin());
        for frame in data.chunks_exact(self.channels) {
            let raw = f32::from_sample(frame[channel]);
            let sample = if raw.is_finite() { raw } else { 0.0 };
            for (index, raw) in frame.iter().enumerate() {
                let value = if index == channel {
                    sample
                } else {
                    f32::from_sample(*raw)
                };
                if value.is_finite() {
                    peaks[index] = peaks[index].max(value.abs());
                }
            }
            overflow |= self.queue.try_push(sample).is_err();
            // Selected raw channel, before input trim, graph, mute or limiting.
            if analyse {
                self.analysis.as_mut().unwrap().push(sample);
            }
        }
        self.meters
            .input_peak
            .store(peaks[channel].to_bits(), Ordering::Relaxed);
        for (meter, peak) in self
            .meters
            .input_peaks
            .iter()
            .zip(peaks)
            .take(self.channels)
        {
            meter.store(peak.to_bits(), Ordering::Relaxed);
        }
        let queued = self.queue.occupied_len();
        self.meters
            .capture_queued
            .store(queued as u32, Ordering::Relaxed);
        if queued >= BLOCK && self.monitor.ready_since_us.load(Ordering::Relaxed) == 0 {
            let ready = self.monitor.clock.elapsed().as_micros() as u64 + 1;
            let _ = self.monitor.ready_since_us.compare_exchange(
                0,
                ready,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }
        if overflow {
            self.meters.capture_overflow.store(true, Ordering::Release);
            self.meters.capture_drops.fetch_add(1, Ordering::Relaxed);
            self.meters.xruns.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(worker) = &self.wake {
            worker.unpark();
        }
    }
}

/// Runs on an ordinary worker, never on a device/server processing thread.
struct Processor {
    graph: Graph,
    last_output: [f32; 2],
    transition: Option<[f32; 2]>,
    preparing: Option<GraphUpdate>,
    queue: HeapCons<f32>,
    output: HeapProd<[f32; 2]>,
    controls: Arc<Controls>,
    meters: Arc<Meters>,
    input_budget: usize,
    monitor: Arc<Monitor>,
    input_gain: f32,
}
impl Processor {
    fn install_graph(&mut self, update: GraphUpdate) {
        let old = std::mem::replace(&mut self.graph, update.graph);
        let _ = update.retired.send(old);
    }

    fn step(&mut self) -> bool {
        if self.meters.stopped.load(Ordering::Relaxed) {
            return false;
        }
        if self.meters.capture_overflow.swap(false, Ordering::AcqRel) {
            // A full queue contains samples from before the stall. Discard it
            // entirely and wait for fresh capture, rather than replay old audio.
            self.queue.skip(self.queue.occupied_len());
            self.monitor.ready_since_us.store(0, Ordering::Relaxed);
            self.meters.capture_queued.store(0, Ordering::Relaxed);
            return false;
        }
        // Slow processing must not build an ever-older monitoring signal.
        let observed = self.meters.input_buffer.load(Ordering::Relaxed) as usize;
        let budget = if observed > 0 {
            observed + BLOCK
        } else {
            self.input_budget
        }
        .max(BLOCK)
            + self.monitor.extra_frames.load(Ordering::Relaxed) as usize;
        let stale = self.queue.occupied_len().saturating_sub(budget);
        if stale > 0 {
            self.queue.skip(stale);
            self.meters.capture_drops.fetch_add(1, Ordering::Relaxed);
            self.meters.xruns.fetch_add(1, Ordering::Relaxed);
        }
        if self.queue.occupied_len() < BLOCK || self.output.vacant_len() < BLOCK {
            return false;
        }
        let started = Instant::now();
        let ready = self.monitor.ready_since_us.swap(0, Ordering::Relaxed);
        if ready != 0 {
            let wait = (started.duration_since(self.monitor.clock).as_micros() + 1)
                .saturating_sub(u128::from(ready))
                .min(u128::from(u32::MAX)) as u32;
            self.meters
                .input_wait_peak_us
                .fetch_max(wait, Ordering::Relaxed);
        }
        let input_target = db(f32::from_bits(
            self.controls.input_db.load(Ordering::Relaxed),
        ));
        let mut raw = [0.0; BLOCK];
        self.queue.pop_slice(&mut raw);
        for sample in &mut raw {
            self.input_gain += (input_target - self.input_gain) * 0.002;
            *sample *= self.input_gain;
        }
        let mut processed = [[0.0; 2]; BLOCK];
        self.graph.process_mono(&raw, &mut processed);
        if let Some(previous) = self.transition.take() {
            for (i, frame) in processed.iter_mut().enumerate() {
                let blend = (i + 1) as f32 / BLOCK as f32;
                for ch in 0..2 {
                    frame[ch] = previous[ch] + (frame[ch] - previous[ch]) * blend;
                }
            }
        }
        if let Some(next) = &mut self.preparing {
            let mut incoming = [[0.0; 2]; BLOCK];
            next.graph.process_mono(&raw, &mut incoming);
            if next.warmup == 0 {
                for (i, (frame, replacement)) in processed.iter_mut().zip(incoming).enumerate() {
                    let blend = (i + 1) as f32 / BLOCK as f32;
                    for ch in 0..2 {
                        frame[ch] += (replacement[ch] - frame[ch]) * blend;
                    }
                }
                let next = self.preparing.take().unwrap();
                self.install_graph(next);
            } else {
                next.warmup = next.warmup.saturating_sub(BLOCK);
            }
        }
        self.last_output = processed[BLOCK - 1];
        if !self.meters.stopped.load(Ordering::Relaxed)
            && !self.meters.capture_overflow.load(Ordering::Acquire)
        {
            self.output.push_slice(&processed);
        }
        self.meters
            .capture_queued
            .store(self.queue.occupied_len() as u32, Ordering::Relaxed);
        self.meters
            .playback_queued
            .store(self.output.occupied_len() as u32, Ordering::Relaxed);
        let elapsed = started.elapsed();
        self.meters.processing_peak_us.fetch_max(
            elapsed.as_micros().min(u32::MAX as u128) as u32,
            Ordering::Relaxed,
        );
        self.meters.cpu_percent.store(
            (elapsed.as_secs_f32() * SAMPLE_RATE as f32 / BLOCK as f32 * 100.0).to_bits(),
            Ordering::Relaxed,
        );
        self.meters.blocks.fetch_add(1, Ordering::Relaxed);
        true
    }
}

/// No graph, application locks, waits or allocation in the output callback. Notifications
/// wake the ordinary DSP worker but never wait for it to process samples.
struct Playback {
    queue: HeapCons<[f32; 2]>,
    controls: Arc<Controls>,
    meters: Arc<Meters>,
    monitor: Arc<Monitor>,
    last_extra_frames: u32,
    primed: bool,
    output_gain: f32,
    fade: f32,
    wake: Option<thread::Thread>,
}
struct CallbackTimer<'a> {
    peak_us: &'a AtomicU32,
    started: Instant,
}
impl Drop for CallbackTimer<'_> {
    fn drop(&mut self) {
        self.peak_us.fetch_max(
            self.started.elapsed().as_micros().min(u32::MAX as u128) as u32,
            Ordering::Relaxed,
        );
    }
}
impl Playback {
    fn read<T: Sample + FromSample<f32>>(&mut self, data: &mut [T], channels: usize) {
        let _timer = CallbackTimer {
            peak_us: &self.meters.callback_peak_us,
            started: Instant::now(),
        };
        let frames = data.len() / channels;
        self.meters
            .output_buffer
            .store(frames as u32, Ordering::Relaxed);
        data.fill(T::EQUILIBRIUM);
        self.meters
            .output_peak
            .store(0.0f32.to_bits(), Ordering::Relaxed);
        if self.meters.stopped.load(Ordering::Relaxed) {
            return;
        }
        let available = self.queue.occupied_len();
        let extra = self.monitor.extra_frames.load(Ordering::Relaxed);
        if extra > self.last_extra_frames {
            self.primed = false;
            self.fade = 0.0;
        }
        self.last_extra_frames = extra;
        let target = frames + extra as usize;
        // Allow two engine blocks of scheduling jitter, without forcing a
        // startup delay or letting the queue grow without bound.
        let stale = available.saturating_sub(target + 2 * BLOCK);
        if stale > 0 {
            self.queue.skip(stale);
            self.fade = 0.0;
            self.meters.playback_drops.fetch_add(1, Ordering::Relaxed);
            self.meters.xruns.fetch_add(1, Ordering::Relaxed);
        }
        if !self.primed {
            if available < target {
                return;
            }
            self.primed = true;
        }
        let output_target = if self.controls.mute.load(Ordering::Relaxed) {
            0.0
        } else {
            db(f32::from_bits(
                self.controls.output_db.load(Ordering::Relaxed),
            ))
        };
        let mut underrun = false;
        let mut peak = 0.0f32;
        let mut clipped = 0u64;
        for frame in data.chunks_exact_mut(channels) {
            let Some(processed) = self.queue.try_pop() else {
                underrun = true;
                break;
            };
            self.fade = (self.fade + 1.0 / 240.0).min(1.0);
            self.output_gain += (output_target - self.output_gain) * 0.002;
            for (channel, sample) in frame.iter_mut().enumerate() {
                let value = if channels == 1 {
                    (processed[0] + processed[1]) * 0.5
                } else {
                    processed[channel % 2]
                };
                let value = value * self.output_gain * self.fade;
                if value.abs() > 0.98 {
                    clipped += 1;
                }
                let value = if value.is_finite() {
                    value.clamp(-0.98, 0.98)
                } else {
                    0.0
                };
                peak = peak.max(value.abs());
                *sample = T::from_sample(value);
            }
        }
        if underrun {
            self.meters.underruns.fetch_add(1, Ordering::Relaxed);
            self.meters.xruns.fetch_add(1, Ordering::Relaxed);
            self.primed = false;
            self.fade = 0.0;
        }
        self.meters
            .output_peak
            .store(peak.to_bits(), Ordering::Relaxed);
        self.meters.clipped.fetch_add(clipped, Ordering::Relaxed);
        self.meters
            .playback_queued
            .store(self.queue.occupied_len() as u32, Ordering::Relaxed);
        if let Some(worker) = &self.wake {
            worker.unpark();
        }
    }
}

struct GraphUpdate {
    graph: Graph,
    retired: mpsc::SyncSender<Graph>,
    warmup: usize,
    deadline: Instant,
}

#[cfg(target_os = "linux")]
fn configure_worker_scheduling(meters: &Meters) {
    // SAFETY: The C count/time fields in sched_param accept zero. This sets
    // scheduling on the calling worker only. Linux can deny promotion.
    let result = unsafe {
        let policy = libc::SCHED_RR;
        let mut param: libc::sched_param = std::mem::zeroed();
        param.sched_priority = libc::sched_get_priority_min(policy);
        libc::pthread_setschedparam(libc::pthread_self(), policy, &param)
    };
    meters
        .worker_policy
        .store(if result == 0 { 1 } else { 2 }, Ordering::Relaxed);
}

struct DspWorker {
    meters: Arc<Meters>,
    thread: Option<JoinHandle<()>>,
    updates: mpsc::SyncSender<GraphUpdate>,
}
impl DspWorker {
    fn start(mut processor: Processor) -> Result<Self> {
        let meters = Arc::clone(&processor.meters);
        let (updates, pending) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("toanwood-dsp".into())
            .spawn(move || {
                #[cfg(target_os = "linux")]
                configure_worker_scheduling(&processor.meters);
                // Also notify the control worker if processing ever panics.
                struct StopOnDrop(Arc<Meters>);
                impl Drop for StopOnDrop {
                    fn drop(&mut self) {
                        self.0.stopped.store(true, Ordering::Relaxed);
                    }
                }
                let _guard = StopOnDrop(Arc::clone(&processor.meters));
                while !processor.meters.stopped.load(Ordering::Relaxed) {
                    if let Ok(update) = pending.try_recv() {
                        processor.preparing = Some(update);
                    }
                    if processor.preparing.as_ref().is_some_and(|next| {
                        next.graph.latency_frames() == 0 || Instant::now() >= next.deadline
                    }) {
                        if processor.transition.is_none() {
                            processor.transition = Some(processor.last_output);
                        }
                        let next = processor.preparing.take().unwrap();
                        processor.install_graph(next);
                    }
                    // unpark's token survives a notification just before park,
                    // so checking the queues and then parking cannot lose a wake.
                    if !processor.step() {
                        if let Some(next) = &processor.preparing {
                            thread::park_timeout(
                                next.deadline.saturating_duration_since(Instant::now()),
                            );
                        } else {
                            thread::park();
                        }
                    }
                }
            })?;
        Ok(Self {
            meters,
            thread: Some(thread),
            updates,
        })
    }
    fn update(&self, update: GraphUpdate) -> Result<()> {
        let thread = self.thread.as_ref().ok_or("Audio DSP worker stopped")?;
        self.updates
            .send(update)
            .map_err(|_| "Audio DSP worker stopped")?;
        thread.thread().unpark();
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        self.meters.stopped.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            thread.join().map_err(|_| "audio DSP worker panicked")?;
        }
        Ok(())
    }
}
impl Drop for DspWorker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn on_error(
    meters: Arc<Meters>,
    errors: mpsc::SyncSender<cpal::Error>,
) -> impl Fn(cpal::Error) + Send + Sync + 'static {
    move |error| match error.kind() {
        cpal::ErrorKind::Xrun => {
            meters.backend_xruns.fetch_add(1, Ordering::Relaxed);
            meters.xruns.fetch_add(1, Ordering::Relaxed);
        }
        cpal::ErrorKind::DeviceChanged => {}
        cpal::ErrorKind::RealtimeDenied => {
            meters.realtime_denied.fetch_add(1, Ordering::Relaxed);
        }
        _ => {
            let _ = errors.try_send(error);
            meters.stopped.store(true, Ordering::Relaxed);
        }
    }
}
fn input_stream<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut capture: Capture,
    errors: mpsc::SyncSender<cpal::Error>,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let meters = Arc::clone(&capture.meters);
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _| capture.write(data),
        on_error(meters, errors),
        Some(Duration::from_secs(3)),
    )?)
}
fn output_stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut playback: Playback,
    errors: mpsc::SyncSender<cpal::Error>,
) -> Result<cpal::Stream> {
    let channels = config.channels as usize;
    let meters = Arc::clone(&playback.meters);
    Ok(device.build_output_stream(
        config,
        move |data: &mut [T], _| playback.read(data, channels),
        on_error(meters, errors),
        Some(Duration::from_secs(3)),
    )?)
}
macro_rules! dispatch {
    ($format:expr, $function:ident, $device:expr, $config:expr, $state:expr, $errors:expr) => {{
        use cpal::SampleFormat::*;
        match $format {
            I8 => $function::<i8>($device, $config, $state, $errors),
            U8 => $function::<u8>($device, $config, $state, $errors),
            I16 => $function::<i16>($device, $config, $state, $errors),
            U16 => $function::<u16>($device, $config, $state, $errors),
            I24 => $function::<cpal::I24>($device, $config, $state, $errors),
            U24 => $function::<cpal::U24>($device, $config, $state, $errors),
            I32 => $function::<i32>($device, $config, $state, $errors),
            U32 => $function::<u32>($device, $config, $state, $errors),
            I64 => $function::<i64>($device, $config, $state, $errors),
            U64 => $function::<u64>($device, $config, $state, $errors),
            F32 => $function::<f32>($device, $config, $state, $errors),
            F64 => $function::<f64>($device, $config, $state, $errors),
            format => Err(format!("unsupported device sample format: {format}").into()),
        }
    }};
}
pub(super) use dispatch;

enum Streams {
    Cpal {
        _input: cpal::Stream,
        _output: cpal::Stream,
    },
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    Jack { _stream: jack_io::Stream },
}

struct CpalDevice {
    device: cpal::Device,
    config: cpal::StreamConfig,
    format: cpal::SampleFormat,
}

impl CpalDevice {
    fn open(
        host: &cpal::Host,
        name: &str,
        input: bool,
        channels: usize,
        frames: u32,
    ) -> Result<Self> {
        let device = device(host, name, input)?;
        let (config, format) = stream_config(&device, input, channels, frames)?;
        Ok(Self {
            device,
            config,
            format,
        })
    }

    fn frames(&self, requested: u32) -> u32 {
        match self.config.buffer_size {
            cpal::BufferSize::Fixed(frames) => frames,
            cpal::BufferSize::Default => requested,
        }
    }
}

enum StreamSetup {
    Cpal {
        input: CpalDevice,
        output: CpalDevice,
    },
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    Jack(jack_io::Setup),
}

impl StreamSetup {
    fn open(route: &DeviceRoute<'_>) -> Result<Self> {
        #[cfg(all(target_os = "linux", not(target_env = "musl")))]
        if route.host == cpal::HostId::Jack {
            return Ok(Self::Jack(jack_io::Setup::open(route)?));
        }
        let host = cpal::host_from_id(route.host)?;
        Ok(Self::Cpal {
            input: CpalDevice::open(
                &host,
                route.input,
                true,
                route.input_channels,
                route.buffer_frames,
            )?,
            output: CpalDevice::open(
                &host,
                route.output,
                false,
                route.output_channels,
                route.buffer_frames,
            )?,
        })
    }

    fn frames(&self, requested: u32) -> usize {
        let frames = match self {
            Self::Cpal { input, output } => input.frames(requested).max(output.frames(requested)),
            #[cfg(all(target_os = "linux", not(target_env = "musl")))]
            Self::Jack(setup) => setup.frames(),
        };
        frames as usize
    }

    fn start(
        self,
        capture: Capture,
        playback: Playback,
        meters: &Arc<Meters>,
        errors: mpsc::SyncSender<cpal::Error>,
    ) -> Result<Streams> {
        match self {
            Self::Cpal { input, output } => {
                let input = dispatch!(
                    input.format,
                    input_stream,
                    &input.device,
                    input.config,
                    capture,
                    errors.clone()
                )?;
                let output = dispatch!(
                    output.format,
                    output_stream,
                    &output.device,
                    output.config,
                    playback,
                    errors
                )?;
                meters
                    .input_buffer
                    .store(input.buffer_size().unwrap_or(0), Ordering::Relaxed);
                meters
                    .output_buffer
                    .store(output.buffer_size().unwrap_or(0), Ordering::Relaxed);
                input.play()?;
                output.play()?;
                Ok(Streams::Cpal {
                    _input: input,
                    _output: output,
                })
            }
            #[cfg(all(target_os = "linux", not(target_env = "musl")))]
            Self::Jack(setup) => Ok(Streams::Jack {
                _stream: setup.start(
                    capture,
                    playback,
                    meters,
                    on_error(Arc::clone(meters), errors),
                )?,
            }),
        }
    }
}

pub struct Player {
    streams: Option<Streams>,
    worker: Option<DspWorker>,
    analysis_worker: Option<crate::analysis::Worker>,
    errors: mpsc::Receiver<cpal::Error>,
    pub controls: Arc<Controls>,
    pub meters: Arc<Meters>,
    monitor: Arc<Monitor>,
    input_channels: usize,
}
impl Player {
    pub fn start(config: Config, graph: Graph) -> Result<Self> {
        let controls = Arc::new(Controls::default());
        controls.set_output(-12.0);
        Self::start_with_controls(config, graph, controls)
    }
    pub fn start_with_controls(
        config: Config,
        graph: Graph,
        controls: Arc<Controls>,
    ) -> Result<Self> {
        let route = config.route()?;
        let setup = StreamSetup::open(&route)?;
        let monitor = Arc::new(Monitor::new(
            config.channel,
            latency_frames(config.latency_us) as usize,
        ));
        let negotiated_frames = setup.frames(route.buffer_frames);
        // Capacity accommodates callback changes without imposing queue delay.
        // Consumers discard stale data against much smaller monitoring budgets.
        let capacity = 2
            * (negotiated_frames.max(8192) + latency_frames(MAX_EXTRA_LATENCY_US) as usize + BLOCK);
        let (producer, consumer) = HeapRb::<f32>::new(capacity).split();
        let (processed, ready) = HeapRb::<[f32; 2]>::new(capacity).split();
        let meters = Arc::new(Meters::default());
        // Analysis is best-effort: failure to spawn must not disable audio.
        let (analysis, analysis_worker) =
            match crate::analysis::start(Arc::clone(&controls.analysis)) {
                Ok((tap, worker)) => (Some(tap), Some(worker)),
                Err(_) => (None, None),
            };
        let mut capture = Capture {
            queue: producer,
            channels: config.input_channels,
            monitor: Arc::clone(&monitor),
            meters: Arc::clone(&meters),
            wake: None,
            analysis,
        };
        let processor = Processor {
            graph,
            last_output: [0.0; 2],
            transition: None,
            preparing: None,
            queue: consumer,
            output: processed,
            controls: Arc::clone(&controls),
            meters: Arc::clone(&meters),
            input_budget: negotiated_frames + BLOCK,
            monitor: Arc::clone(&monitor),
            input_gain: 1.0,
        };
        let mut playback = Playback {
            queue: ready,
            controls: Arc::clone(&controls),
            meters: Arc::clone(&meters),
            monitor: Arc::clone(&monitor),
            last_extra_frames: latency_frames(config.latency_us),
            primed: false,
            output_gain: if controls.mute.load(Ordering::Relaxed) {
                0.0
            } else {
                db(f32::from_bits(controls.output_db.load(Ordering::Relaxed)))
            },
            fade: 0.0,
            wake: None,
        };
        let worker = DspWorker::start(processor)?;
        let wake = worker.thread.as_ref().unwrap().thread().clone();
        capture.wake = Some(wake.clone());
        playback.wake = Some(wake);
        let (errors_tx, errors) = mpsc::sync_channel(4);
        let streams = setup.start(capture, playback, &meters, errors_tx)?;
        Ok(Self {
            streams: Some(streams),
            worker: Some(worker),
            analysis_worker,
            errors,
            controls,
            meters,
            monitor,
            input_channels: config.input_channels,
        })
    }
    pub fn update_monitor(&self, config: &Config) -> Result<()> {
        if config.channel >= self.input_channels || config.latency_us > MAX_EXTRA_LATENCY_US {
            return Err("Live monitor settings exceed the current device limits".into());
        }
        self.monitor.update(config);
        Ok(())
    }
    pub fn replace_graph(&self, graph: Graph) -> Result<()> {
        let (retired, old) = mpsc::sync_channel(1);
        let warmup = graph.latency_frames();
        let deadline = Instant::now()
            + Duration::from_secs_f64(0.1 + 2.0 * warmup as f64 / f64::from(SAMPLE_RATE));
        self.worker
            .as_ref()
            .ok_or("Audio DSP worker stopped")?
            .update(GraphUpdate {
                graph,
                retired,
                warmup,
                deadline,
            })?;
        // Retire the old graph on the control thread.
        drop(old.recv().map_err(|_| "Audio DSP worker stopped")?);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<()> {
        self.meters.stopped.store(true, Ordering::Relaxed);
        self.streams.take(); // Drop joins the backend callbacks before freeing their DSP state.
        if let Some(mut worker) = self.worker.take() {
            worker.stop()?;
        }
        self.analysis_worker.take();
        match self.errors.try_recv() {
            Ok(error) => Err(format!("audio stopped: {error}").into()),
            #[cfg(all(target_os = "linux", not(target_env = "musl")))]
            Err(_) if self.meters.jack_shutdown.load(Ordering::Relaxed) => {
                Err("audio stopped: JACK server shut down".into())
            }
            Err(_) => Ok(()),
        }
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        allocation_test,
        preset::{Edge, Library, Node, SignalGraph},
    };
    use std::collections::HashMap;

    fn adapter(extra_frames: usize) -> (Capture, Processor, Playback) {
        let library = Library::workspace();
        let node = |id: &str, kind: &str| Node {
            id: id.into(),
            kind: kind.into(),
            label: id.into(),
            enabled: true,
            params: HashMap::new(),
            resources: vec![],
            position: None,
            starter_variant: None,
        };
        let graph = Graph::new(
            &SignalGraph {
                nodes: vec![node("__input__", "input"), node("__output__", "output")],
                edges: vec![Edge {
                    from: "__input__".into(),
                    to: "__output__".into(),
                    from_port: 0,
                    to_port: 0,
                    gain: 1.0,
                }],
            },
            &library,
        )
        .unwrap();
        let (producer, consumer) = HeapRb::<f32>::new(8192).split();
        let (processed, ready) = HeapRb::<[f32; 2]>::new(8192).split();
        let controls = Arc::new(Controls::default());
        controls.set_output(0.0);
        let meters = Arc::new(Meters::default());
        let monitor = Arc::new(Monitor::new(1, extra_frames));
        (
            Capture {
                queue: producer,
                channels: 2,
                monitor: Arc::clone(&monitor),
                meters: Arc::clone(&meters),
                wake: None,
                analysis: None,
            },
            Processor {
                graph,
                last_output: [0.0; 2],
                transition: None,
                preparing: None,
                queue: consumer,
                output: processed,
                controls: Arc::clone(&controls),
                meters: Arc::clone(&meters),
                input_budget: 8192,
                monitor: Arc::clone(&monitor),
                input_gain: 1.0,
            },
            Playback {
                queue: ready,
                controls,
                meters,
                monitor,
                last_extra_frames: extra_frames as u32,
                primed: false,
                output_gain: 1.0,
                fade: 1.0,
                wake: None,
            },
        )
    }

    #[test]
    fn pitch_shifter_swap_keeps_live_audio_until_the_new_graph_has_input() {
        let (mut capture, mut processor, mut playback) = adapter(0);
        let library = Library::workspace();
        let signal = SignalGraph::chain([Node::new(
            "pitch",
            "pitch_shift",
            "Pitch Shifter",
            &[("octaves", -1.0)],
        )]);
        let graph = Graph::new_mono_input(&signal, &library).unwrap();
        let warmup = graph.latency_frames();
        let (retired, old) = mpsc::sync_channel(1);
        processor.preparing = Some(GraphUpdate {
            graph,
            retired,
            warmup,
            deadline: Instant::now() + Duration::from_secs(1),
        });
        let mut block = [[0.0; 2]; BLOCK];
        for _ in 0..warmup.div_ceil(BLOCK) {
            capture.write(&[0.25; BLOCK * 2]);
            assert!(processor.step());
            assert_eq!(playback.queue.pop_slice(&mut block), BLOCK);
            assert_eq!(block, [[0.25; 2]; BLOCK]);
            assert!(matches!(old.try_recv(), Err(mpsc::TryRecvError::Empty)));
        }
        capture.write(&[0.25; BLOCK * 2]);
        assert!(processor.step());
        assert!(old.try_recv().is_ok());
    }
    #[test]
    #[ignore = "manual callback measurement, not a timing-sensitive correctness test"]
    fn analysis_tap_cost() {
        const ITERATIONS: usize = 50_000;
        for enabled in [false, true, false, true] {
            let (mut capture, mut processor, mut playback) = adapter(0);
            let state = Arc::clone(&playback.controls.analysis);
            state.set_enabled(enabled);
            let (tap, mut receive) = crate::analysis::test_tap(state, 4);
            if enabled {
                capture.analysis = Some(tap);
            }
            let input = [0.1_f32; BLOCK * 2];
            let mut output = [0.0_f32; BLOCK * 2];
            let mut elapsed = Duration::ZERO;
            for _ in 0..ITERATIONS {
                let started = Instant::now();
                capture.write(std::hint::black_box(&input));
                elapsed += started.elapsed();
                std::hint::black_box(receive());
                processor.step();
                playback.read(&mut output, 2);
            }
            eprintln!(
                "Capture tap enabled={enabled}: {:.3} µs per {BLOCK}-frame callback",
                elapsed.as_secs_f64() * 1e6 / ITERATIONS as f64
            );
        }
    }
    #[test]
    fn analysis_tap_reads_selected_raw_channel_before_gain_and_mute() {
        let (mut capture, mut processor, playback) = adapter(0);
        playback.controls.set_input(12.0);
        playback.controls.mute.store(true, Ordering::Relaxed);
        let state = Arc::clone(&playback.controls.analysis);
        state.set_enabled(true);
        let (tap, mut receive) = crate::analysis::test_tap(state, 4);
        capture.analysis = Some(tap);
        let input: Vec<f32> = (0..BLOCK).flat_map(|i| [0.9, i as f32 / 1024.0]).collect();
        assert_eq!(allocation_test::measure(|| capture.write(&input)), 0);
        assert!(processor.step());
        let raw = receive().expect("raw packet");
        for (i, sample) in raw.into_iter().enumerate() {
            assert_eq!(sample, i as f32 / 1024.0);
        }
        assert!(receive().is_none());
    }
    #[test]
    fn stalled_analysis_drops_its_data_without_changing_audio_or_allocating() {
        let (mut capture, mut processor, mut playback) = adapter(0);
        let (mut baseline_capture, mut baseline_processor, mut baseline_playback) = adapter(0);
        let state = Arc::clone(&playback.controls.analysis);
        state.set_enabled(true);
        let (tap, _receive) = crate::analysis::test_tap(Arc::clone(&state), 2);
        capture.analysis = Some(tap);
        let mut output = [0.0f32; BLOCK * 2];
        let mut baseline = output;
        assert_eq!(
            allocation_test::measure(|| {
                for i in 0..1000 {
                    let input = [i as f32 / 2000.0; BLOCK * 2];
                    capture.write(&input);
                    processor.step();
                    playback.read(&mut output, 2);
                    baseline_capture.write(&input);
                    baseline_processor.step();
                    baseline_playback.read(&mut baseline, 2);
                    assert_eq!(output, baseline);
                }
            }),
            0
        );
        assert_eq!(playback.meters.snapshot().xruns, 0);
        assert_eq!(state.dropped_packets.load(Ordering::Relaxed), 998);
    }
    #[test]
    fn callback_sizes_formats_and_channels_preserve_samples_without_allocating() {
        let (mut capture, mut processor, mut playback) = adapter(0);
        let input: Vec<i16> = (0..2048)
            .flat_map(|i| [0, ((i % 100) as i16 - 50) * 100])
            .collect();
        let mut result = [0.0f32; 2048];
        assert_eq!(
            allocation_test::measure(|| {
                for chunk in input.chunks(74) {
                    capture.write(chunk);
                    while processor.step() {}
                }
                // This test checks adaptation, not live backlog trimming.
                playback.monitor.extra_frames.store(2048, Ordering::Relaxed);
                playback.last_extra_frames = 2048;
                playback.primed = true;
                let mut offset = 0;
                for frames in [7, 83, 256, 1, 513, 119, 1069] {
                    playback.read(&mut result[offset..offset + frames], 1);
                    offset += frames;
                }
            }),
            0
        );
        for (i, sample) in result.iter().enumerate() {
            assert!((sample - f32::from_sample(input[i * 2 + 1])).abs() < 1e-6);
        }
        assert_eq!(playback.meters.snapshot().xruns, 0);
    }
    #[test]
    fn live_monitor_settings_preserve_route_and_capture_through_jitter() {
        let route = Config::default();
        let monitor = Config {
            channel: 1,
            latency_us: 10_000,
            ..route.clone()
        };
        assert!(route.same_route(&monitor));
        assert!(!route.same_route(&Config {
            buffer_frames: 256,
            ..route.clone()
        }));
        assert_eq!(latency_frames(MAX_EXTRA_LATENCY_US), 4800);

        let (mut capture, mut processor, mut playback) = adapter(0);
        capture.monitor.update(&monitor);
        for i in 1..=3 {
            let input = std::array::from_fn::<_, { BLOCK * 2 }, _>(|n| {
                if n % 2 == 0 { 0.0 } else { i as f32 * 0.125 }
            });
            capture.write(&input);
        }
        assert!(processor.step());
        assert_eq!(playback.queue.try_pop().unwrap()[0], 0.125);
        assert_eq!(playback.meters.snapshot().capture_drops, 0);
    }

    #[test]
    fn startup_underrun_and_reprime_are_bounded_and_silent() {
        let (mut capture, mut processor, mut playback) = adapter(BLOCK);
        let mut output = [99.0f32; BLOCK * 2];
        playback.read(&mut output, 2);
        assert!(output.iter().all(|&x| x == 0.0));
        assert_eq!(playback.meters.snapshot().xruns, 0);
        capture.write(&[0.1f32; BLOCK * 4]);
        while processor.step() {}
        playback.read(&mut output, 2);
        assert!(output.iter().any(|&x| x > 0.0));
        playback.read(&mut output, 2);
        playback.read(&mut output, 2);
        assert_eq!(playback.meters.snapshot().xruns, 1);
        playback.read(&mut output, 2);
        assert!(output.iter().all(|&x| x == 0.0));
        capture.write(&[0.1f32; BLOCK * 4]);
        while processor.step() {}
        playback.read(&mut output, 2);
        assert!(output.iter().any(|&x| x > 0.0));
    }
    #[test]
    fn mute_limiting_overflow_and_stop_use_equilibrium_samples() {
        let (mut capture, mut processor, mut playback) = adapter(0);
        capture.write(&[10.0f32; 20_000]);
        assert_eq!(playback.meters.snapshot().xruns, 1);
        assert!(!processor.step()); // Drop pre-overflow capture and wait for fresh samples.
        capture.write(&[10.0f32; BLOCK * 2]);
        assert!(processor.step());
        let mut output = [0.0f32; BLOCK * 2];
        playback.read(&mut output, 2);
        assert!(output.iter().all(|&x| x == 0.98));
        assert!(playback.meters.snapshot().clipped > 0);
        playback.controls.mute.store(true, Ordering::Relaxed);
        for _ in 0..40 {
            capture.write(&[0.1f32; BLOCK * 2]);
            processor.step();
            playback.read(&mut output, 2);
        }
        assert!(output.iter().all(|x| x.abs() < 0.001));
        playback.meters.stopped.store(true, Ordering::Relaxed);
        let mut unsigned = [0u16; 17];
        playback.read(&mut unsigned, 1);
        assert!(unsigned.iter().all(|&x| x == u16::EQUILIBRIUM));
    }
    #[test]
    fn stalled_dsp_cannot_block_or_allocate_in_the_output_callback() {
        let (mut capture, processor, mut playback) = adapter(0);
        capture.write(&[0.1f32; BLOCK * 2]);
        // Deliberately never run the processor: even with captured input queued,
        // output must promptly return silence instead of running/waiting for DSP.
        playback.primed = true;
        let mut output = [1.0f32; BLOCK * 2];
        assert_eq!(
            allocation_test::measure(|| {
                for _ in 0..100 {
                    playback.read(&mut output, 2);
                }
            }),
            0
        );
        assert!(output.iter().all(|&x| x == 0.0));
        assert_eq!(processor.meters.snapshot().blocks, 0);
        assert_eq!(processor.queue.occupied_len(), BLOCK);
        assert_eq!(playback.meters.snapshot().xruns, 1);
    }
    #[test]
    fn capture_and_playback_backlogs_drop_old_audio_instead_of_adding_delay() {
        let (mut capture, mut processor, mut playback) = adapter(0);
        processor.input_budget = BLOCK * 2;
        for block in 0..8 {
            let input: Vec<_> = (0..BLOCK)
                .flat_map(|i| [0.0, (block * BLOCK + i) as f32 / 1024.0])
                .collect();
            capture.write(&input);
        }
        assert!(processor.step());
        assert_eq!(processor.output.occupied_len(), BLOCK);
        let mut output = [0.0f32; BLOCK];
        playback.read(&mut output, 1);
        assert!((output[0] - 0.75).abs() < 1e-6); // Oldest six blocks were skipped.
        assert!(processor.queue.occupied_len() <= BLOCK);

        processor.input_budget = 8192;
        while processor.step() {}
        for _ in 0..8 {
            capture.write(&[0.0f32; BLOCK * 2]);
            while processor.step() {}
        }
        playback.read(&mut output, 1);
        assert!(playback.queue.occupied_len() <= 2 * BLOCK);
        assert!(playback.meters.snapshot().xruns >= 2);
    }
    #[test]
    fn dsp_worker_processes_off_callback_and_joins_on_stop() {
        let (mut capture, processor, mut playback) = adapter(0);
        let mut worker = DspWorker::start(processor).unwrap();
        let wake = worker.thread.as_ref().unwrap().thread().clone();
        capture.wake = Some(wake.clone());
        playback.wake = Some(wake);
        assert_eq!(
            allocation_test::measure(|| capture.write(&[0.1f32; BLOCK * 2])),
            0
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.meters.snapshot().blocks == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(worker.meters.snapshot().blocks, 1);
        let mut output = [0.0f32; BLOCK * 2];
        assert_eq!(
            allocation_test::measure(|| playback.read(&mut output, 2)),
            0
        );
        assert!(output.iter().all(|&x| x == 0.1));
        worker.stop().unwrap();
        assert!(worker.thread.is_none());
        assert!(worker.meters.snapshot().stopped);
    }
    #[test]
    fn invalid_backend_and_settings_are_errors() {
        assert!(host("toanwood-missing-backend").is_err());
        assert!(!backends().is_empty());
        assert!(
            Config {
                buffer_frames: 0,
                ..Config::default()
            }
            .validate()
            .is_err()
        );
    }
    #[test]
    fn automatic_backend_follows_either_device_id_without_opening_audio() {
        for id in cpal::ALL_HOSTS {
            let device = cpal::DeviceId::new(*id, "test-device").to_string();
            for config in [
                Config {
                    input: device.clone(),
                    ..Config::default()
                },
                Config {
                    output: device.clone(),
                    ..Config::default()
                },
                Config {
                    input: device.clone(),
                    output: device.clone(),
                    ..Config::default()
                },
            ] {
                config.validate().unwrap();
                assert_eq!(config.backend_name().unwrap(), id.name());
            }
        }
        let default = Config::default().backend_name().unwrap();
        #[cfg(all(target_os = "linux", target_env = "musl"))]
        assert_eq!(default, cpal::HostId::PulseAudio.name());
        #[cfg(not(all(target_os = "linux", target_env = "musl")))]
        assert_eq!(default, cpal::default_host().id().name());
    }
    #[test]
    fn backend_conflicts_fail_before_device_or_model_loading() {
        for input in cpal::ALL_HOSTS {
            for output in cpal::ALL_HOSTS.iter().filter(|id| *id != input) {
                let mut config = Config {
                    input: cpal::DeviceId::new(*input, "test-input").to_string(),
                    output: cpal::DeviceId::new(*output, "test-output").to_string(),
                    ..Config::default()
                };
                assert!(
                    config
                        .validate()
                        .unwrap_err()
                        .to_string()
                        .contains("same backend")
                );
                config.output = "default".into();
                config.backend = output.name().into();
                assert!(
                    config
                        .validate()
                        .unwrap_err()
                        .to_string()
                        .contains("select Automatic")
                );
                config.backend = "default".into();
                assert!(config.validate().is_ok());
            }
        }
    }
}
