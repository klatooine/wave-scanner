//! CTCSS ("privacy code") sub-audible tone detector for analog walkie-talkies.
//! Works on FM-demodulated audio at 48 kHz, 1-second Goertzel analysis at ~1 kHz.

pub const TONES: [f32; 51] = [
    67.0, 69.3, 71.9, 74.4, 77.0, 79.7, 82.5, 85.4, 88.5, 91.5, 94.8, 97.4, 100.0, 103.5, 107.2, 110.9, 114.8, 118.8, 123.0, 127.3, 131.8, 136.5,
    141.3, 146.2, 150.0, 151.4, 156.7, 159.8, 162.2, 165.5, 167.9, 171.3, 173.8, 177.3, 179.9, 183.5, 186.2, 189.9, 192.8, 196.6, 199.5, 203.5,
    206.5, 210.7, 218.1, 225.7, 229.1, 233.6, 241.8, 250.3, 254.1,
];

/// PMR446 / consumer walkie "privacy code" numbering (codes 1–38).
const PMR_CODES: [f32; 38] = [
    67.0, 71.9, 74.4, 77.0, 79.7, 82.5, 85.4, 88.5, 91.5, 94.8, 97.4, 100.0, 103.5, 107.2, 110.9, 114.8, 118.8, 123.0, 127.3, 131.8, 136.5,
    141.3, 146.2, 151.4, 156.7, 162.2, 167.9, 173.8, 179.9, 186.2, 192.8, 203.5, 210.7, 218.1, 225.7, 233.6, 241.8, 250.3,
];

pub fn pmr_code(tone: f32) -> Option<usize> {
    PMR_CODES.iter().position(|t| (t - tone).abs() < 0.05).map(|i| i + 1)
}

pub struct Ctcss {
    // two cascaded 24-sample boxcars → decimate by 48 (48 kHz → 1 kHz)
    acc1: f32,
    n1: usize,
    acc2: f32,
    n2: usize,
    buf: Vec<f32>,
    rate: f32,
}

impl Default for Ctcss {
    fn default() -> Self { Self::new() }
}

impl Ctcss {
    pub fn new() -> Self {
        Self { acc1: 0.0, n1: 0, acc2: 0.0, n2: 0, buf: Vec::with_capacity(1000), rate: 1000.0 }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Feed 48 kHz audio. Every second returns Some(result): the detected tone or None.
    pub fn push(&mut self, audio: &[f32]) -> Option<Option<f32>> {
        let mut result = None;
        for &x in audio {
            self.acc1 += x;
            self.n1 += 1;
            if self.n1 == 24 {
                self.acc2 += self.acc1 / 24.0;
                self.acc1 = 0.0;
                self.n1 = 0;
                self.n2 += 1;
                if self.n2 == 2 {
                    self.buf.push(self.acc2 / 2.0);
                    self.acc2 = 0.0;
                    self.n2 = 0;
                    if self.buf.len() >= 1000 {
                        result = Some(self.detect());
                        self.buf.clear();
                    }
                }
            }
        }
        result
    }

    fn detect(&self) -> Option<f32> {
        let n = self.buf.len() as f32;
        let mean = self.buf.iter().sum::<f32>() / n;
        let total: f32 = self.buf.iter().map(|v| (v - mean).powi(2)).sum::<f32>();
        if total <= 1e-12 { return None; }
        let pw: Vec<f32> = TONES.iter().map(|&f| goertzel(&self.buf, mean, f, self.rate)).collect();
        let (bi, &best) = pw.iter().enumerate().max_by(|a, b| a.1.partial_cmp(b.1).unwrap())?;
        let mut others: Vec<f32> = pw.iter().enumerate().filter(|(i, _)| (*i as i64 - bi as i64).abs() > 1).map(|(_, v)| *v).collect();
        others.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let median = others[others.len() / 2].max(1e-12);
        // tone power as a share of everything below ~300 Hz, and well above the other bins
        let share = best * 2.0 / n / total;
        if best / median > 20.0 && share > 0.15 { Some(TONES[bi]) } else { None }
    }
}

fn goertzel(x: &[f32], mean: f32, f: f32, rate: f32) -> f32 {
    let w = std::f32::consts::TAU * f / rate;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0f32, 0f32);
    for &v in x {
        let s = (v - mean) + c * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    s1 * s1 + s2 * s2 - c * s1 * s2
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn detects_tone_under_voice() {
        for &tone in &[67.0f32, 88.5, 123.0, 250.3] {
            let mut d = Ctcss::new();
            let mut got = None;
            for k in 0..3 {
                let a: Vec<f32> = (0..48_000).map(|i| {
                    let t = (k * 48_000 + i) as f32 / 48_000.0;
                    0.12 * (TAU * tone * t).sin() + 0.5 * (TAU * 700.0 * t).sin() + 0.3 * (TAU * 1300.0 * t).sin() + 0.05 * ((i * 7919 % 1000) as f32 / 500.0 - 1.0)
                }).collect();
                if let Some(r) = d.push(&a) { got = r; }
            }
            assert_eq!(got, Some(tone), "tone {tone}");
        }
        assert_eq!(pmr_code(88.5), Some(8));
        assert_eq!(pmr_code(69.3), None);
    }

    #[test]
    fn no_tone_on_plain_voice() {
        let mut d = Ctcss::new();
        let mut got = Some(Some(1.0));
        for k in 0..2 {
            let a: Vec<f32> = (0..48_000).map(|i| {
                let t = (k * 48_000 + i) as f32 / 48_000.0;
                0.5 * (TAU * 700.0 * t).sin() + 0.2 * ((i * 7919 % 1000) as f32 / 500.0 - 1.0)
            }).collect();
            if let Some(r) = d.push(&a) { got = Some(r); }
        }
        assert_eq!(got, Some(None));
    }
}
