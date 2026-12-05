use super::{db, time::DelayLine};
use crate::{SAMPLE_RATE, preset::Node};
use std::f32::consts::PI;

/// Two overlapping, windowed read heads. It trades some grain coloration for
/// low latency and bounded work, and deliberately does not claim STFT parity.
pub struct Shifter {
    lines: [DelayLine; 2],
    phase: f32,
    ratio: f32,
}
impl Shifter {
    pub fn new(semitones: f32) -> Self {
        Self {
            lines: std::array::from_fn(|_| DelayLine::new(4098)),
            phase: 0.0,
            ratio: 2.0f32.powf(semitones.clamp(-36.0, 36.0) / 12.0),
        }
    }
    pub fn set_pitch(&mut self, semitones: f32) {
        self.ratio = 2.0f32.powf(semitones.clamp(-36.0, 36.0) / 12.0);
    }
    pub fn tick(&mut self, input: [f32; 2]) -> [f32; 2] {
        if (self.ratio - 1.0).abs() < 1e-6 {
            for (line, sample) in self.lines.iter_mut().zip(input) {
                line.push(sample);
            }
            // Hold the read-head phase while the two heads are bypassed.
            return input;
        }
        let phase2 = (self.phase + 0.5) % 1.0;
        let weight = (PI * self.phase).sin().powi(2);
        let out = std::array::from_fn(|ch| {
            let y = self.lines[ch].read(2.0 + self.phase * 2048.0) * weight
                + self.lines[ch].read(2.0 + phase2 * 2048.0) * (1.0 - weight);
            self.lines[ch].push(input[ch]);
            y
        });
        self.phase = (self.phase + (1.0 - self.ratio) / 2048.0).rem_euclid(1.0);
        out
    }
}

pub struct Pitch {
    shifters: Vec<(Shifter, f32)>,
    mix: f32,
}
impl Pitch {
    pub fn new(n: &Node, octave: bool) -> Self {
        let shifters = if octave {
            vec![
                (Shifter::new(-12.0), n.p("octaveDown", 0.6)),
                (Shifter::new(12.0), n.p("octaveUp", 0.2)),
            ]
        } else {
            vec![(Shifter::new(n.p("semitones", 0.0)), 1.0)]
        };
        Self {
            shifters,
            mix: n.p("mix", 1.0).clamp(0.0, 1.0),
        }
    }
    pub fn tick(&mut self, x: [f32; 2]) -> [f32; 2] {
        let mut wet = [0.0; 2];
        for (shifter, gain) in &mut self.shifters {
            let y = shifter.tick(x);
            for ch in 0..2 {
                wet[ch] += y[ch] * *gain;
            }
        }
        std::array::from_fn(|ch| x[ch] * (1.0 - self.mix) + wet[ch] * self.mix)
    }
}

pub struct Arpeggiator {
    shifter: Shifter,
    steps: Vec<f32>,
    step: usize,
    position: usize,
    length: usize,
    gate: f32,
    mix: f32,
}
impl Arpeggiator {
    pub fn new(n: &Node) -> Self {
        let steps = (0..n.p("numSteps", 4.0).clamp(1.0, 8.0) as usize)
            .map(|i| n.p(&format!("step{i}"), 0.0))
            .collect();
        Self {
            shifter: Shifter::new(n.p("step0", 0.0)),
            steps,
            step: 0,
            position: 0,
            length: (SAMPLE_RATE as f32 / n.p("stepRate", 4.0).clamp(0.1, 32.0)) as usize,
            gate: n.p("gate", 0.8).clamp(0.0, 1.0),
            mix: n.p("mix", 0.8).clamp(0.0, 1.0),
        }
    }
    pub fn tick(&mut self, x: [f32; 2]) -> [f32; 2] {
        if self.position == 0 {
            self.shifter.set_pitch(self.steps[self.step]);
        }
        let phase = self.position as f32 / self.length as f32;
        let envelope = (phase * 100.0).min(1.0) * ((self.gate - phase) * 100.0).clamp(0.0, 1.0);
        let y = self.shifter.tick(x);
        self.position += 1;
        if self.position >= self.length {
            self.position = 0;
            self.step = (self.step + 1) % self.steps.len();
        }
        std::array::from_fn(|ch| x[ch] * (1.0 - self.mix) + y[ch] * self.mix * envelope)
    }
}

