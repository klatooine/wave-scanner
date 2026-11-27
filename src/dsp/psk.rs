//! QPSK / OQPSK receiver (AGC → RRC → carrier + symbol timing recovery) used to show a live
//! constellation and lock indicator for Meteor-M LRPT. Full LRPT decoding (Viterbi, RS,
//! CCSDS, JPEG) is delegated to SatDump on the recorded baseband.
use super::rrc;
use num_complex::Complex32;
use std::f32::consts::TAU;

pub struct PskRx {
    sps: f32,
    oqpsk: bool,
    taps: Vec<f32>,
    hist: Vec<Complex32>,
    hpos: usize,
    agc: f32,
    // carrier loop (phase in rad, freq in rad/sample)
    phase: f32,
    freq: f32,
    // timing
    buf: Vec<Complex32>,
    base: f64,   // absolute index of buf[0]
    count: f64,  // absolute index of next pushed sample
    strobe: f64, // absolute position of the next I strobe
    prev: Complex32,
    amp: f32,
    err_avg: f32,
    pub lock: f32,
    pub carrier_hz: f32,
    rate: f32,
}

impl PskRx {
    pub fn new(rate: f32, baud: f32, oqpsk: bool) -> Self {
        let sps = rate / baud;
        let ntaps = ((sps * 10.0) as usize) | 1;
        Self {
            sps, oqpsk,
            taps: rrc(ntaps, sps, 0.6),
            hist: vec![Complex32::default(); ntaps * 2],
            hpos: 0,
            agc: 0.1,
            phase: 0.0, freq: 0.0,
            buf: Vec::with_capacity(4096),
            base: 0.0, count: 0.0, strobe: sps as f64 * 2.0,
            prev: Complex32::default(),
            amp: 1.0, err_avg: 1.0,
            lock: 0.0, carrier_hz: 0.0, rate,
        }
    }

    fn at(&self, pos: f64) -> Complex32 {
        let x = pos - self.base;
        let i = x.floor() as usize;
        let f = (x - i as f64) as f32;
        let a = self.buf[i.min(self.buf.len() - 1)];
        let b = self.buf[(i + 1).min(self.buf.len() - 1)];
        a * (1.0 - f) + b * f
    }

