//! DISCOVER: walk the whole tuning range of the dongle hop by hop, find every signal standing
//! out of the noise and store it in the persistent discoveries list. Loops until stopped.
use super::{Cmd, Ctx};
use crate::dsp::{self, Spectrum};
use crate::state::{DiscoverState, ModeKind};
use anyhow::Result;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Params {
    pub start_hz: f64,
    pub end_hz: f64,
    /// listening time per hop (after settling)
    pub dwell_ms: u64,
    /// minimum height over the noise floor to count as a finding
    pub threshold_db: f32,
}

/// presets: (name, start MHz, end MHz)
pub const RANGES: [(&str, f64, f64); 5] = [
    ("everything (24–1766 MHz)", 24.0, 1766.0),
    ("VHF + UHF (30–1000)", 30.0, 1000.0),
    ("VHF (30–300)", 30.0, 300.0),
    ("UHF (300–1000)", 300.0, 1000.0),
    ("L-band (1000–1766)", 1000.0, 1766.0),
];

const RATE: u32 = 2_400_000;
const FFT: usize = 2048; // 1.17 kHz bins
const USABLE: f64 = 0.80;

/// A signal region in one hop's spectrum.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub freq: f64,
    pub bw: f64,
    pub peak_db: f32,
    pub snr_db: f32,
}

/// Contiguous groups of bins above floor + 8 dB (gaps up to ~7 kHz bridged), whose peak is at least
/// `threshold` over the floor. One region = one signal, however many spectral peaks it has.
pub fn regions(row: &[f32], center: f64, span: f64, threshold: f32) -> Vec<Region> {
    let n = row.len();
    let bin = span / n as f64;
    let floor = dsp::noise_floor(row);
    let edge = ((1.0 - USABLE) / 2.0 * n as f64) as usize;
    let dc = n / 2;
    let on: Vec<bool> = (0..n).map(|i| i >= edge && i < n - edge && (i as i64 - dc as i64).abs() > 2 && row[i] > floor + 8.0).collect();
    let mut out = vec![];
    let mut i = 0;
    while i < n {
        if !on[i] { i += 1; continue; }
        let a = i;
        let mut b = i;
        let mut gap = 0;
        let mut j = i + 1;
        while j < n {
            if on[j] { b = j; gap = 0; } else { gap += 1; if gap > 6 { break; } }
            j += 1;
        }
        let peak = row[a..=b].iter().cloned().fold(f32::MIN, f32::max);
        if peak - floor >= threshold && b - a + 1 >= 2 {
            // power-weighted centre
            let (mut wsum, mut fsum) = (0f64, 0f64);
            for k in a..=b {
                let w = 10f64.powf(((row[k] - floor) / 10.0) as f64);
                wsum += w;
                fsum += w * k as f64;
            }
            let k = fsum / wsum.max(1e-12);
            out.push(Region { freq: center - span / 2.0 + (k + 0.5) * bin, bw: (b - a + 1) as f64 * bin, peak_db: peak, snr_db: peak - floor });
        }
        i = b + 1;
    }
    out
}

/// A coarse description from width and band.
pub fn guess_kind(freq: f64, bw: f64) -> String {
    let mhz = freq / 1e6;
    // R820T/R828D spurs sit on multiples of the 28.8 MHz crystal
    let xtal = 28.8e6;
    if (freq - (freq / xtal).round() * xtal).abs() < 3e3 && bw < 5e3 { return "possible receiver spur (28.8 MHz harmonic)".into(); }
    let w = if bw > 1.5e6 { "very wide (TV / data)" } else if bw > 120e3 { "wide (broadcast FM / data)" } else if bw > 20e3 { "medium (data / wide FM)" } else if bw > 3e3 { "narrow (voice / data)" } else { "very narrow (carrier / CW / beacon)" };
    let band = match mhz {
        m if (87.5..108.0).contains(&m) => "FM broadcast",
        m if (108.0..118.0).contains(&m) => "aviation navigation",
        m if (118.0..137.0).contains(&m) => "airband",
        m if (137.0..138.0).contains(&m) => "weather satellites",
        m if (144.0..146.0).contains(&m) => "2 m ham",
        m if (156.0..163.0).contains(&m) => "marine VHF",
        m if (174.0..240.0).contains(&m) => "DAB digital radio",
        m if (380.0..400.0).contains(&m) => "TETRA (emergency services)",
        m if (430.0..440.0).contains(&m) => "70 cm ham",
        m if (433.05..434.79).contains(&m) => "ISM 433",
        m if (446.0..446.2).contains(&m) => "PMR446",
        m if (470.0..694.0).contains(&m) => "DVB-T TV",
        m if (791.0..821.0).contains(&m) => "4G downlink (800)",
        m if (863.0..870.0).contains(&m) => "ISM 868",
        m if (925.0..960.0).contains(&m) => "GSM/4G downlink (900)",
        m if (1089.0..1091.0).contains(&m) => "ADS-B",
        m if (1164.0..1300.0).contains(&m) => "GNSS (GPS/Galileo)",
        m if (1525.0..1660.0).contains(&m) => "Inmarsat / L-band sat",
        _ => "",
    };
    if band.is_empty() { w.to_string() } else { format!("{band} · {w}") }
}