/// Monophonic guitar tracking using positive zero crossings with octave guards.
/// The oscillator is band-limited with polyBLEP to avoid naive saw aliasing.
pub struct Synth {
    previous: f32,
    counter: u32,
    frequency: f32,
    phase: [f32; 2],
    envelope: f32,
    octave: f32,
    voice2: f32,
    voice2_mix: f32,
    gain: f32,
    mix: f32,
    gate: f32,
}
fn saw(phase: f32, dt: f32) -> f32 {
    let correction = if phase < dt {
        let t = phase / dt;
        t + t - t * t - 1.0
    } else if phase > 1.0 - dt {
        let t = (phase - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    };
    2.0 * phase - 1.0 - correction
}
impl Synth {
    pub fn new(n: &Node) -> Self {
        Self {
            previous: 0.0,
            counter: 0,
            frequency: 110.0,
            phase: [0.0; 2],
            envelope: 0.0,
            octave: 2.0f32.powf(n.p("octaveShift", 0.0)),
            voice2: 2.0f32.powf(n.p("voice2Semitones", 12.0) / 12.0),
            voice2_mix: n.p("voice2Mix", 0.0).clamp(0.0, 1.0),
            gain: db(n.p("outputGain", -12.0)),
            mix: n.p("mix", 1.0).clamp(0.0, 1.0),
            gate: db(n.p("gate", -72.0)),
        }
    }
    pub fn tick(&mut self, x: [f32; 2]) -> [f32; 2] {
        let mono = (x[0] + x[1]) * 0.5;
        self.counter = self.counter.saturating_add(1);
        if mono > 0.0 && self.previous <= 0.0 {
            if (24..2400).contains(&self.counter) {
                let f = SAMPLE_RATE as f32 / self.counter as f32;
                self.frequency = 0.8 * self.frequency + 0.2 * f;
            }
            self.counter = 0;
        }
        self.previous = mono;
        self.envelope += (mono.abs() - self.envelope)
            * if mono.abs() > self.envelope {
                0.01
            } else {
                0.0002
            };
        let mut output = 0.0;
        for i in 0..2 {
            let dt = (self.frequency * self.octave * if i == 0 { 1.0 } else { self.voice2 }
                / SAMPLE_RATE as f32)
                .clamp(0.0001, 0.4);
            output += saw(self.phase[i], dt)
                * if i == 0 {
                    1.0 - self.voice2_mix
                } else {
                    self.voice2_mix
                };
            self.phase[i] = (self.phase[i] + dt) % 1.0;
        }
        output *=
            self.gain * self.envelope.min(0.5) * if self.envelope > self.gate { 1.0 } else { 0.0 };
        std::array::from_fn(|ch| x[ch] * (1.0 - self.mix) + output * self.mix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unison_updates_history_before_transposing_in_either_direction() {
        for semitones in [-12.0, 12.0] {
            let mut shifter = Shifter::new(semitones);
            for _ in 0..4096 {
                shifter.tick([-0.4, 0.4]);
            }
            shifter.set_pitch(0.0);
            for _ in 0..4096 {
                assert_eq!(shifter.tick([0.3, -0.2]), [0.3, -0.2]);
            }
            shifter.set_pitch(semitones);
            let output = shifter.tick([0.3, -0.2]);
            assert!((output[0] - 0.3).abs() < 0.0001);
            assert!((output[1] + 0.2).abs() < 0.0001);
        }
    }
}
