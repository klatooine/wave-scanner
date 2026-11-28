//! Live spectrum analyser + waterfall, persistent carrier list and a signal analyzer that
//! channelizes one carrier for detailed measurements (bandwidth, SNR, envelope, instantaneous
//! frequency, IQ, modulation guess) and RDS identification of FM stations.
use super::{Cmd, Ctx, Demod, Listen};
use crate::audio::{AudioOut, AUDIO_RATE};
use crate::dsp::{DcBlock, Deemph, DecimReal, Resampler};
use crate::dsp::{self, rds::RdsDecoder, Decim, FmDemod, Nco, Spectrum};
use crate::sdr;
use crate::decoders::Decoded;
use crate::state::{Carrier, ModeKind, Shared};
use anyhow::Result;
use num_complex::Complex32;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Params {
    pub center_hz: f64,
    pub rate: u32,
    pub fft: usize,
    pub inspect: Option<f64>,
    pub auto_id: bool,
    pub listen: Listen,
    pub volume: f32,
}

/// Turns the analyzer channel into audio.
struct Listener {
    demod: Demod,
    pre: Option<Decim>,
    fm: FmDemod,
    deemph: Deemph,
    lp: DecimReal,
    dc: DcBlock,
    agc: f32,
    rs: Resampler,
}

impl Listener {
    fn new(demod: Demod, rate: f64) -> Self {
        let k = ((rate / AUDIO_RATE as f64).round() as usize).max(1);
        let (pre, crate_rate) = match demod {
            Demod::Wfm => (None, rate),
            Demod::Nfm => (Some(Decim::new(k, (6_500.0 / rate) as f32, 127)), rate / k as f64),
            Demod::Am => (Some(Decim::new(k, (5_000.0 / rate) as f32, 127)), rate / k as f64),
        };
        Self {
            demod,
            pre,
            fm: if demod == Demod::Wfm { FmDemod::new(75_000.0, rate as f32) } else { FmDemod::new(5_000.0, crate_rate as f32) },
            deemph: Deemph::new(50e-6, crate_rate as f32),
            lp: DecimReal::new(1, (if demod == Demod::Wfm { 15_000.0 } else { 4_000.0 } / crate_rate) as f32, 63),
            dc: DcBlock::new(),
            agc: 0.1,
            rs: Resampler::new(crate_rate, AUDIO_RATE as f64),
        }
    }

    fn process(&mut self, ch: &[Complex32], volume: f32, out: &mut Vec<f32>) -> f32 {
        let mut x = Vec::new();
        let src: &[Complex32] = match &mut self.pre {
            Some(d) => { d.process(ch, &mut x); &x }
            None => ch,
        };
        let mut a = Vec::new();
        match self.demod {
            Demod::Wfm => { self.fm.process(src, &mut a); self.deemph.process(&mut a); }
            Demod::Nfm => { self.fm.process(src, &mut a); a.iter_mut().for_each(|v| *v *= 0.6); }
            Demod::Am => {
                a.extend(src.iter().map(|c| c.norm()));
                let mean = a.iter().sum::<f32>() / a.len().max(1) as f32;
                self.agc += (mean - self.agc) * 0.2;
                self.dc.process(&mut a);
                let g = 0.5 / self.agc.max(1e-5);
                a.iter_mut().for_each(|v| *v *= g);
            }
        }
        let mut f = Vec::new();
        self.lp.process(&a, &mut f);
        self.rs.process(&f, out);
        out.iter_mut().for_each(|v| *v = (*v * volume).clamp(-1.0, 1.0));
        (out.iter().map(|v| v * v).sum::<f32>() / out.len().max(1) as f32).sqrt()
    }
}

const MAX_CARRIERS: usize = 400;

/// Bandwidth (Hz) of the peak at `i`: contiguous extent above peak-`drop` dB.
fn peak_bw(row: &[f32], i: usize, drop: f32, bin_hz: f64) -> f64 {
    let lvl = row[i] - drop;
    let mut a = i;
    while a > 0 && row[a - 1] > lvl { a -= 1; }
    let mut b = i;
    while b + 1 < row.len() && row[b + 1] > lvl { b += 1; }
    (b - a + 1) as f64 * bin_hz
}

