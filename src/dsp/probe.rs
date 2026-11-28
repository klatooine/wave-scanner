//! Blind analysis of an unknown narrowband signal: FM-discriminates it, counts the
//! frequency levels (analog vs 2-FSK vs 4-FSK), estimates the symbol rate, slices raw bits
//! and suggests what it could be. Used by HUNT for channels nothing decoded.
use num_complex::Complex32;

const RATE: f32 = 48_000.0;
/// mean squared distance to the nearest level (in units of the level span) below which the eye counts as open
const EYE_OPEN: f32 = 0.012;

#[derive(Clone, Debug, Default)]
pub struct ProbeResult {
    /// samples analysed (only while the signal was on)
    pub active_s: f32,
    pub levels: usize,
    pub deviation_hz: f32,
    pub baud: Option<f32>,
    pub bits: Vec<u8>,
    pub kind: String,
    pub verdict: String,
}

impl ProbeResult {
    pub fn hex(&self) -> String {
        self.bits.chunks(16).enumerate().map(|(i, c)| {
            format!("{:04x}  {}", i * 16, c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "))
        }).collect::<Vec<_>>().join("\n")
    }
}

pub struct Probe {
    /// complex sample rate of what is pushed (48 kHz unless built with `with_rate`)
    rate: f32,
    last: Complex32,
    /// instantaneous frequency (Hz) of samples above the power gate
    f: Vec<f32>,
    gate: f32,
}

impl Default for Probe {
    fn default() -> Self { Self::with_rate(RATE) }
}

impl Probe {
    pub fn with_rate(rate: f32) -> Self { Self { rate, last: Complex32::default(), f: vec![], gate: 0.0 } }

    pub fn clear(&mut self) { self.f.clear(); }
    /// Feed 48 kHz complex samples. `gate` = linear power above which the signal counts as "on".
    pub fn push(&mut self, x: &[Complex32], gate: f32) {
        self.gate = gate;
        for &z in x {
            let d = z * self.last.conj();
            self.last = z;
            if z.norm_sqr() > gate {
                self.f.push(d.arg() * self.rate / std::f32::consts::TAU);
            }
        }
        let keep = (self.rate * 3.0) as usize;
        if self.f.len() > keep {
            let drop = self.f.len() - keep;
            self.f.drain(..drop);
        }
    }

