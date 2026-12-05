//! Best-effort raw-input metering. No detector or result lock runs on an audio
//! callback or DSP worker. See docs/input-analysis.md for methods and limits.
mod chord;
mod pitch;

use crate::{BLOCK, Result, SAMPLE_RATE};
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::{Consumer, Observer, Producer, Split},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub use chord::{Chord, Quality};
pub use pitch::Pitch;

const RATE: usize = SAMPLE_RATE as usize / 4;
const WINDOW: usize = 4096;
const PITCH_WINDOW: usize = 2048;
const PITCH_HOP: usize = RATE / 20;
const CHORD_HOP: usize = RATE / 10;
const TAPS: usize = 95;
const PACKETS: usize = 256;
const MAX_AGE: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Default)]
pub struct Reading {
    pub pitch: Option<Pitch>,
    pub chord: Option<Chord>,
    pub chroma: [f32; 12],
    pub signal: bool,
    /// Wall time for this analysis pass, useful for diagnostics, not audio CPU.
    pub work_us: u32,
}
pub struct State {
    enabled: AtomicBool,
    generation: AtomicU64,
    pub reference_hz: AtomicU32,
    pub dropped_packets: AtomicU64,
    running: AtomicBool,
    latest: Mutex<Option<(Instant, u64, Reading)>>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            reference_hz: AtomicU32::new(440.0_f32.to_bits()),
            dropped_packets: AtomicU64::new(0),
            running: AtomicBool::new(false),
            latest: Mutex::new(None),
        }
    }
}
impl State {
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }
    pub fn set_enabled(&self, enabled: bool) {
        if self.enabled.swap(enabled, Ordering::Relaxed) != enabled {
            // Invalidate results immediately, including rapid off/on toggles
            // that happen between two worker polls. Never lock the UI.
            self.generation.fetch_add(1, Ordering::Release);
        }
    }
    pub fn reference(&self) -> f32 {
        let hz = f32::from_bits(self.reference_hz.load(Ordering::Relaxed));
        if hz.is_finite() {
            hz.clamp(400.0, 480.0)
        } else {
            440.0
        }
    }
    pub fn reading(&self) -> Option<Reading> {
        if !self.enabled.load(Ordering::Relaxed) {
            return None;
        }
        let latest = self.latest.try_lock().ok()?;
        latest
            .as_ref()
            .filter(|(at, generation, _)| {
                at.elapsed() <= MAX_AGE && *generation == self.generation.load(Ordering::Acquire)
            })
            .map(|(_, _, reading)| *reading)
    }
    pub fn running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }
    fn clear(&self) {
        if let Ok(mut latest) = self.latest.lock() {
            *latest = None;
        }
    }
}

#[derive(Clone, Copy)]
struct Packet {
    sequence: u64,
    samples: [f32; BLOCK],
}

