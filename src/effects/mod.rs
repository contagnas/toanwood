pub mod convolution;
pub mod filter;
pub mod neural;
pub mod pitch;
pub mod time;

use crate::{
    BLOCK, Result,
    preset::{Library, Node},
};
use convolution::{Convolver, load_ir};
use filter::Biquad;

pub type Buffer = [[f32; 2]; BLOCK];
pub fn db(value: f32) -> f32 {
    10.0f32.powf(value.clamp(-120.0, 60.0) / 20.0)
}

pub enum Effect {
    Gain(f32),
    Neural(Box<neural::Neural>),
    Filters(Vec<Biquad>),
    SoftClip { drive: f32, level: f32 },
    Convolution(Box<IrEffect>),
    Dynamics(Box<Dynamics>),
    Delay(Box<time::Delay>),
    Reverb(Box<time::Reverb>),
    Phaser(Box<time::Phaser>),
    Pitch(Box<pitch::Pitch>),
    Arpeggiator(Box<pitch::Arpeggiator>),
    Synth(Box<pitch::Synth>),
}
impl Effect {
    pub fn new(n: &Node, library: &Library) -> Result<Self> {
        let mut budget = neural::NAM_RIG_BUDGET;
        Self::with_input(n, library, false, &mut budget)
    }

    pub(crate) fn with_input(
        n: &Node,
        library: &Library,
        mono: bool,
        nam_budget: &mut usize,
    ) -> Result<Self> {
        if !n.enabled || (n.capture_slot().is_some() && n.resources.is_empty()) {
            return Ok(Self::Gain(1.0));
        }
        let kind = n.kind.as_str();
        Ok(match kind {
            "input" | "output" | "gain" => Self::Gain(db(n.p("gainDb", n.p("gain", 0.0)))),
            "splitter" | "mixer" => Self::Gain(1.0),
            "nam" => Self::Neural(Box::new(neural::Neural::with_input(
                n, library, mono, nam_budget,
            )?)),
            "cab_ir" | "reverb_ir" => {
                Self::Convolution(Box::new(IrEffect::new(n, library, kind == "cab_ir")?))
            }
            "filter_cut" => Self::Filters(vec![Biquad::cut(
                n.p("hz", 5000.0),
                n.p("highPass", 0.0) > 0.5,
            )]),
            "soft_clip" => Self::SoftClip {
                drive: db(n.p("driveDb", 12.0).clamp(0.0, 24.0)),
                level: db(n.p("gainDb", 0.0)),
            },
            "eq_parametric" => Self::Filters(vec![
                Biquad::shelf(n.p("lowFreq", 100.0), n.p("lowGain", 0.0), false),
                Biquad::peak(
                    n.p("lowMidFreq", 300.0),
                    n.p("lowMidQ", 1.0),
                    n.p("lowMidGain", 0.0),
                ),
                Biquad::peak(
                    n.p("highMidFreq", 1500.0),
                    n.p("highMidQ", 1.0),
                    n.p("highMidGain", 0.0),
                ),
                Biquad::shelf(n.p("highFreq", 4000.0), n.p("highGain", 0.0), true),
            ]),
            "dynamics_gate" | "compressor_opto" | "compressor_vca" => {
                Self::Dynamics(Box::new(Dynamics::new(n, kind == "dynamics_gate")))
            }
            "delay_doubler" => Self::Delay(Box::new(time::Delay::new(n, time::DelayKind::Doubler))),
            "delay_digital" => Self::Delay(Box::new(time::Delay::new(n, time::DelayKind::Digital))),
            "chorus" => Self::Delay(Box::new(time::Delay::new(n, time::DelayKind::Chorus))),
            "flanger" => Self::Delay(Box::new(time::Delay::new(n, time::DelayKind::Flanger))),
            "reverb_room" | "reverb_spring" | "reverb_ambient" => {
                Self::Reverb(Box::new(time::Reverb::new(n)))
            }
            "phaser" => Self::Phaser(Box::new(time::Phaser::new(n))),
            "transpose" | "transpose_stft" | "octave" => {
                Self::Pitch(Box::new(pitch::Pitch::new(n, kind == "octave")))
            }
            "arp_auto" => Self::Arpeggiator(Box::new(pitch::Arpeggiator::new(n))),
            "synth_saw" => Self::Synth(Box::new(pitch::Synth::new(n))),
            _ => {
                return Err(format!("unsupported enabled effect: {} ({})", n.label, n.kind).into());
            }
        })
    }

    pub(crate) fn preserves_mono(&self) -> bool {
        matches!(
            self,
            Self::Gain(_)
                | Self::Neural(_)
                | Self::Filters(_)
                | Self::SoftClip { .. }
                | Self::Dynamics(_)
        )
    }

