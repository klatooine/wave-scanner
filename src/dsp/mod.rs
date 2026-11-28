//! DSP building blocks: FFT spectrum, FIR design, decimators, NCO, demodulators, PSK recovery.
pub mod ctcss;
pub mod denoise;
pub mod probe;
pub mod psk;
pub mod rds;

use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

/// Averaging power-spectrum analyser producing fft-shifted dBFS rows.
pub struct Spectrum {
    n: usize,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    buf: Vec<Complex32>,
    acc: Vec<f32>,
    count: usize,
}

impl Spectrum {
    pub fn new(n: usize) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(n);
        let window: Vec<f32> = (0..n)
            .map(|i| {
                let x = i as f32 / (n - 1) as f32;
                0.35875 - 0.48829 * (TAU * x).cos() + 0.14128 * (2.0 * TAU * x).cos() - 0.01168 * (3.0 * TAU * x).cos()
            })
            .collect();
        let wsum: f32 = window.iter().sum();
        let window = window.iter().map(|w| w / wsum * 2.0).collect();
        Self { n, fft, window, buf: vec![Complex32::default(); n], acc: vec![0.0; n], count: 0 }
    }
    pub fn size(&self) -> usize { self.n }

    /// Feed samples; every full FFT block is accumulated.
    pub fn feed(&mut self, x: &[Complex32]) {
        for chunk in x.chunks_exact(self.n) {
            for (i, (b, s)) in self.buf.iter_mut().zip(chunk).enumerate() {
                *b = s * self.window[i];
            }
            self.fft.process(&mut self.buf);
            for (a, b) in self.acc.iter_mut().zip(&self.buf) {
                *a += b.norm_sqr();
            }
            self.count += 1;
        }
    }

    /// Take the averaged row in dB (fft-shifted), if anything was accumulated.
    pub fn take_db(&mut self) -> Option<Vec<f32>> {
        if self.count == 0 {
            return None;
        }
        let n = self.n;
        let inv = 1.0 / self.count as f32;
        let mut out = vec![0.0; n];
        for i in 0..n {
            let src = (i + n / 2) % n;
            out[i] = 10.0 * (self.acc[src] * inv + 1e-12).log10();
        }
        self.acc.iter_mut().for_each(|a| *a = 0.0);
        self.count = 0;
        // kill the DC spike of the RTL-SDR
        let c = n / 2;
        if n > 8 {
            let fill = (out[c - 3] + out[c + 3]) * 0.5;
            for v in &mut out[c - 1..=c + 1] {
                *v = fill;
            }
        }
        Some(out)
    }
}

/// Windowed-sinc low-pass FIR. `cutoff` is normalized to the sample rate (0..0.5).
pub fn lowpass(ntaps: usize, cutoff: f32) -> Vec<f32> {
    let m = (ntaps - 1) as f32;
    let mut h: Vec<f32> = (0..ntaps)
        .map(|i| {
            let x = i as f32 - m / 2.0;
            let sinc = if x == 0.0 { 2.0 * cutoff } else { (TAU * cutoff * x).sin() / (PI * x) };
            let w = 0.42 - 0.5 * (TAU * i as f32 / m).cos() + 0.08 * (2.0 * TAU * i as f32 / m).cos();
            sinc * w
        })
        .collect();
    let s: f32 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= s);
    h
}

/// Root-raised-cosine taps for `sps` samples/symbol.
pub fn rrc(ntaps: usize, sps: f32, alpha: f32) -> Vec<f32> {
    let m = (ntaps - 1) as f32 / 2.0;
    let mut h: Vec<f32> = (0..ntaps)
        .map(|i| {
            let t = (i as f32 - m) / sps;
            if t.abs() < 1e-6 {
                1.0 - alpha + 4.0 * alpha / PI
            } else if (t.abs() - 1.0 / (4.0 * alpha)).abs() < 1e-4 {
                alpha / 2f32.sqrt() * ((1.0 + 2.0 / PI) * (PI / (4.0 * alpha)).sin() + (1.0 - 2.0 / PI) * (PI / (4.0 * alpha)).cos())
            } else {
                ((PI * t * (1.0 - alpha)).sin() + 4.0 * alpha * t * (PI * t * (1.0 + alpha)).cos())
                    / (PI * t * (1.0 - (4.0 * alpha * t).powi(2)))
            }
        })
        .collect();
    let e: f32 = h.iter().map(|v| v * v).sum::<f32>().sqrt();
    h.iter_mut().for_each(|v| *v /= e);
    h
}

/// Complex FIR decimator.
pub struct Decim {
    taps: Vec<f32>,
    factor: usize,
    hist: Vec<Complex32>,
    phase: usize,
}