/// The callback's only analysis work: one sample copy, and one SPSC publication
/// per engine block. A full queue drops packets; it never waits or wakes a thread.
pub(crate) struct Tap {
    queue: HeapProd<Packet>,
    state: Arc<State>,
    partial: [f32; BLOCK],
    used: usize,
    sequence: u64,
    generation: u64,
}
impl Tap {
    pub(crate) fn begin(&mut self) -> bool {
        let generation = self.state.generation.load(Ordering::Acquire);
        if generation != self.generation {
            self.generation = generation;
            self.used = 0;
            self.sequence = self.sequence.wrapping_add(1);
        }
        if self.state.enabled.load(Ordering::Relaxed) {
            true
        } else {
            self.used = 0;
            self.sequence = self.sequence.wrapping_add(1);
            false
        }
    }
    pub(crate) fn push(&mut self, sample: f32) {
        self.partial[self.used] = sample;
        self.used += 1;
        if self.used == BLOCK {
            let packet = Packet {
                sequence: self.sequence,
                samples: self.partial,
            };
            self.sequence = self.sequence.wrapping_add(1);
            self.used = 0;
            if self.queue.try_push(packet).is_err() {
                self.state.dropped_packets.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

pub(crate) struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
pub(crate) fn start(state: Arc<State>) -> Result<(Tap, Worker)> {
    let (producer, consumer) = HeapRb::<Packet>::new(PACKETS).split();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let worker_state = Arc::clone(&state);
    state.clear();
    let thread = thread::Builder::new()
        .name("toanwood-analysis".into())
        .spawn(move || {
            struct Guard(Arc<State>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.running.store(false, Ordering::Relaxed);
                    self.0.clear();
                }
            }
            let _guard = Guard(Arc::clone(&worker_state));
            worker_state.running.store(true, Ordering::Relaxed);
            run(consumer, &worker_state, &worker_stop);
        })?;
    Ok((
        Tap {
            queue: producer,
            state,
            partial: [0.0; BLOCK],
            used: 0,
            sequence: 0,
            generation: 0,
        },
        Worker {
            stop,
            thread: Some(thread),
        },
    ))
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn run(mut queue: HeapCons<Packet>, state: &State, stop: &AtomicBool) {
    // Lazily prepare FFTs/dictionaries only when the feature is enabled.
    let mut detector: Option<Detector> = None;
    let mut expected = None;
    let mut last_packet = Instant::now();
    let mut generation = state.generation.load(Ordering::Acquire);
    while !stop.load(Ordering::Relaxed) {
        if !state.enabled.load(Ordering::Relaxed) {
            queue.skip(queue.occupied_len());
            detector = None;
            expected = None;
            state.clear();
            thread::park_timeout(Duration::from_millis(40));
            continue;
        }
        let current = state.generation.load(Ordering::Acquire);
        if current != generation {
            generation = current;
            queue.skip(queue.occupied_len());
            detector = None;
            expected = None;
            state.clear();
        }
        let detector = detector.get_or_insert_with(Detector::new);
        // Bound analysis age independently of audio. Retain enough for a large
        // device callback, but do not analyse a many-hundred-ms-old backlog.
        if queue.occupied_len() > PACKETS / 2 {
            let skipped = queue.occupied_len().saturating_sub(64);
            queue.skip(skipped);
            state
                .dropped_packets
                .fetch_add(skipped as u64, Ordering::Relaxed);
            detector.reset();
            expected = None;
        }
        let mut got_samples = false;
        // A continuously arriving stream must not prevent stop checks, result
        // publication, or a bounded analysis pass.
        for _ in 0..PACKETS {
            let Some(packet) = queue.try_pop() else {
                break;
            };
            if expected.is_some_and(|next| next != packet.sequence)
                || last_packet.elapsed() > Duration::from_millis(250)
            {
                detector.reset();
                state.clear();
            }
            expected = Some(packet.sequence.wrapping_add(1));
            last_packet = Instant::now();
            for sample in packet.samples {
                detector.push(sample);
            }
            got_samples = true;
        }
        if got_samples && detector.ready() {
            let reading = detector.analyse(state.reference());
            if let Ok(mut latest) = state.latest.lock() {
                *latest = Some((last_packet, generation, reading));
            }
        }
        thread::park_timeout(Duration::from_millis(15));
    }
}

#[cfg(test)]
pub(crate) fn test_tap(
    state: Arc<State>,
    capacity: usize,
) -> (Tap, impl FnMut() -> Option<[f32; BLOCK]>) {
    let (producer, mut consumer) = HeapRb::<Packet>::new(capacity).split();
    (
        Tap {
            queue: producer,
            state,
            partial: [0.0; BLOCK],
            used: 0,
            sequence: 0,
            generation: 0,
        },
        move || consumer.try_pop().map(|packet| packet.samples),
    )
}

/// Worker-only anti-alias FIR decimator and chronological analysis windows.
struct Detector {
    fir: [f32; TAPS],
    history: [f32; TAPS],
    history_pos: usize,
    phase: usize,
    samples: [f32; WINDOW],
    position: usize,
    count: usize,
    pitch_since: usize,
    chord_since: usize,
    pitch: pitch::Yin,
    chord: chord::Recognizer,
    reading: Reading,
}
impl Detector {
    fn new() -> Self {
        let mut fir = std::array::from_fn(|i| {
            let t = i as f32 - (TAPS - 1) as f32 / 2.0;
            let cutoff = 4500.0 / SAMPLE_RATE as f32;
            let sinc = if t == 0.0 {
                2.0 * cutoff
            } else {
                (std::f32::consts::TAU * cutoff * t).sin() / (std::f32::consts::PI * t)
            };
            sinc * (0.54 - 0.46 * (std::f32::consts::TAU * i as f32 / (TAPS - 1) as f32).cos())
        });
        let sum: f32 = fir.iter().sum();
        for tap in &mut fir {
            *tap /= sum;
        }
        Self {
            fir,
            history: [0.0; TAPS],
            history_pos: 0,
            phase: 0,
            samples: [0.0; WINDOW],
            position: 0,
            count: 0,
            pitch_since: 0,
            chord_since: 0,
            pitch: pitch::Yin::new(),
            chord: chord::Recognizer::new(),
            reading: Reading::default(),
        }
    }
    fn reset(&mut self) {
        self.history.fill(0.0);
        self.history_pos = 0;
        self.phase = 0;
        self.samples.fill(0.0);
        self.position = 0;
        self.count = 0;
        self.pitch_since = 0;
        self.chord_since = 0;
        self.reading = Reading::default();
        self.chord.reset();
    }
    fn push(&mut self, raw: f32) {
        self.history[self.history_pos] = if raw.is_finite() { raw } else { 0.0 };
        self.history_pos = (self.history_pos + 1) % TAPS;
        self.phase = (self.phase + 1) % 4;
        if self.phase != 0 {
            return;
        }
        let sample = self
            .fir
            .iter()
            .enumerate()
            .map(|(i, tap)| tap * self.history[(self.history_pos + TAPS - 1 - i) % TAPS])
            .sum();
        self.samples[self.position] = sample;
        self.position = (self.position + 1) % WINDOW;
        self.count = (self.count + 1).min(WINDOW);
        self.pitch_since += 1;
        self.chord_since += 1;
    }
    fn ready(&self) -> bool {
        self.count >= PITCH_WINDOW && self.pitch_since >= PITCH_HOP
    }
    fn analyse(&mut self, reference: f32) -> Reading {
        let started = Instant::now();
        let mut ordered = [0.0; WINDOW];
        for (i, value) in ordered.iter_mut().enumerate() {
            *value = self.samples[(self.position + i) % WINDOW];
        }
        let recent = &ordered[WINDOW - PITCH_WINDOW..];
        let rms = (recent.iter().map(|x| x * x).sum::<f32>() / PITCH_WINDOW as f32).sqrt();
        self.reading.signal = rms >= 0.0005;
        self.reading.pitch = if self.reading.signal {
            self.pitch.detect(recent, reference)
        } else {
            None
        };
        self.pitch_since = 0;
        if self.count == WINDOW && self.chord_since >= CHORD_HOP {
            let (chord, chroma) = if self.reading.signal {
                self.chord.detect(&ordered, reference)
            } else {
                self.chord.reset();
                (None, [0.0; 12])
            };
            self.reading.chord = chord;
            self.reading.chroma = chroma;
            self.chord_since = 0;
        }
        // A chord is not a valid source for a monophonic guitar tuner.
        if self.reading.chord.is_some() {
            self.reading.pitch = None;
        }
        if !self.reading.signal {
            self.reading.chord = None;
            self.reading.chroma = [0.0; 12];
        }
        self.reading.work_us = started.elapsed().as_micros().min(u32::MAX as u128) as u32;
        self.reading
    }
}

pub fn note_name(midi: i32) -> String {
    format!(
        "{}{}",
        pitch_class(midi.rem_euclid(12) as usize),
        midi.div_euclid(12) - 1
    )
}
pub fn pitch_class(note: usize) -> &'static str {
    [
        "C", "C♯", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B",
    ][note % 12]
}

#[cfg(test)]
mod electric;
#[cfg(test)]
mod recorded;
#[cfg(test)]
mod tests;
