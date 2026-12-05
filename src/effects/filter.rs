use crate::SAMPLE_RATE;
use std::f32::consts::PI;

#[derive(Clone, Copy)]
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [[f32; 2]; 2],
}

impl Biquad {
    fn coefficients(b: [f32; 3], a: [f32; 3]) -> Self {
        Self {
            b: b.map(|x| x / a[0]),
            a: [a[1] / a[0], a[2] / a[0]],
            z: [[0.0; 2]; 2],
        }
    }
    pub fn peak(freq: f32, q: f32, db: f32) -> Self {
        let w = 2.0 * PI * freq.clamp(5.0, 22000.0) / SAMPLE_RATE as f32;
        let alpha = w.sin() / (2.0 * q.clamp(0.1, 20.0));
        let a = 10.0f32.powf(db / 40.0);
        Self::coefficients(
            [1.0 + alpha * a, -2.0 * w.cos(), 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * w.cos(), 1.0 - alpha / a],
        )
    }
    pub fn shelf(freq: f32, db: f32, high: bool) -> Self {
        let w = 2.0 * PI * freq.clamp(5.0, 22000.0) / SAMPLE_RATE as f32;
        let a = 10.0f32.powf(db / 40.0);
        let c = w.cos();
        let beta = w.sin() * 2.0f32.sqrt() * a.sqrt();
        if high {
            Self::coefficients(
                [
                    a * ((a + 1.0) + (a - 1.0) * c + beta),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
                    a * ((a + 1.0) + (a - 1.0) * c - beta),
                ],
                [
                    (a + 1.0) - (a - 1.0) * c + beta,
                    2.0 * ((a - 1.0) - (a + 1.0) * c),
                    (a + 1.0) - (a - 1.0) * c - beta,
                ],
            )
        } else {
            Self::coefficients(
                [
                    a * ((a + 1.0) - (a - 1.0) * c + beta),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * c),
                    a * ((a + 1.0) - (a - 1.0) * c - beta),
                ],
                [
                    (a + 1.0) + (a - 1.0) * c + beta,
                    -2.0 * ((a - 1.0) + (a + 1.0) * c),
                    (a + 1.0) + (a - 1.0) * c - beta,
                ],
            )
        }
    }
    pub fn cut(freq: f32, high_pass: bool) -> Self {
        let w = 2.0 * PI * freq.clamp(5.0, 22000.0) / SAMPLE_RATE as f32;
        let c = w.cos();
        let alpha = w.sin() / 2.0f32.sqrt();
        let b = if high_pass {
            [(1.0 + c) * 0.5, -(1.0 + c), (1.0 + c) * 0.5]
        } else {
            [(1.0 - c) * 0.5, 1.0 - c, (1.0 - c) * 0.5]
        };
        Self::coefficients(b, [1.0 + alpha, -2.0 * c, 1.0 - alpha])
    }
    pub fn tick(&mut self, x: f32, ch: usize) -> f32 {
        let y = self.b[0] * x + self.z[ch][0];
        self.z[ch][0] = self.b[1] * x - self.a[0] * y + self.z[ch][1];
        self.z[ch][1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

pub fn tone(bass: f32, mid: f32, treble: f32, presence: f32) -> Vec<Biquad> {
    vec![
        Biquad::shelf(100.0, bass, false),
        Biquad::peak(500.0, 1.0, mid),
        Biquad::shelf(3200.0, treble, true),
        Biquad::peak(6300.0, 1.5, presence),
    ]
}