pub fn run(ctx: Ctx, p: Params) -> Result<()> {
    let (start, end) = (p.start_hz.min(p.end_hz).max(24e6), p.end_hz.max(p.start_hz).min(1766e6));
    let step = RATE as f64 * USABLE;
    let hops: Vec<f64> = {
        let mut v = vec![];
        let mut c = start + step / 2.0;
        loop { v.push(c); if c + step / 2.0 >= end { break; } c += step; }
        v
    };
    let mut src = crate::sdr::open(&ctx.cfg, hops[0] as u32, RATE)?;
    let est = hops.len() as f64 * (0.15 + p.dwell_ms as f64 / 1e3);
    ctx.set_active(ModeKind::Spectrum, hops[0], RATE as f64, src.describe(), format!("DISCOVER {:.0}–{:.0} MHz", start / 1e6, end / 1e6));
    crate::okay!("discover", "discovering {:.0}–{:.0} MHz: {} hops, ~{:.0} min per pass", start / 1e6, end / 1e6, hops.len(), est / 60.0);
    ctx.shared.lock().discover = Some(DiscoverState { start, end, step, pos: hops[0], pass: 1, new_this_pass: 0, hop_snr: vec![f32::NAN; hops.len()] });
    let chunk = (RATE / 20) as usize;
    let mut iq = Vec::with_capacity(chunk);
    let mut spec = Spectrum::new(FFT);
    let mut pass = 1u32;
    'outer: loop {
        let mut new_count = 0u32;
        for (hi, &c) in hops.iter().enumerate() {
            if ctx.stopped() { break 'outer; }
            while let Ok(cmd) = ctx.rx.try_recv() { if let Cmd::Gain(g) = cmd { src.set_gain(g)?; } }
            src.set_center(c as u32)?;
            ctx.update_active(|a| { a.center_hz = c; a.detail = format!("DISCOVER {:.1} MHz · pass {pass} · hop {}/{} · {new_count} new", c / 1e6, hi + 1, hops.len()); });
            // drop ~150 ms still in flight from the previous frequency
            for _ in 0..3 { src.read(&mut iq, chunk)?; }
            // average for the dwell time, keep max-hold too (to catch short bursts)
            let t0 = Instant::now();
            let mut avg: Vec<f32> = vec![];
            let mut hold: Vec<f32> = vec![];
            let mut n = 0f32;
            while t0.elapsed() < Duration::from_millis(p.dwell_ms) {
                src.read(&mut iq, chunk)?;
                spec.feed(&iq);
                if let Some(r) = spec.take_db() {
                    if avg.is_empty() { avg = r.clone(); hold = r.clone(); } else {
                        for ((a, h), v) in avg.iter_mut().zip(hold.iter_mut()).zip(&r) { *a += v; *h = h.max(*v); }
                    }
                    n += 1.0;
                }
            }
            if avg.is_empty() { continue; }
            avg.iter_mut().for_each(|v| *v /= n);
            // steady signals from the average, bursts from max-hold (stricter, they're noisier)
            let mut found = regions(&avg, c, RATE as f64, p.threshold_db);
            for r in regions(&hold, c, RATE as f64, p.threshold_db + 6.0) {
                if !found.iter().any(|f| (f.freq - r.freq).abs() < (f.bw.max(r.bw) / 2.0).max(5e3)) { found.push(r); }
            }
            ctx.publish_spectrum(avg.clone(), c, RATE as f64);
            let mut s = ctx.shared.lock();
            let best = found.iter().map(|r| r.snr_db).fold(0.0f32, f32::max);
            if let Some(d) = s.discover.as_mut() {
                d.pos = c;
                d.pass = pass;
                if let Some(v) = d.hop_snr.get_mut(hi) { *v = best; }
            }
            for r in &found {
                if s.discoveries.record(r.freq, r.bw, r.peak_db, r.snr_db, "discover", &guess_kind(r.freq, r.bw)) {
                    new_count += 1;
                    crate::data!("discover", "new: {:.4} MHz +{:.0} dB, {:.1} kHz wide — {}", r.freq / 1e6, r.snr_db, r.bw / 1e3, guess_kind(r.freq, r.bw));
                }
            }
            if let Some(d) = s.discover.as_mut() { d.new_this_pass = new_count; }
        }
        crate::okay!("discover", "pass {pass} done: {new_count} new findings");
        pass += 1;
    }
    let mut s = ctx.shared.lock();
    s.discover = None;
    s.discoveries.save(&ctx.cfg.store_dir());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regions_merge_wide_and_find_narrow() {
        let n = 2048;
        let mut row = vec![-80.0f32; n];
        // a 200 kHz wide FM-like blob with a dip in the middle at bins 400..570
        for i in 400..570 { row[i] = if (480..486).contains(&i) { -74.0 } else { -50.0 }; }
        // a narrow 10 kHz signal at bin 1500
        for i in 1496..1505 { row[i] = -60.0; }
        let r = regions(&row, 100e6, 2.4e6, 12.0);
        assert_eq!(r.len(), 2, "{r:?}");
        assert!((r[0].bw - 170.0 * 2.4e6 / 2048.0).abs() < 5e3);
        assert!(r[1].bw < 15e3);
        assert!(guess_kind(99.0e6, 200e3).starts_with("FM broadcast"));
    }
}