fn update_carriers(s: &mut Shared, row: &[f32], center: f64, span: f64) {
    let n = row.len();
    if n < 16 { return; }
    let bin = span / n as f64;
    let floor = dsp::noise_floor(row);
    let now = chrono::Utc::now();
    let nowi = Instant::now();
    for (i, v) in dsp::find_peaks(row, 12.0, (n / 100).max(3), 24) {
        // ignore band edges (filter roll-off) and the DC spike region
        if i < n / 40 || i > n - n / 40 || (i as i64 - n as i64 / 2).abs() < 3 { continue; }
        let mut f = center - span / 2.0 + (i as f64 + 0.5) * bin;
        let fm_band = (87.5e6..108.0e6).contains(&f);
        // broadcast FM stations sit on a 50 kHz raster: snap so a station is always one entry
        if fm_band { f = (f / 50e3).round() * 50e3; }
        let bw = peak_bw(row, i, 20.0, bin).min(if fm_band { 250e3 } else { 150e3 });
        // match an existing carrier: FM band within 80 kHz, elsewhere within half the
        // (capped) bandwidth, min 5 kHz / 3 bins, max 25 kHz
        let tol = if fm_band { 80e3 } else { (bw / 2.0).clamp(5_000.0, 25_000.0).max(bin * 3.0) };
        let kind = s.station_name(f).cloned().unwrap_or_default();
        s.discoveries.record(f, bw, v, v - floor, "spectrum", &kind);
        match s.carriers.iter_mut().filter(|c| (c.freq - f).abs() < tol).min_by(|a, b| (a.freq - f).abs().partial_cmp(&(b.freq - f).abs()).unwrap()) {
            Some(c) => {
                c.last_seen = now;
                c.last_seen_i = nowi;
                c.last_db = v;
                c.snr_db = v - floor;
                c.hits += 1;
                if v > c.peak_db { c.peak_db = v; }
                // track the strongest reading's frequency/bandwidth
                c.bw_hz = c.bw_hz * 0.9 + bw * 0.1;
                // frequency: fixed on the FM raster, slow drift tracking elsewhere
                if !fm_band { c.freq = c.freq * 0.97 + f * 0.03; }
            }
            None => {
                let label = s.station_name(f).cloned();
                crate::data!("spectrum", "new carrier {:.4} MHz {:+.0} dB over floor, ~{:.1} kHz wide{}", f / 1e6, v - floor, bw / 1e3,
                    label.as_ref().map(|l| format!(" — {l}")).unwrap_or_default());
                s.carriers.push(Carrier { freq: f, first_seen: now, last_seen: now, last_seen_i: nowi, peak_db: v, last_db: v, snr_db: v - floor, bw_hz: bw, hits: 1, label });
            }
        }
    }
    if s.carriers.len() > MAX_CARRIERS {
        s.carriers.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        s.carriers.truncate(MAX_CARRIERS);
    }
    s.carriers.sort_by(|a, b| a.freq.partial_cmp(&b.freq).unwrap());
    // merge carriers that overlap (wideband signals produce several spectral peaks)
    let mut i = 0;
    while i + 1 < s.carriers.len() {
        let (a, b) = (&s.carriers[i], &s.carriers[i + 1]);
        let fm_band = (87.5e6..108.0e6).contains(&a.freq);
        let lim = if fm_band { 80e3 } else { (a.bw_hz.max(b.bw_hz) / 2.0).clamp(4_000.0, 25_000.0) };
        if (b.freq - a.freq) < lim {
            let b = s.carriers.remove(i + 1);
            let a = &mut s.carriers[i];
            let keep_b = b.bw_hz > a.bw_hz * 1.2;
            if keep_b { a.freq = b.freq; a.bw_hz = b.bw_hz; }
            a.first_seen = a.first_seen.min(b.first_seen);
            if b.last_seen > a.last_seen { a.last_seen = b.last_seen; a.last_seen_i = b.last_seen_i; a.last_db = b.last_db; a.snr_db = b.snr_db; }
            a.peak_db = a.peak_db.max(b.peak_db);
            a.hits += b.hits;
            if a.label.as_deref().map(|l| l.starts_with('~')).unwrap_or(true) && b.label.is_some() { a.label = b.label; }
        } else {
            i += 1;
        }
    }
}

