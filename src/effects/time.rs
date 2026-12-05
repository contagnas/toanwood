use super::db;
use crate::{SAMPLE_RATE, preset::Node};
use std::f32::consts::{PI, TAU};

pub struct DelayLine {
    data: Vec<f32>,
    position: usize,
}
impl DelayLine {
    pub fn new(length: usize) -> Self {
        Self {
            data: vec![0.0; length.max(4)],
            position: 0,
        }
    }
    pub fn read(&self, delay: f32) -> f32 {
        let delay = delay.clamp(1.0, (self.data.len() - 2) as f32);
        let a = (self.position + self.data.len() - delay as usize) % self.data.len();
        let b = (a + self.data.len() - 1) % self.data.len();
        self.data[a] * (1.0 - delay.fract()) + self.data[b] * delay.fract()
    }
    pub fn push(&mut self, x: f32) {
        self.data[self.position] = x;
        self.position = (self.position + 1) % self.data.len();
    }
}

pub enum DelayKind {
    Digital,
    Doubler,
    Chorus,
    Flanger,
}
pub struct Delay {
    lines: [DelayLine; 2],
    kind: DelayKind,
    delay: f32,
    depth: f32,
    rate: f32,
    phase: f32,
    feedback: f32,
    mix: f32,
    ping_pong: bool,
    damping: f32,
    low: [f32; 2],
}
impl Delay {
    pub fn new(node: &Node, kind: DelayKind) -> Self {
        let modulated = matches!(kind, DelayKind::Chorus | DelayKind::Flanger);
        let delay_ms = match kind {
            DelayKind::Digital => {
                let time = node.p("timeMs", node.p("time", 300.0));
                if node.p("syncMode", 0.0) > 0.5 {
                    500.0 * 4.0 / node.p("syncDivision", 4.0).max(0.25)
                } else {
                    time
                }
            }
            DelayKind::Doubler => node.p("time", 6.0),
            _ => node.p("delay", 15.0),
        };
        Self {
            lines: std::array::from_fn(|_| DelayLine::new(SAMPLE_RATE as usize * 4)),
            kind,
            delay: delay_ms.clamp(0.02, 3900.0) * 48.0,
            depth: if modulated {
                node.p("depth", 2.0) * 48.0
            } else {
                node.p("modDepth", 0.0) * 48.0
            },
            rate: node.p("rate", node.p("modRate", 0.5)).clamp(0.01, 20.0),
            phase: 0.0,
            feedback: node.p("feedback", 0.0).clamp(-0.95, 0.95),
            mix: node.p("mix", 0.3).clamp(0.0, 1.0),
            ping_pong: node.p("stereoMode", 0.0) > 0.5,
            damping: 1.0
                - (-TAU * node.p("highCut", 16000.0).clamp(200.0, 22000.0) / SAMPLE_RATE as f32)
                    .exp(),
            low: [0.0; 2],
        }
    }
    pub fn tick(&mut self, input: [f32; 2]) -> [f32; 2] {
        let wet: [f32; 2] = std::array::from_fn(|ch| {
            let d = self.delay + self.depth * (self.phase + ch as f32 * PI * 0.5).sin();
            let x = self.lines[ch].read(d);
            self.low[ch] += self.damping * (x - self.low[ch]);
            self.low[ch]
        });
        for ch in 0..2 {
            self.lines[ch]
                .push(input[ch] + wet[if self.ping_pong { 1 - ch } else { ch }] * self.feedback);
        }
        self.phase = (self.phase + TAU * self.rate / SAMPLE_RATE as f32) % TAU;
        match self.kind {
            DelayKind::Doubler => [input[0] + wet[0] * self.mix, input[1] - wet[1] * self.mix],
            _ => std::array::from_fn(|ch| input[ch] * (1.0 - self.mix) + wet[ch] * self.mix),
        }
    }
}

struct Comb {
    line: DelayLine,
    length: f32,
    low: f32,
}
pub struct Reverb {
    combs: [Vec<Comb>; 2],
    pre: [DelayLine; 2],
    pre_samples: f32,
    feedback: f32,
    damping: f32,
    mix: f32,
    gain: f32,
}
impl Reverb {
    pub fn new(node: &Node) -> Self {
        let size = node.p("size", node.p("space", 0.5)).clamp(0.0, 1.0);
        let combs = std::array::from_fn(|ch| {
            [1499, 1601, 1747, 1867, 1999, 2137, 2281, 2441]
                .into_iter()
                .map(|l| {
                    let length =
                        ((l + ch * 23) as f32 * (0.5 + size) * 48000.0 / 44100.0).round() as usize;
                    Comb {
                        line: DelayLine::new(length + 2),
                        length: length as f32,
                        low: 0.0,
                    }
                })
                .collect()
        });
        Self {
            combs,
            pre: std::array::from_fn(|_| DelayLine::new(24002)),
            pre_samples: node.p("preDelay", 0.0).clamp(0.0, 500.0) * 48.0,
            feedback: (0.65 + node.p("decay", 0.5).clamp(0.0, 1.0) * 0.32).min(0.98),
            damping: (1.0 - node.p("damping", 1.0 - node.p("tone", 0.5))).clamp(0.05, 0.95),
            mix: node.p("mix", 0.2).clamp(0.0, 1.0),
            gain: db(node.p("outputGain", 0.0)),
        }
    }
    pub fn tick(&mut self, input: [f32; 2]) -> [f32; 2] {
        let mono = (input[0] + input[1]) * 0.5;
        std::array::from_fn(|ch| {
            let source = if self.pre_samples >= 1.0 {
                self.pre[ch].read(self.pre_samples)
            } else {
                mono
            };
            self.pre[ch].push(mono);
            let mut wet = 0.0;
            for comb in &mut self.combs[ch] {
                let x = comb.line.read(comb.length);
                comb.low += self.damping * (x - comb.low);
                comb.line.push(source * 0.15 + comb.low * self.feedback);
                wet += x;
            }
            (input[ch] * (1.0 - self.mix) + wet * 0.25 * self.mix) * self.gain
        })
    }
}

pub struct Phaser {
    phase: f32,
    rate: f32,
    depth: f32,
    feedback: f32,
    mix: f32,
    states: [[f32; 6]; 2],
    previous: [f32; 2],
}
impl Phaser {
    pub fn new(n: &Node) -> Self {
        Self {
            phase: 0.0,
            rate: n.p("rate", 0.5),
            depth: n.p("depth", 1.0),
            feedback: n.p("feedback", 0.3).clamp(-0.95, 0.95),
            mix: n.p("mix", 0.5).clamp(0.0, 1.0),
            states: [[0.0; 6]; 2],
            previous: [0.0; 2],
        }
    }
    pub fn tick(&mut self, input: [f32; 2]) -> [f32; 2] {
        let freq = 200.0 + 1800.0 * (0.5 + 0.5 * self.phase.sin()) * self.depth;
        let k = (PI * freq / SAMPLE_RATE as f32).tan();
        let a = (1.0 - k) / (1.0 + k);
        self.phase = (self.phase + TAU * self.rate / SAMPLE_RATE as f32) % TAU;
        std::array::from_fn(|ch| {
            let mut x = input[ch] + self.previous[ch] * self.feedback;
            for state in &mut self.states[ch] {
                let y = -a * x + *state;
                *state = x + a * y;
                x = y;
            }
            self.previous[ch] = x;
            input[ch] * (1.0 - self.mix) + x * self.mix
        })
    }
}
