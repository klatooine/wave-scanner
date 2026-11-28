//! Voice noise reduction for AM / NFM audio: a 300–3000 Hz voice band plus spectral
//! subtraction. Each 512-sample frame (50 % overlap, sqrt-Hann in and out) is weighed bin by
//! bin against a slowly learned noise spectrum (minimum tracking), so steady hiss is pushed
//! down while speech, which rises well above it, passes. Latency: one frame (~11 ms at 48 kHz).
use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

const N: usize = 512;
const HOP: usize = N / 2;

pub struct Denoise {
    fft: Arc<dyn Fft<f32>>,
    ifft: Arc<dyn Fft<f32>>,
    win: Vec<f32>,
    inbuf: Vec<f32>,
    fresh: Vec<f32>,
    ola: Vec<f32>,
    out_q: std::collections::VecDeque<f32>,
    noise: Vec<f32>,
    frames: u64,
    lo_bin: usize,
    hi_bin: usize,
    /// over-subtraction (how hard hiss is pushed down)
    pub strength: f32,
}

impl Denoise {
    pub fn new(rate: f32) -> Self {
        let mut p = FftPlanner::new();
        let win = (0..N).map(|i| (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).sqrt()).collect();
        let bin = rate / N as f32;
        Self {
            fft: p.plan_fft_forward(N),
            ifft: p.plan_fft_inverse(N),
            win,
            inbuf: vec![0.0; N],
            fresh: Vec::with_capacity(HOP),
            ola: vec![0.0; N],
            out_q: std::iter::repeat(0.0).take(N).collect(),
            noise: vec![0.0; N / 2 + 1],
            frames: 0,
            lo_bin: (300.0 / bin).floor() as usize,
            hi_bin: (3000.0 / bin).ceil() as usize,
            strength: 2.0,
        }
    }

    /// Forget the learned noise (new channel).
    pub fn reset(&mut self) {
        self.noise.iter_mut().for_each(|v| *v = 0.0);
        self.frames = 0;
    }

    /// Process audio in place (same length out as in, delayed by one frame).
    pub fn process(&mut self, x: &mut [f32]) {
        for v in x.iter_mut() {
            self.fresh.push(*v);
            if self.fresh.len() == HOP {
                self.inbuf.copy_within(HOP.., 0);
                self.inbuf[N - HOP..].copy_from_slice(&self.fresh);
                self.fresh.clear();
                self.frame();
            }
            *v = self.out_q.pop_front().unwrap_or(0.0);
        }
    }

    fn frame(&mut self) {
        let mut b: Vec<Complex32> = self.inbuf.iter().zip(&self.win).map(|(s, w)| Complex32::new(s * w, 0.0)).collect();
        self.fft.process(&mut b);
        self.frames += 1;
        // noise: averaged quickly at the start, then from the bins that look like noise
        for k in 0..=N / 2 {
            let p = b[k].norm_sqr();
            let n = &mut self.noise[k];
            if self.frames < 20 { *n = if self.frames == 1 { p } else { 0.85 * *n + 0.15 * p }; }
            // bins near the noise level update the estimate; loud bins (speech) only nudge it up
            else if p < 3.0 * *n { *n = 0.97 * *n + 0.03 * p; } else { *n *= 1.002; }
        }
        for k in 0..=N / 2 {
            let g = if k < self.lo_bin || k > self.hi_bin { 0.0 } else {
                let p = b[k].norm_sqr().max(1e-20);
                (1.0 - self.strength * self.noise[k] / p).max(0.08).sqrt()
            };
            b[k] *= g;
            if k > 0 && k < N / 2 { b[N - k] *= g; }
        }
        self.ifft.process(&mut b);
        let scale = 1.0 / N as f32;
        for i in 0..N { self.ola[i] += b[i].re * scale * self.win[i]; }
        self.out_q.extend(self.ola.drain(..HOP));
        self.ola.extend(std::iter::repeat(0.0).take(HOP));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rms(x: &[f32]) -> f32 { (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt() }
    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed;
        (0..n).map(|_| { s = s.wrapping_mul(1664525).wrapping_add(1013904223); ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.6 }).collect()
    }

    #[test]
    fn hiss_goes_down_voice_stays() {
        let rate = 48_000.0;
        let mut d = Denoise::new(rate);
        // 2 s of hiss: strongly reduced once learned
        let mut h = noise(96_000, 1);
        let before = rms(&h[48_000..]);
        d.process(&mut h);
        let after = rms(&h[48_000..]);
        // the voice band alone keeps ~34 % of white hiss; subtraction must take most of that away
        assert!(after < before * 0.2, "hiss {before} -> {after}");
        // a 600 Hz "voice" tone well above that hiss passes almost unchanged
        let n = noise(48_000, 2);
        let mut v: Vec<f32> = (0..48_000).map(|i| 0.5 * (std::f32::consts::TAU * 600.0 * i as f32 / rate).sin() + n[i]).collect();
        d.process(&mut v);
        let tone_rms = 0.5 / 2f32.sqrt();
        let got = rms(&v[4_800..]);
        assert!((got - tone_rms).abs() < tone_rms * 0.25, "tone {tone_rms} -> {got}");
        // and a block keeps its length
        let mut z = vec![0.1f32; 1234];
        d.process(&mut z);
        assert_eq!(z.len(), 1234);
    }
}