#[cfg(test)]
mod run_tests {
    use super::*;
    use crate::modes::testutil::Harness;
    use crate::state::Finding;

    /// A DISCOVER pass finds the simulated FM station, classifies it, and the list on disk
    /// keeps an existing favourite.
    #[test]
    fn pass_records_findings_and_saves_them() {
        let fav = Finding { freq: 300e6, favourite: true, note: "keep me".into(), hits: 1, ..Default::default() };
        let mut h = Harness::start("discover", move |s| s.discoveries.items.push(fav), |ctx| {
            run(ctx, Params { start_hz: 97.0e6, end_hz: 100.0e6, dwell_ms: 250, threshold_db: 12.0 })
        });
        assert!(h.wait_for(60, |s| s.discover.as_ref().is_some_and(|d| d.pass >= 2)), "first pass never finished");
        h.finish().unwrap();
        assert!(h.shared.lock().discover.is_none(), "progress not cleared on stop");
        let saved: Vec<Finding> = serde_json::from_str(&std::fs::read_to_string(h.dir.join("simulator").join("discoveries.json")).expect("not saved on stop (simulator runs save under simulator/)")).unwrap();
        let fm = saved.iter().find(|f| (f.freq - 98.0e6).abs() < 80e3).expect("98.0 MHz not found");
        assert!(fm.sources.iter().any(|s| s == "discover"));
        assert!(fm.kind.starts_with("FM broadcast"), "{}", fm.kind);
        assert!(saved.iter().any(|f| f.favourite && f.note == "keep me"), "favourite lost");
    }

    #[test]
    fn regions_ignore_dc_spike_edges_and_weak_bumps() {
        let n = 2048;
        let mut row = vec![-80.0f32; n];
        for i in n / 2 - 1..=n / 2 + 1 { row[i] = -30.0; } // DC spike
        for i in 5..15 { row[i] = -30.0; } // filter roll-off edge
        for i in 1000..1010 { row[i] = -70.0; } // +10 dB, under a 12 dB threshold
        assert!(regions(&row, 100e6, 2.4e6, 12.0).is_empty());
    }

    #[test]
    fn spur_and_band_guesses() {
        assert!(guess_kind(28.8e6 * 5.0, 1e3).contains("spur"));
        assert!(guess_kind(446.05e6, 10e3).starts_with("PMR446"));
        assert!(guess_kind(55e6, 10e3).starts_with("narrow"));
    }
}