impl Decim {
    pub fn new(factor: usize, cutoff_norm: f32, ntaps: usize) -> Self {
        Self { taps: lowpass(ntaps, cutoff_norm), factor, hist: vec![Complex32::default(); ntaps], phase: 0 }
    }
    /// Plain filter (factor 1) with custom taps.
    pub fn with_taps(taps: Vec<f32>, factor: usize) -> Self {
        let n = taps.len();
        Self { taps, factor, hist: vec![Complex32::default(); n], phase: 0 }
    }
    pub fn process(&mut self, x: &[Complex32], out: &mut Vec<Complex32>) {
        out.clear();
        let nt = self.taps.len();
        // history + input in one buffer for a simple convolution
        let mut buf = Vec::with_capacity(nt + x.len());
        buf.extend_from_slice(&self.hist[1..]);
        buf.extend_from_slice(x);
        let mut i = self.phase;
        while i < x.len() {
            let w = &buf[i..i + nt];
            let mut acc = Complex32::default();
            for (s, t) in w.iter().zip(self.taps.iter().rev()) {
                acc += s * *t;
            }
            out.push(acc);
            i += self.factor;
        }
        self.phase = i - x.len();
        let tail = buf.len() - (nt - 1);
        self.hist[1..].copy_from_slice(&buf[tail..]);
    }
}

/// Real FIR decimator (audio).
pub struct DecimReal {
    taps: Vec<f32>,
    factor: usize,
    hist: Vec<f32>,
    phase: usize,
}

impl DecimReal {
    pub fn new(factor: usize, cutoff_norm: f32, ntaps: usize) -> Self {
        Self { taps: lowpass(ntaps, cutoff_norm), factor, hist: vec![0.0; ntaps], phase: 0 }
    }
    pub fn process(&mut self, x: &[f32], out: &mut Vec<f32>) {
        out.clear();
        let nt = self.taps.len();
        let mut buf = Vec::with_capacity(nt + x.len());
        buf.extend_from_slice(&self.hist[1..]);
        buf.extend_from_slice(x);
        let mut i = self.phase;
        while i < x.len() {
            let acc: f32 = buf[i..i + nt].iter().zip(self.taps.iter().rev()).map(|(a, b)| a * b).sum();
            out.push(acc);
            i += self.factor;
        }
        self.phase = i - x.len();
        let tail = buf.len() - (nt - 1);
        self.hist[1..].copy_from_slice(&buf[tail..]);
    }
}

/// Numerically controlled oscillator / frequency shifter.
pub struct Nco {
    phase: f64,
    pub freq_hz: f64,
    rate: f64,
}

impl Nco {
    pub fn new(freq_hz: f64, rate: f64) -> Self {
        Self { phase: 0.0, freq_hz, rate }
    }
    /// Shift `x` by `freq_hz` in place.
    pub fn mix(&mut self, x: &mut [Complex32]) {
        let inc = std::f64::consts::TAU * self.freq_hz / self.rate;
        let mut rot = Complex32::from_polar(1.0, self.phase as f32);
        let step = Complex32::from_polar(1.0, inc as f32);
        for (k, s) in x.iter_mut().enumerate() {
            *s *= rot;
            rot *= step;
            if k % 1024 == 1023 {
                rot /= rot.norm(); // renormalize
            }
        }
        self.phase = (self.phase + inc * x.len() as f64) % std::f64::consts::TAU;
    }
}

/// Quadrature FM discriminator.
pub struct FmDemod {
    prev: Complex32,
    gain: f32,
}

impl FmDemod {
    /// `deviation` in Hz at sample rate `rate` maps to ±1.0 output.
    pub fn new(deviation: f32, rate: f32) -> Self {
        Self { prev: Complex32::new(1.0, 0.0), gain: rate / (TAU * deviation) }
    }
    pub fn process(&mut self, x: &[Complex32], out: &mut Vec<f32>) {
        out.clear();
        for s in x {
            let d = s * self.prev.conj();
            out.push(d.arg() * self.gain);
            self.prev = *s;
        }
    }
}

/// Single-pole de-emphasis filter (50 µs in Europe).
pub struct Deemph {
    a: f32,
    y: f32,
}

impl Deemph {
    pub fn new(tau: f32, rate: f32) -> Self {
        Self { a: (-1.0 / (tau * rate)).exp(), y: 0.0 }
    }
    pub fn process(&mut self, x: &mut [f32]) {
        for v in x {
            self.y = self.a * self.y + (1.0 - self.a) * *v;
            *v = self.y;
        }
    }
}

/// DC blocker for AM audio.
pub struct DcBlock {
    x1: f32,
    y1: f32,
}