    /// Process baseband samples; pushes recovered (unit-normalized) symbols into `syms`.
    pub fn process(&mut self, x: &[Complex32], syms: &mut Vec<Complex32>) {
        let nt = self.taps.len();
        let sps = self.sps as f64;
        let half = if self.oqpsk { sps / 2.0 } else { 0.0 };
        // loop gains: wide while acquiring, narrow when locked
        for s in x {
            // AGC (slow) + RRC matched filter (double-buffered history for a contiguous window)
            self.agc += (s.norm() - self.agc) * 1e-4;
            let v = s / self.agc.max(1e-6);
            self.hist[self.hpos] = v;
            self.hist[self.hpos + nt] = v;
            self.hpos = (self.hpos + 1) % nt;
            let w = &self.hist[self.hpos..self.hpos + nt];
            let mut acc = Complex32::default();
            for (h, t) in w.iter().zip(&self.taps) {
                acc += h * *t;
            }
            // carrier NCO
            let y = acc * Complex32::from_polar(1.0, -self.phase);
            self.phase += self.freq;
            if self.phase > TAU { self.phase -= TAU; } else if self.phase < 0.0 { self.phase += TAU; }
            self.buf.push(y);
            self.count += 1.0;

            // emit symbols whose samples (incl. the offset Q strobe) are available
            while self.strobe + half + 1.0 < self.count && self.strobe - sps / 2.0 >= self.base {
                let si = self.at(self.strobe);
                let sq = self.at(self.strobe + half);
                let mi = self.at(self.strobe - sps / 2.0);
                let mq = self.at(self.strobe + half - sps / 2.0);
                let cur = Complex32::new(si.re, sq.im);
                // amplitude normalization
                let mag = (cur.re.abs() + cur.im.abs()) * 0.5;
                self.amp += (mag - self.amp) * 0.01;
                let a = self.amp.max(1e-6);
                let sym = cur / a; // ideal points at (±1, ±1)
                // Gardner timing error (per rail)
                let te = ((cur.re - self.prev.re) * mi.re + (cur.im - self.prev.im) * mq.im) / (a * a);
                self.prev = cur;
                // decision-directed phase error
                let dec = Complex32::new(sym.re.signum(), sym.im.signum());
                let pe = (dec.re * sym.im - dec.im * sym.re) * 0.5;
                let pe = pe.clamp(-1.0, 1.0);
                let locked = self.lock > 0.6;
                let (alpha, beta) = if locked { (0.02, 0.0002) } else { (0.06, 0.0015) };
                self.phase += alpha * pe;
                self.freq += beta * pe / self.sps;
                self.freq = self.freq.clamp(-0.4, 0.4);
                let e = ((sym - dec).norm() / std::f32::consts::SQRT_2).min(1.0);
                self.err_avg += (e - self.err_avg) * 0.005;
                self.lock = (1.0 - self.err_avg * 1.6).clamp(0.0, 1.0);
                syms.push(sym * std::f32::consts::FRAC_1_SQRT_2);
                self.strobe += sps - (te.clamp(-1.0, 1.0) as f64) * sps * if locked { 0.005 } else { 0.02 };
            }
            // drop consumed history
            let keep_from = (self.strobe - sps * 1.5).floor();
            if keep_from - self.base > 2048.0 {
                let d = (keep_from - self.base) as usize;
                self.buf.drain(..d);
                self.base += d as f64;
            }
        }
        self.carrier_hz = self.freq * self.rate / TAU;
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn rrc_t(t: f32, a: f32) -> f32 {
        if t.abs() < 1e-6 { return 1.0 - a + 4.0 * a / PI; }
        if (t.abs() - 1.0 / (4.0 * a)).abs() < 1e-4 {
            return a / 2f32.sqrt() * ((1.0 + 2.0 / PI) * (PI / (4.0 * a)).sin() + (1.0 - 2.0 / PI) * (PI / (4.0 * a)).cos());
        }
        ((PI * t * (1.0 - a)).sin() + 4.0 * a * t * (PI * t * (1.0 + a)).cos()) / (PI * t * (1.0 - (4.0 * a * t).powi(2)))
    }

    /// Synthetic (O)QPSK at `rate` with carrier offset `cfo` Hz.
    pub fn synth(rate: f32, baud: f32, n: usize, cfo: f32, oqpsk: bool, noise: f32) -> Vec<Complex32> {
        let nsym = (n as f32 * baud / rate) as usize + 20;
        let mut seed = 7u64;
        let mut rnd = || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) as u32 };
        let syms: Vec<(f32, f32)> = (0..nsym).map(|_| { let r = rnd(); (if r & 1 == 0 { 1.0 } else { -1.0 }, if r & 2 == 0 { 1.0 } else { -1.0 }) }).collect();
        let t_sym = 1.0 / baud;
        (0..n).map(|i| {
            let t = i as f32 / rate;
            let k0 = (t / t_sym) as isize;
            let (mut re, mut im) = (0.0, 0.0);
            for k in (k0 - 8).max(0)..(k0 + 8).min(nsym as isize) {
                let (a, b) = syms[k as usize];
                re += a * rrc_t((t - k as f32 * t_sym) / t_sym, 0.6);
                let tq = if oqpsk { t - t_sym / 2.0 } else { t };
                im += b * rrc_t((tq - k as f32 * t_sym) / t_sym, 0.6);
            }
            let nz = Complex32::new(((rnd() % 1000) as f32 / 500.0 - 1.0) * noise, ((rnd() % 1000) as f32 / 500.0 - 1.0) * noise);
            Complex32::new(re, im) * Complex32::from_polar(0.3, TAU * cfo * t + 0.7) + nz
        }).collect()
    }

    fn run(oqpsk: bool, cfo: f32) -> f32 {
        let rate = 256_000.0;
        let x = synth(rate, 72_000.0, 256_000, cfo, oqpsk, 0.02);
        let mut rx = PskRx::new(rate, 72_000.0, oqpsk);
        let mut syms = vec![];
        for c in x.chunks(12_800) { rx.process(c, &mut syms); }
        rx.lock
    }

    #[test]
    fn qpsk_locks() {
        let l = run(false, 800.0);
        assert!(l > 0.6, "qpsk lock {l}");
    }
    #[test]
    fn oqpsk_locks() {
        let l = run(true, -1200.0);
        assert!(l > 0.6, "oqpsk lock {l}");
    }
}

#[cfg(test)]
mod sweep_tests {
    use super::*;
    #[test]
    fn report() {
        for oq in [false, true] {
            for cfo in [0.0f32, 500.0, 1500.0, 3000.0, -4000.0, 6000.0] {
                let x = super::tests::synth(256_000.0, 72_000.0, 512_000, cfo, oq, 0.05);
                let mut rx = PskRx::new(256_000.0, 72_000.0, oq);
                let mut s = vec![];
                for c in x.chunks(12_800) { rx.process(c, &mut s); }
                println!("oqpsk={oq} cfo={cfo:6} lock={:.2} est={:.0}Hz", rx.lock, rx.carrier_hz);
            }
        }
        let mut seed = 1u64;
        let noise: Vec<Complex32> = (0..256_000).map(|_| { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1); Complex32::new(((seed >> 40) as f32 / 8.4e6) - 1.0, ((seed >> 20 & 0xFFFFF) as f32 / 524288.0) - 1.0) }).collect();
        let mut rx = PskRx::new(256_000.0, 72_000.0, true);
        let mut s = vec![];
        rx.process(&noise, &mut s);
        println!("noise lock={:.2}", rx.lock);
        assert!(rx.lock < 0.45);
    }
}