/// Everything Inspect runs on a picked (non-broadcast) signal: the blind FSK probe plus every
/// native decoder at once ("try all"), on a ~50 kHz channel cut from the analyzer channel.
struct Deep {
    dec: Decim,
    rate: f32,
    probe: dsp::probe::Probe,
    decs: Vec<(&'static str, Box<dyn FnMut(&[Complex32], &mut Vec<Decoded>) + Send>)>,
    powers: std::collections::VecDeque<f32>,
    buf: Vec<Complex32>,
    out: Vec<Decoded>,
    hits: Vec<(&'static str, u32)>,
    last: Instant,
}

impl Deep {
    fn new(in_rate: f64) -> Self {
        let rate = (in_rate / 5.0) as f32;
        use crate::decoders::*;
        let mut acars = acars::AcarsDecoder::new(rate);
        let mut ais = ais::AisDecoder::new(rate);
        let mut aprs = aprs::AprsDecoder::new(rate);
        let mut pocsag = pocsag::PocsagDecoder::new(rate);
        let mut dmr = dmr::DmrDecoder::new(rate);
        Self {
            dec: Decim::new(5, (12_500.0 / in_rate) as f32, 95),
            rate,
            probe: dsp::probe::Probe::with_rate(rate),
            decs: vec![
                ("ACARS", Box::new(move |x: &[Complex32], o: &mut Vec<Decoded>| acars.process(x, o))),
                ("AIS", Box::new(move |x: &[Complex32], o: &mut Vec<Decoded>| ais.process(x, o))),
                ("APRS", Box::new(move |x: &[Complex32], o: &mut Vec<Decoded>| aprs.process(x, o))),
                ("POCSAG", Box::new(move |x: &[Complex32], o: &mut Vec<Decoded>| pocsag.process(x, o))),
                ("DMR", Box::new(move |x: &[Complex32], o: &mut Vec<Decoded>| dmr.process(x, o))),
            ],
            powers: Default::default(),
            buf: vec![],
            out: vec![],
            hits: vec![],
            last: Instant::now(),
        }
    }

    fn feed(&mut self, ch: &[Complex32], freq: f64, ctx: &Ctx, snapshot: (f64, f32, f32)) {
        self.buf.clear();
        self.dec.process(ch, &mut self.buf);
        if self.buf.is_empty() { return; }
        // analyse only while the signal is on (same gate as HUNT)
        let pw = self.buf.iter().map(|z| z.norm_sqr()).sum::<f32>() / self.buf.len() as f32;
        self.powers.push_back(pw);
        if self.powers.len() > 400 { self.powers.pop_front(); }
        let mut q: Vec<f32> = self.powers.iter().cloned().collect();
        q.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let (quiet, loud) = (q[q.len() / 5], q[q.len() * 9 / 10]);
        let gate = if loud > quiet * 8.0 { quiet * 4.0 } else { 0.0 };
        self.probe.push(&self.buf, gate);
        for (name, d) in self.decs.iter_mut() {
            let before = self.out.len();
            d(&self.buf, &mut self.out);
            let n = (self.out.len() - before) as u32;
            if n > 0 {
                match self.hits.iter_mut().find(|h| h.0 == *name) { Some(h) => h.1 += n, None => self.hits.push((name, n)) }
            }
        }
        let fresh: Vec<Decoded> = self.out.drain(..).collect();
        if fresh.is_empty() && self.last.elapsed() < Duration::from_millis(1000) { return; }
        let decoded = self.hits.iter().map(|h| h.0).collect::<Vec<_>>().join("+");
        let res = (self.last.elapsed() >= Duration::from_millis(1000)).then(|| { self.last = Instant::now(); self.probe.analyze(&decoded) });
        let mut s = ctx.shared.lock();
        let (bw, peak, snr) = snapshot;
        for d in &fresh {
            crate::okay!("inspect", "{} on {:.5} MHz: {} {}", d.proto, freq / 1e6, d.from, d.summary);
        }
        // label the saved signal with the decoder that matched most (2+ hits: one can be a fluke)
        if let Some(best) = self.hits.iter().filter(|h| h.1 >= 2).max_by_key(|h| h.1) {
            if !fresh.is_empty() { s.discoveries.record(freq, bw, peak, snr, "inspect", &format!("{} (decoded)", best.0)); }
        }
        let a = &mut s.analyzer;
        for d in fresh {
            let fields = d.fields.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("  ·  ");
            a.decoded.push(crate::state::InspectMsg { at: chrono::Local::now().format("%H:%M:%S").to_string(), proto: d.proto, from: d.from, summary: d.summary, fields });
        }
        let n = a.decoded.len();
        if n > 200 { a.decoded.drain(..n - 200); }
        a.decoder_hits = self.hits.clone();
        a.decoding = true;
        a.probe_rate = self.rate;
        if let Some(r) = res { a.probe = Some(r); }
    }
}

/// One channel under inspection.
struct Analyzer {
    freq: f64,
    nco: Nco,
    dec: Decim,
    rate: f64,
    zoom: Spectrum,
    narrow: Option<(f64, Decim)>,
    hist: Vec<Complex32>,
    fm: FmDemod,
    rds: RdsDecoder,
    mpx: Vec<f32>,
    last_pub: Instant,
    started: Instant,
    bw20: f64,
    wfm: bool,
    listener: Option<Listener>,
    deep: Option<Deep>,
}

impl Analyzer {
    fn new(freq: f64, center: f64, rate: u32) -> Self {
        let factor = ((rate as f64 / 256_000.0).round() as usize).max(1);
        let arate = rate as f64 / factor as f64;
        Self {
            freq,
            nco: Nco::new(-(freq - center), rate as f64),
            dec: Decim::new(factor, (115_000.0 / rate as f64) as f32, 95),
            rate: arate,
            zoom: Spectrum::new(1024),
            narrow: None,
            hist: Vec::with_capacity(8192),
            fm: FmDemod::new(75_000.0, arate as f32),
            rds: RdsDecoder::new(arate as f32),
            mpx: Vec::new(),
            last_pub: Instant::now(),
            started: Instant::now(),
            bw20: 0.0,
            wfm: (87.5e6..108.0e6).contains(&freq),
            listener: None,
            deep: None,
        }
    }

    fn retarget(&mut self, center: f64) {
        self.nco.freq_hz = -(self.freq - center);
    }

    /// Pick the demodulator for "auto" listening.
    fn auto_demod(&self) -> Demod {
        if self.wfm || self.bw20 > 100_000.0 { Demod::Wfm }
        else if (118e6..137e6).contains(&self.freq) || (108e6..118e6).contains(&self.freq) { Demod::Am }
        else { Demod::Nfm }
    }

    fn feed(&mut self, iq: &[Complex32], ctx: &Ctx, listen: Listen, volume: f32, audio: Option<&AudioOut>, deep: bool) {
        let mut x = iq.to_vec();
        self.nco.mix(&mut x);
        let mut ch = Vec::new();
        self.dec.process(&x, &mut ch);
        if let Some(out) = audio {
            let want = match listen { Listen::Off => None, Listen::Auto => Some(self.auto_demod()), Listen::Fixed(d) => Some(d) };
            match want {
                Some(d) => {
                    if self.listener.as_ref().map(|l| l.demod != d).unwrap_or(true) {
                        self.listener = Some(Listener::new(d, self.rate));
                        ctx.shared.lock().analyzer.listening = Some(d.name().to_string());
                    }
                    let mut a = Vec::new();
                    let lvl = self.listener.as_mut().unwrap().process(&ch, volume, &mut a);
                    out.push(&a);
                    ctx.shared.lock().analyzer.audio_level = lvl;
                }
                None => self.listener = None,
            }
        }
        self.zoom.feed(&ch);
        // Inspect: probe + try-all decoders (not for broadcast FM, which has RDS instead)
        if deep && !self.wfm && self.bw20 > 0.0 {
            let snap = { let s = ctx.shared.lock(); (self.bw20, s.analyzer.peak_db, s.analyzer.snr_db) };
            let rate = self.rate;
            self.deep.get_or_insert_with(|| Deep::new(rate)).feed(&ch, self.freq, ctx, snap);
        } else {
            self.deep = None;
        }
        if self.wfm {
            self.fm.process(&ch, &mut self.mpx);
            self.rds.process(&self.mpx);
        }
        // narrow channel filter matched to the measured bandwidth
        if self.bw20 > 0.0 {
            let want = (self.bw20 * 0.6).clamp(1_500.0, self.rate * 0.45);
            let rebuild = self.narrow.as_ref().map(|(b, _)| (b / want - 1.0).abs() > 0.3).unwrap_or(true);
            if rebuild {
                self.narrow = Some((want, Decim::new(1, (want / self.rate) as f32, 127)));
            }
        }
        let mut nb = Vec::new();
        match &mut self.narrow {
            Some((_, d)) => d.process(&ch, &mut nb),
            None => nb = ch,
        }
        self.hist.extend_from_slice(&nb);
        let n = self.hist.len();
        if n > 16_384 { self.hist.drain(..n - 16_384); }
        if self.last_pub.elapsed() < Duration::from_millis(250) { return; }
        self.last_pub = Instant::now();
        let Some(zoom) = self.zoom.take_db() else { return };
        self.publish(zoom, ctx);
    }

    fn publish(&mut self, zoom: Vec<f32>, ctx: &Ctx) {
        let n = zoom.len();
        let bin = self.rate / n as f64;
        let c = n / 2;
        // peak near the center (±40 kHz, or wider for broadcast FM)
        let win = (((if self.wfm { 90_000.0 } else { 40_000.0 }) / bin) as usize).min(c - 1);
        let (pi, pv) = (c - win..c + win).map(|i| (i, zoom[i])).fold((c, f32::MIN), |a, b| if b.1 > a.1 { b } else { a });
        let floor = dsp::noise_floor(&zoom);
        let bw20 = peak_bw(&zoom, pi, 20.0, bin).min(self.rate);
        let bw6 = peak_bw(&zoom, pi, 6.0, bin).min(self.rate);
        self.bw20 = bw20;
        // broadcast FM: by band, or anything this wide (re-evaluated, so a start-up glitch can't stick)
        self.wfm = (87.5e6..108.0e6).contains(&self.freq) || (bw20 > 100_000.0 && pv - floor > 10.0);
        let snr = pv - floor;
        // time-domain statistics on the narrow channel
        let h = &self.hist;
        let (env_cv, dev, kurt, duty) = if h.len() > 256 {
            let env: Vec<f32> = h.iter().map(|z| z.norm()).collect();
            let mean = env.iter().sum::<f32>() / env.len() as f32;
            let var = env.iter().map(|e| (e - mean).powi(2)).sum::<f32>() / env.len() as f32;
            let fr: Vec<f32> = h.windows(2).map(|w| (w[1] * w[0].conj()).arg() * self.rate as f32 / std::f32::consts::TAU).collect();
            let fm = fr.iter().sum::<f32>() / fr.len() as f32;
            let fv = fr.iter().map(|f| (f - fm).powi(2)).sum::<f32>() / fr.len() as f32;
            let k4 = fr.iter().map(|f| (f - fm).powi(4)).sum::<f32>() / fr.len() as f32;
            let on = env.iter().filter(|e| **e > mean * 0.5).count() as f32 / env.len() as f32;
            ((var.sqrt() / mean.max(1e-9)), fv.sqrt(), k4 / (fv * fv).max(1e-12), on)
        } else { (0.0, 0.0, 3.0, 1.0) };
        let band = crate::ui::pages::band_name(self.freq);
        let (guess, detail) = classify(snr, bw20, env_cv, dev, kurt, duty, self.wfm);
        // traces (last ~2k samples → 400 points)
        let tail: Vec<Complex32> = h.iter().rev().take(2000).rev().cloned().collect();
        let step = (tail.len() / 400).max(1);
        let envelope: Vec<f32> = tail.iter().step_by(step).map(|z| z.norm()).collect();
        let instfreq: Vec<f32> = tail.windows(2).step_by(step).map(|w| (w[1] * w[0].conj()).arg() * self.rate as f32 / std::f32::consts::TAU).collect();
        let m = tail.iter().map(|z| z.norm()).sum::<f32>() / tail.len().max(1) as f32;
        let iq: Vec<Complex32> = tail.iter().rev().take(500).map(|z| z / m.max(1e-9)).collect();
        let rds = (self.wfm && (self.rds.info.synced || self.rds.info.groups > 0)).then(|| self.rds.info.clone());
        let mut s = ctx.shared.lock();
        if let Some(name) = rds.as_ref().and_then(|r| r.label()) {
            s.learn_station(self.freq, &name, &ctx.cfg.store_dir());
            let f = self.freq;
            if let Some(c) = s.carriers.iter_mut().find(|c| (c.freq - f).abs() < 60_000.0) { c.label = Some(name); }
        } else if snr > 10.0 {
            let f = self.freq;
            let g = guess.clone();
            if let Some(c) = s.carriers.iter_mut().find(|c| (c.freq - f).abs() < (c.bw_hz / 2.0).max(5_000.0)) {
                if c.label.is_none() || c.label.as_deref().map(|l| l.starts_with('~')).unwrap_or(false) {
                    c.label = Some(format!("~{g}"));
                }
            }
        }
        let a = &mut s.analyzer;
        a.freq = Some(self.freq);
        a.rate = self.rate;
        a.zoom = zoom;
        a.bw20_hz = bw20;
        a.bw6_hz = bw6;
        a.peak_db = pv;
        a.floor_db = floor;
        a.snr_db = snr;
        a.offset_hz = (pi as f64 - c as f64) * bin;
        a.env_cv = env_cv;
        a.dev_hz = dev;
        a.envelope = envelope;
        a.instfreq = instfreq;
        a.iq = iq;
        a.guess = format!("{guess}");
        a.detail = format!("{detail}  ·  band: {band}");
        a.rds = rds;
        a.stereo = self.wfm && self.rds.stereo;
        a.rev += 1;
    }
}

/// Heuristic modulation guess from measurements.
fn classify(snr: f32, bw20: f64, cv: f32, dev: f32, kurt: f32, duty: f32, wfm: bool) -> (String, String) {
    if snr < 8.0 {
        return ("too weak to classify".into(), format!("SNR {snr:.0} dB — needs ≥8 dB"));
    }
    if wfm || bw20 > 120_000.0 {
        return ("FM broadcast (wideband FM)".into(), "~200 kHz wide, constant envelope — tune RADIO in WFM; RDS gives the station name".into());
    }
    if duty < 0.6 && cv > 0.6 {
        return ("pulsed / bursty (OOK, data bursts, radar-like)".into(), format!("signal is on {:.0}% of the time", duty * 100.0));
    }
    if bw20 < 2_500.0 && dev < 300.0 && cv < 0.25 {
        return ("unmodulated carrier (CW, beacon, pilot or receiver spur)".into(), "very narrow, steady amplitude and frequency".into());
    }
    if cv < 0.25 {
        if kurt < 1.35 && dev > 500.0 {
            return ("FSK digital data (2-level frequency shift)".into(), format!("constant envelope, two-valued frequency ±{:.1} kHz", dev / 1e3));
        }
        return ("FM / phase modulated (NFM voice or digital)".into(), format!("constant envelope, deviation ~{:.1} kHz rms", dev / 1e3));
    }
    if cv > 0.3 {
        return ("AM (amplitude modulation) — e.g. airband voice".into(), format!("amplitude varies {:.0}%", cv * 100.0));
    }
    ("mixed / digital (QAM, OFDM or noise-like)".into(), format!("envelope variation {:.0}%, freq spread {:.1} kHz", cv * 100.0, dev / 1e3))
}

pub fn run(ctx: Ctx, p: Params) -> Result<()> {
    let mut src = sdr::open(&ctx.cfg, p.center_hz as u32, p.rate)?;
    ctx.set_active(ModeKind::Spectrum, p.center_hz, p.rate as f64, src.describe(), format!("FFT {}", p.fft));
    crate::okay!("spectrum", "live spectrum {:.3} MHz span {:.2} MHz", p.center_hz / 1e6, p.rate as f64 / 1e6);
    let mut spec = Spectrum::new(p.fft);
    let chunk = ((p.rate as usize / 25) / p.fft).max(1) * p.fft;
    let mut buf = Vec::with_capacity(chunk);
    let mut center = p.center_hz;
    let mut manual = p.inspect;
    let mut auto_id = p.auto_id;
    let mut an: Option<Analyzer> = manual.map(|f| Analyzer::new(f, center, p.rate));
    let mut auto_list: Vec<f64> = vec![];
    let mut listen = p.listen;
    let mut volume = p.volume;
    let mut audio: Option<AudioOut> = None;
    {
        let mut s = ctx.shared.lock();
        s.analyzer = Default::default();
        s.analyzer.auto_id = auto_id;
    }
    while !ctx.stopped() {
        while let Ok(c) = ctx.rx.try_recv() {
            match c {
                Cmd::Tune(f) => {
                    src.set_center(f as u32)?;
                    center = f;
                    ctx.update_active(|a| a.center_hz = f);
                    if let Some(a) = an.as_mut() { a.retarget(center); }
                    crate::info!("spectrum", "retuned to {:.4} MHz", f / 1e6);
                }
                Cmd::Gain(g) => src.set_gain(g)?,
                Cmd::Inspect(f) => {
                    let fine = matches!((&an, f, manual), (Some(a), Some(nf), Some(_)) if (a.freq - nf).abs() < 30_000.0);
                    manual = f;
                    if fine {
                        // fine-tune: move the existing analyzer, keep its decoders and audio
                        let a = an.as_mut().unwrap();
                        a.freq = f.unwrap();
                        a.retarget(center);
                        a.hist.clear();
                        if let Some(d) = a.deep.as_mut() { d.probe.clear(); }
                    } else {
                        an = f.map(|f| Analyzer::new(f, center, p.rate));
                        let mut s = ctx.shared.lock();
                        let a = &mut s.analyzer;
                        a.decoded.clear();
                        a.decoder_hits.clear();
                        a.probe = None;
                        a.decoding = false;
                    }
                    if f.is_none() {
                        // closing the analyzer also silences it
                        audio = None;
                        ctx.shared.lock().analyzer = crate::state::AnalyzerState { auto_id, ..Default::default() };
                    }
                    if let Some(f) = f { crate::info!("analyzer", "inspecting {:.4} MHz", f / 1e6); }
                }
                Cmd::Listen(l) => {
                    listen = l;
                    if l == Listen::Off {
                        audio = None;
                        let mut s = ctx.shared.lock();
                        s.analyzer.listening = None;
                        s.analyzer.audio_level = 0.0;
                    }
                    if let Some(a) = an.as_mut() { a.listener = None; }
                }
                Cmd::Volume(v) => volume = v,
                Cmd::AutoId(on) => {
                    auto_id = on;
                    auto_list.clear();
                    ctx.shared.lock().analyzer.auto_id = on;
                    crate::info!("analyzer", "auto-identify {}", if on { "ON — cycling FM carriers for RDS names" } else { "off" });
                }
                _ => {}
            }
        }
        // auto-ID: give each unnamed broadcast-FM carrier ~6 s of RDS decoding
        if auto_id && manual.is_none() {
            let due = an.as_ref().map(|a| a.started.elapsed() > Duration::from_secs(6) || a.rds.info.ps.is_some()).unwrap_or(true);
            if due {
                if auto_list.is_empty() {
                    let s = ctx.shared.lock();
                    let half = p.rate as f64 * 0.45;
                    auto_list = s.carriers.iter()
                        .filter(|c| (c.freq - center).abs() < half && (87.5e6..108.0e6).contains(&c.freq) && c.last_seen_i.elapsed() < Duration::from_secs(5))
                        .filter(|c| c.label.as_deref().map(|l| l.starts_with('~')).unwrap_or(true))
                        .map(|c| (c.freq / 50e3).round() * 50e3)
                        .collect();
                    auto_list.dedup();
                }
                if let Some(f) = auto_list.pop() {
                    an = Some(Analyzer::new(f, center, p.rate));
                    ctx.shared.lock().analyzer.auto_target = Some(f);
                } else {
                    an = None;
                }
            }
        }
        if listen != Listen::Off && audio.is_none() {
            match AudioOut::new() {
                Ok(a) => audio = Some(a),
                Err(e) => {
                    crate::warn!("audio", "no audio output: {e}");
                    listen = Listen::Off;
                }
            }
        }
        src.read(&mut buf, chunk)?;
        spec.feed(&buf);
        if let Some(a) = an.as_mut() {
            if (a.freq - center).abs() < p.rate as f64 / 2.0 {
                // audio only for a signal the user picked, never for auto-ID targets
                let l = if manual.is_some() { listen } else { Listen::Off };
                a.feed(&buf, &ctx, l, volume, audio.as_ref(), manual.is_some());
            }
        }
        if let Some(row) = spec.take_db() {
            {
                let mut s = ctx.shared.lock();
                update_carriers(&mut s, &row, center, p.rate as f64);
            }
            ctx.publish_spectrum(row, center, p.rate as f64);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn tone_freq(a: &[f32], rate: f32) -> f32 {
        // count zero crossings
        let z = a.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        z as f32 * rate / a.len() as f32
    }

    #[test]
    fn listener_nfm_and_am_produce_tone() {
        let rate = 256_000.0f64;
        for demod in [Demod::Nfm, Demod::Am, Demod::Wfm] {
            let mut ph = 0f32;
            let x: Vec<Complex32> = (0..(rate as usize)).map(|i| {
                let m = (TAU * 1000.0 * i as f32 / rate as f32).sin();
                match demod {
                    Demod::Am => Complex32::new(0.5 * (1.0 + 0.6 * m), 0.0),
                    Demod::Nfm => { ph += TAU * 3000.0 * m / rate as f32; Complex32::from_polar(0.5, ph) }
                    Demod::Wfm => { ph += TAU * 50_000.0 * m / rate as f32; Complex32::from_polar(0.5, ph) }
                }
            }).collect();
            let mut l = Listener::new(demod, rate);
            let mut all = vec![];
            for c in x.chunks(12_800) {
                let mut o = vec![];
                l.process(c, 1.0, &mut o);
                all.extend(o);
            }
            assert!((all.len() as i64 - 48_000).abs() < 50, "{demod:?} len {}", all.len());
            let f = tone_freq(&all[4800..], 48_000.0);
            assert!((f - 1000.0).abs() < 30.0, "{demod:?} tone {f}");
            let rms = (all[4800..].iter().map(|v| v * v).sum::<f32>() / (all.len() - 4800) as f32).sqrt();
            assert!(rms > 0.05, "{demod:?} rms {rms}");
        }
    }
}