impl DcBlock {
    pub fn new() -> Self { Self { x1: 0.0, y1: 0.0 } }
    pub fn process(&mut self, x: &mut [f32]) {
        for v in x {
            let y = *v - self.x1 + 0.995 * self.y1;
            self.x1 = *v;
            self.y1 = y;
            *v = y;
        }
    }
}

/// Mean power in dBFS.
pub fn power_db(x: &[Complex32]) -> f32 {
    if x.is_empty() {
        return -120.0;
    }
    let p: f32 = x.iter().map(|s| s.norm_sqr()).sum::<f32>() / x.len() as f32;
    10.0 * (p + 1e-12).log10()
}

/// Downsample a dB row to at most `max` points by taking the max of each group.
pub fn decimate_row(row: &[f32], max: usize) -> Vec<f32> {
    if row.len() <= max {
        return row.to_vec();
    }
    let g = row.len() as f32 / max as f32;
    (0..max)
        .map(|i| {
            let a = (i as f32 * g) as usize;
            let b = (((i + 1) as f32 * g) as usize).min(row.len()).max(a + 1);
            row[a..b].iter().cloned().fold(f32::MIN, f32::max)
        })
        .collect()
}

/// Rough noise floor estimate (median).
pub fn noise_floor(row: &[f32]) -> f32 {
    if row.is_empty() {
        return -100.0;
    }
    let mut v = row.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Simple peak finder: returns (bin, dB) of local maxima `thresh` dB above floor.
pub fn find_peaks(row: &[f32], thresh: f32, min_sep: usize, max_peaks: usize) -> Vec<(usize, f32)> {
    let floor = noise_floor(row);
    let mut peaks: Vec<(usize, f32)> = vec![];
    for i in 2..row.len().saturating_sub(2) {
        let v = row[i];
        if v > floor + thresh && v >= row[i - 1] && v >= row[i + 1] && v >= row[i - 2] && v >= row[i + 2] {
            peaks.push((i, v));
        }
    }
    peaks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    let mut sel: Vec<(usize, f32)> = vec![];
    for p in peaks {
        if sel.iter().all(|s| (s.0 as i64 - p.0 as i64).unsigned_abs() as usize >= min_sep) {
            sel.push(p);
            if sel.len() >= max_peaks {
                break;
            }
        }
    }
    sel.sort_by_key(|p| p.0);
    sel
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decim_tone_survives() {
        let rate = 1_000_000.0;
        let x: Vec<Complex32> = (0..100_000).map(|i| Complex32::from_polar(1.0, TAU * 10_000.0 * i as f32 / rate)).collect();
        let mut d = Decim::new(10, 0.04, 63);
        let mut out = vec![];
        d.process(&x[..33_333], &mut out);
        let mut o2 = vec![];
        d.process(&x[33_333..], &mut o2);
        out.extend(o2);
        assert!((out.len() as i64 - 10_000).abs() <= 1);
        let p = power_db(&out[100..]);
        assert!(p.abs() < 0.5, "{p}");
    }
    #[test]
    fn fm_roundtrip() {
        let rate = 240_000.0;
        let mut ph = 0f32;
        let x: Vec<Complex32> = (0..24000).map(|i| {
            let m = (TAU * 1000.0 * i as f32 / rate).sin();
            ph += TAU * 75_000.0 * m / rate;
            Complex32::from_polar(1.0, ph)
        }).collect();
        let mut d = FmDemod::new(75_000.0, rate);
        let mut out = vec![];
        d.process(&x, &mut out);
        let peak = out[100..].iter().cloned().fold(0f32, f32::max);
        assert!((peak - 1.0).abs() < 0.05, "{peak}");
    }
}

/// Linear-interpolating resampler for real audio streams.
pub struct Resampler {
    step: f64,
    pos: f64,
    last: f32,
}

impl Resampler {
    pub fn new(in_rate: f64, out_rate: f64) -> Self {
        Self { step: in_rate / out_rate, pos: 0.0, last: 0.0 }
    }
    pub fn process(&mut self, x: &[f32], out: &mut Vec<f32>) {
        out.clear();
        // pos is the fractional read position relative to x[0], with x[-1] = last
        while self.pos < x.len() as f64 - 1.0 {
            let i = self.pos.floor();
            let f = (self.pos - i) as f32;
            let a = if i < 0.0 { self.last } else { x[i as usize] };
            let b = x[(i + 1.0) as usize];
            out.push(a + (b - a) * f);
            self.pos += self.step;
        }
        self.pos -= x.len() as f64;
        if let Some(l) = x.last() { self.last = *l; }
    }
}