    pub fn process(&mut self, buffer: &mut Buffer) {
        match self {
            Self::Neural(e) => e.process(buffer),
            Self::Convolution(e) => e.process(buffer),
            _ => {
                for frame in buffer {
                    *frame = match self {
                        Self::Gain(g) => frame.map(|x| x * *g),
                        Self::SoftClip { drive, level } => frame.map(|sample| {
                            let x = (sample * *drive).clamp(-64.0, 64.0);
                            x * *level / (1.0 + x * x).sqrt()
                        }),
                        Self::Filters(filters) => std::array::from_fn(|ch| {
                            let mut x = frame[ch];
                            for f in &mut *filters {
                                x = f.tick(x, ch);
                            }
                            x
                        }),
                        Self::Dynamics(e) => e.tick(*frame),
                        Self::Delay(e) => e.tick(*frame),
                        Self::Reverb(e) => e.tick(*frame),
                        Self::Phaser(e) => e.tick(*frame),
                        Self::Pitch(e) => e.tick(*frame),
                        Self::Arpeggiator(e) => e.tick(*frame),
                        Self::Synth(e) => e.tick(*frame),
                        _ => unreachable!(),
                    };
                }
            }
        }
    }
}

pub struct IrEffect {
    convolvers: [Convolver; 2],
    mix: f32,
    target_mix: f32,
    gain: f32,
}
impl IrEffect {
    fn new(n: &Node, library: &Library, cab: bool) -> Result<Self> {
        let resource = n.resources.first().ok_or("Missing impulse response")?;
        let ir = load_ir(library.resource(&resource.id)?, cab)?;
        let mix = n.p("mix", if cab { 1.0 } else { 0.22 }).clamp(0.0, 1.0);
        Ok(Self {
            convolvers: [Convolver::new(&ir[0]), Convolver::new(&ir[1])],
            mix,
            target_mix: mix,
            gain: db(n.p("gainDb", 0.0)),
        })
    }

    pub(crate) fn set_mix(&mut self, mix: f32) {
        self.target_mix = mix.clamp(0.0, 1.0);
    }

    fn process(&mut self, buffer: &mut Buffer) {
        let mixes: [f32; BLOCK] = std::array::from_fn(|_| {
            self.mix += (self.target_mix - self.mix) * 0.005;
            self.mix
        });
        for ch in 0..2 {
            let input = std::array::from_fn(|i| buffer[i][ch]);
            let mut wet = [0.0; BLOCK];
            self.convolvers[ch].process(&input, &mut wet);
            for (i, frame) in buffer.iter_mut().enumerate() {
                frame[ch] = input[i] * (1.0 - mixes[i]) + wet[i] * mixes[i] * self.gain;
            }
        }
    }
}

pub struct Dynamics {
    gate: bool,
    threshold: f32,
    ratio: f32,
    attack: f32,
    release: f32,
    makeup: f32,
    mix: f32,
    envelope: f32,
    gain: f32,
    open: bool,
    hold: u32,
}
impl Dynamics {
    fn new(n: &Node, gate: bool) -> Self {
        let attack = n
            .p(if gate { "attackMs" } else { "attack" }, 10.0)
            .clamp(0.1, 2000.0);
        let release = n
            .p(if gate { "releaseMs" } else { "release" }, 100.0)
            .clamp(1.0, 10000.0);
        Self {
            gate,
            threshold: db(n.p(
                if gate { "thresholdDb" } else { "threshold" },
                if gate { -60.0 } else { -20.0 },
            )),
            ratio: n.p("ratio", 3.0).clamp(1.0, 100.0),
            attack: (-1.0 / (attack * 48.0)).exp(),
            release: (-1.0 / (release * 48.0)).exp(),
            makeup: db(n.p("makeup", 0.0)),
            mix: n.p("mix", 1.0).clamp(0.0, 1.0),
            envelope: 0.0,
            gain: if gate { 0.0 } else { 1.0 },
            open: false,
            hold: 0,
        }
    }
    fn tick(&mut self, x: [f32; 2]) -> [f32; 2] {
        let peak = x[0].abs().max(x[1].abs());
        self.envelope = self.envelope.max(peak);
        self.envelope *= 0.999;
        let target = if self.gate {
            if peak > self.threshold {
                self.open = true;
                self.hold = 960;
            }
            if self.hold > 0 {
                self.hold -= 1;
            } else if self.envelope < self.threshold * 0.5 {
                self.open = false;
            }
            if self.open { 1.0 } else { 0.0 }
        } else if self.envelope > self.threshold {
            (self.envelope / self.threshold).powf(1.0 / self.ratio - 1.0)
        } else {
            1.0
        };
        let coeff = if (self.gate && target > self.gain) || (!self.gate && target < self.gain) {
            self.attack
        } else {
            self.release
        };
        self.gain = target + (self.gain - target) * coeff;
        x.map(|v| v * ((1.0 - self.mix) + self.gain * self.makeup * self.mix))
    }
}