    pub fn analyze(&self, decoded: &str) -> ProbeResult {
        let mut r = ProbeResult { active_s: self.f.len() as f32 / self.rate, ..Default::default() };
        if (self.f.len() as f32) < self.rate * 0.1 {
            r.kind = "too little signal".into();
            r.verdict = "The channel was only briefly active (or very weak) while we listened — not enough to analyse. It may be a short burst, an intermittent carrier, or an intermodulation product of a strong nearby signal.".into();
            return r;
        }
        // light smoothing (≈0.1 ms) to tame noise without blurring symbols
        let sm = boxcar(&self.f, 5);
        let mut sorted = sm.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p = |q: f32| sorted[((sorted.len() - 1) as f32 * q) as usize];
        let (lo, hi) = (p(0.02), p(0.98));
        let mid = (lo + hi) / 2.0;
        r.deviation_hz = (hi - lo) / 2.0;
        // level histogram → candidate level positions
        let nb = 48;
        let mut h = vec![0usize; nb];
        for v in &sm {
            if *v < lo || *v > hi { continue; }
            let i = (((v - lo) / (hi - lo).max(1.0)) * (nb - 1) as f32) as usize;
            h[i.min(nb - 1)] += 1;
        }
        let hs = boxcar_usize(&h, 3);
        let max = hs.iter().cloned().fold(0.0f32, f32::max);
        let mut peaks = vec![];
        for i in 0..nb {
            let l = if i > 0 { hs[i - 1] } else { 0.0 };
            let rr = if i + 1 < nb { hs[i + 1] } else { 0.0 };
            if hs[i] >= l && hs[i] > rr && hs[i] > max * 0.2 { peaks.push(lo + (hi - lo) * i as f32 / (nb - 1) as f32); }
        }
        // Eye test: sampled once per symbol at the right phase, FSK sits on its levels; analog
        // audio (even a pure tone, whose histogram also has two peaks) does not. Try 2 and 4
        // evenly spaced levels at every standard symbol rate and keep the most open eye.
        let span = hi - lo;
        r.deviation_hz = span / 2.0;
        // 1) symbol rate: |d/dt| of a digital signal pulses at every symbol boundary, so it has
        //    a spectral line at the symbol rate (and not at its sub-multiples)
        let d: Vec<f32> = sm.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
        let mean = d.iter().sum::<f32>() / d.len() as f32;
        let total = d.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / d.len() as f32;
        let cands = [512.0f32, 1200.0, 1600.0, 2400.0, 3600.0, 4800.0, 9600.0];
        let line = cands.iter().map(|&f| {
            let w = std::f32::consts::TAU * f / self.rate;
            let (mut re, mut im) = (0f32, 0f32);
            for (i, v) in d.iter().enumerate() { let a = w * i as f32; re += (v - mean) * a.cos(); im += (v - mean) * a.sin(); }
            (f, (re * re + im * im) / (d.len() as f32).powi(2))
        }).fold((0.0, 0.0), |b: (f32, f32), x| if x.1 > b.1 { x } else { b });
        // 2) eye test at that rate: sampled once per symbol at the right phase, FSK sits on its
        //    levels; analog audio (even a pure tone, whose histogram also has two peaks) does not
        let eye = |nl: usize, baud: f32| -> f32 {
            let lv: Vec<f32> = (0..nl).map(|k| lo + span * k as f32 / (nl - 1) as f32).collect();
            let sps = self.rate / baud;
            (0..12).map(|ph| {
                let mut t = ph as f32 * sps / 12.0;
                let (mut err, mut n) = (0f32, 0f32);
                while (t as usize) < sm.len() && n < 4000.0 {
                    let v = sm[t as usize];
                    let e = lv.iter().map(|l| (v - l).abs()).fold(f32::MAX, f32::min) / span.max(1.0);
                    err += e * e;
                    n += 1.0;
                    t += sps;
                }
                err / n.max(1.0)
            }).fold(f32::MAX, f32::min)
        };
        r.levels = 1;
        if line.1 > total * 0.002 && peaks.len() >= 2 {
            if eye(2, line.0) < EYE_OPEN { r.levels = 2; r.baud = Some(line.0); }
            else if eye(4, line.0) < EYE_OPEN { r.levels = 4; r.baud = Some(line.0); }
        }
        // raw bits at the estimated rate
        if let Some(b) = r.baud {
            let sps = self.rate / b;
            // align to the first crossing
            let start = (1..sm.len()).find(|&i| (sm[i - 1] - mid) * (sm[i] - mid) < 0.0).unwrap_or(0) as f32 + sps / 2.0;
            let mut bits: Vec<u8> = vec![];
            let mut t = start;
            while (t as usize) < sm.len() && bits.len() < 8 * 128 {
                let v = sm[t as usize] - mid;
                if r.levels == 4 {
                    // DMR/P25-style dibit mapping: +3 → 01, +1 → 00, −1 → 10, −3 → 11
                    let d = r.deviation_hz / 2.0;
                    let (a, c) = if v > d { (0, 1) } else if v > 0.0 { (0, 0) } else if v > -d { (1, 0) } else { (1, 1) };
                    bits.push(a);
                    bits.push(c);
                } else {
                    bits.push((v > 0.0) as u8);
                }
                t += sps;
            }
            r.bits = bits.chunks(8).filter(|c| c.len() == 8).map(|c| c.iter().fold(0u8, |a, b| (a << 1) | b)).collect();
        }
        let (kind, verdict) = classify(&r, decoded);
        r.kind = kind;
        r.verdict = verdict;
        r
    }
}

fn classify(r: &ProbeResult, decoded: &str) -> (String, String) {
    let dev = r.deviation_hz;
    let baud = r.baud.unwrap_or(0.0);
    let near = |x: f32| (baud - x).abs() / x < 0.03;
    if !decoded.is_empty() {
        return (format!("decoded as {decoded}"), format!("The {decoded} decoder recognised this channel. Click it to listen, or open it in DIGITAL DATA for a dedicated decoder."));
    }
    match r.levels {
        1 if dev < 300.0 => ("unmodulated carrier".into(), "A steady carrier with almost no frequency movement: a beacon, an idle transmitter, a local oscillator leak or a receiver spur (try another gain — spurs move or vanish).".into()),
        1 => ("analog FM (voice?)".into(), format!("No discrete levels — the frequency moves smoothly (±{:.1} kHz), which is how analog voice FM looks. Nothing to decode: listen to it.", dev / 1e3)),
        4 if near(4800.0) => ("4-FSK 4800 sym/s".into(), "Four-level FSK at 4800 symbols/s matches DMR and P25 (C4FM). DMR didn't sync: it may be P25 (not supported yet), an encrypted/idle DMR carrier between bursts, or too weak — see the hex dump for the raw dibits.".into()),
        4 if near(2400.0) => ("4-FSK 2400 sym/s".into(), "Four-level FSK at 2400 symbols/s: typical of dPMR / dPMR446 and NXDN 4800. These protocols aren't decoded here yet; the hex dump shows the raw dibits.".into()),
        4 => ("4-level FSK".into(), format!("Four frequency levels{} — a digital voice/data system. Not one of the decoders here recognised it.", r.baud.map(|b| format!(" at ~{b:.0} symbols/s")).unwrap_or_default())),
        2 if near(1200.0) || near(512.0) || near(2400.0) => ("2-FSK pager-like".into(), format!("Two-level FSK at {baud:.0} baud is the POCSAG pager family, but no POCSAG sync word was found: weak signal, inverted polarity variant, or a different protocol using the same rate (telemetry, FLEX at 1600)."))
        ,
        2 if near(9600.0) => ("2-FSK 9600 baud".into(), "9600 baud two-level FSK: AIS-like GMSK, packet radio or industrial telemetry.".into()),
        2 => ("2-level FSK".into(), format!("Two frequency levels{} — digital data (telemetry, remote control, paging…). No decoder here matched.", r.baud.map(|b| format!(" at ~{b:.0} baud")).unwrap_or_default())),
        _ => ("unknown".into(), "Could not characterise it.".into()),
    }
}

fn boxcar(x: &[f32], n: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(x.len());
    let mut acc = 0.0;
    for i in 0..x.len() {
        acc += x[i];
        if i >= n { acc -= x[i - n]; }
        out.push(acc / (i + 1).min(n) as f32);
    }
    out
}

fn boxcar_usize(x: &[usize], n: usize) -> Vec<f32> {
    (0..x.len()).map(|i| {
        let a = i.saturating_sub(n / 2);
        let b = (i + n / 2 + 1).min(x.len());
        x[a..b].iter().sum::<usize>() as f32 / (b - a) as f32
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn fsk(levels: &[f32], baud: f32, n_sym: usize) -> Vec<Complex32> {
        let sps = RATE / baud;
        let mut ph = 0f32;
        let mut seed = 12345u32;
        let mut out = vec![];
        for _ in 0..n_sym {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            let f = levels[(seed >> 16) as usize % levels.len()];
            for _ in 0..sps.round() as usize {
                ph += TAU * f / RATE;
                out.push(Complex32::from_polar(0.5, ph));
            }
        }
        out
    }

    #[test]
    fn fsk_survives_noise() {
        // 4-FSK at ~14 dB SNR
        let mut seed = 99u32;
        let mut rnd = || { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 8) as f32 / 16_777_216.0 - 0.5 };
        let x: Vec<Complex32> = fsk(&[-1944.0, -648.0, 648.0, 1944.0], 4800.0, 9000).into_iter().map(|z| z + Complex32::new(rnd(), rnd()) * 0.25).collect();
        let mut p = Probe::default();
        p.push(&x, 0.01);
        let r = p.analyze("");
        assert_eq!((r.levels, r.baud), (4, Some(4800.0)), "{r:?}");
        let x: Vec<Complex32> = fsk(&[-4500.0, 4500.0], 1200.0, 2500).into_iter().map(|z| z + Complex32::new(rnd(), rnd()) * 0.25).collect();
        let mut p = Probe::default();
        p.push(&x, 0.01);
        let r = p.analyze("");
        assert_eq!((r.levels, r.baud), (2, Some(1200.0)), "{r:?}");
    }

    #[test]
    fn classifies_fsk_and_analog() {
        let mut p = Probe::default();
        p.push(&fsk(&[-1944.0, -648.0, 648.0, 1944.0], 4800.0, 9000), 0.01);
        let r = p.analyze("");
        assert_eq!(r.levels, 4, "{r:?}");
        assert_eq!(r.baud, Some(4800.0));
        assert!(!r.bits.is_empty());

        let mut p = Probe::default();
        p.push(&fsk(&[-4500.0, 4500.0], 1200.0, 2500), 0.01);
        let r = p.analyze("");
        assert_eq!(r.levels, 2);
        assert_eq!(r.baud, Some(1200.0));
        assert!(r.kind.contains("pager"));

        // analog: sum of tones (voice-like)
        let mut p = Probe::default();
        let mut ph = 0f32;
        let x: Vec<Complex32> = (0..96_000).map(|i| {
            let t = i as f32 / RATE;
            let m = 0.5 * (TAU * 400.0 * t).sin() + 0.3 * (TAU * 1170.0 * t).sin() + 0.2 * (TAU * 2310.0 * t).sin();
            ph += TAU * 2500.0 * m / RATE;
            Complex32::from_polar(0.5, ph)
        }).collect();
        p.push(&x, 0.01);
        assert_eq!(p.analyze("").levels, 1);

        // a single test tone: its histogram has two peaks like 2-FSK, but the eye is closed
        let mut p = Probe::default();
        let mut ph = 0f32;
        let x: Vec<Complex32> = (0..96_000).map(|i| {
            let m = (TAU * 1000.0 * i as f32 / RATE).sin();
            ph += TAU * 3000.0 * m / RATE;
            Complex32::from_polar(0.5, ph)
        }).collect();
        p.push(&x, 0.01);
        assert_eq!(p.analyze("").levels, 1, "pure tone must not look like FSK");
    }
}
