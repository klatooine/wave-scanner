//! Meteor-M LRPT receiver: offset-tuned capture with live Doppler correction, QPSK
//! constellation/lock display, baseband recording (cs16) and SatDump hand-off for imagery.
use super::{Cmd, Ctx};
use crate::dsp::{psk::PskRx, Decim, Nco, Spectrum};
use crate::orbit::Observer;
use crate::sdr;
use crate::state::ModeKind;
use anyhow::Result;
use chrono::Utc;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const RATE: u32 = 1_024_000;
pub const DECIM: usize = 4;
pub const BB_RATE: u32 = RATE / DECIM as u32; // 256 ksps baseband
const OFFSET: f64 = 200_000.0;

#[derive(Clone, Debug)]
pub struct Params {
    pub sat_index: usize,
    pub freq_hz: f64,
    pub baud: u32,
    pub oqpsk: bool,
    pub record: bool,
    pub auto_decode: bool,
    /// Stop automatically at this time (end of pass).
    pub until: Option<chrono::DateTime<Utc>>,
}

pub fn run(ctx: Ctx, p: Params) -> Result<()> {
    // ISS, amateur and beacon satellites: Doppler-corrected 48 kHz recording instead of LRPT
    if crate::orbit::SATS.get(p.sat_index).is_some_and(|s| s.kind != crate::orbit::SatKind::Lrpt) {
        return super::satrec::run(ctx, p);
    }
    let center = p.freq_hz - OFFSET;
    let mut src = sdr::open(&ctx.cfg, center as u32, RATE)?;
    let sat_name = crate::orbit::SATS.get(p.sat_index).map(|s| s.name).unwrap_or("?").to_string();
    ctx.set_active(ModeKind::Weather, p.freq_hz, BB_RATE as f64, src.describe(), format!("{sat_name} {}k", p.baud / 1000));
    crate::okay!("meteor", "receiving {} on {:.3} MHz ({} baud {})", sat_name, p.freq_hz / 1e6, p.baud, if p.oqpsk { "OQPSK" } else { "QPSK" });
    let obs = Observer { lat: ctx.cfg.station_lat, lon: ctx.cfg.station_lon, alt_m: ctx.cfg.station_alt_m };
    let mut sat = ctx.orbit.lock().sats.get(p.sat_index).cloned();
    if sat.is_none() {
        crate::warn!("meteor", "orbit data not loaded yet — Doppler correction starts once it is (the PLL tracks ±5 kHz meanwhile)");
    }

    let mut writer = None;
    let mut path = None;
    if p.record {
        let dir = ctx.cfg.subdir("meteor");
        let fname = format!(
            "{}_{}_{:.3}MHz_{}sps.cs16",
            Utc::now().format("%Y%m%d_%H%M%S"),
            sat_name.replace(' ', "-"),
            p.freq_hz / 1e6,
            BB_RATE
        );
        let fp = dir.join(fname);
        writer = Some(BufWriter::with_capacity(1 << 20, std::fs::File::create(&fp)?));
        crate::info!("meteor", "recording baseband → {}", fp.display());
        path = Some(fp);
    }
    {
        let mut s = ctx.shared.lock();
        s.weather.recording = path.clone();
        s.weather.recorded_bytes = 0;
        s.weather.constellation.clear();
        s.weather.lock = 0.0;
    }

    let mut nco = Nco::new(-OFFSET, RATE as f64);
    let mut dec = Decim::new(DECIM, 0.1, 63);
    let mut rx = PskRx::new(BB_RATE as f32, p.baud as f32, p.oqpsk);
    let mut spec = Spectrum::new(1024);
    let chunk = (RATE / 20) as usize;
    let mut iq = Vec::with_capacity(chunk);
    let mut bb = Vec::new();
    let mut syms = Vec::new();
    let mut bytes = 0u64;
    let mut last_dop = Instant::now() - Duration::from_secs(5);
    let mut ibuf: Vec<u8> = Vec::new();
    while !ctx.stopped() {
        if let Some(u) = p.until {
            if Utc::now() > u {
                crate::okay!("meteor", "pass ended (LOS) — stopping capture");
                break;
            }
        }
        while let Ok(c) = ctx.rx.try_recv() {
            if let Cmd::Gain(g) = c { src.set_gain(g)?; }
        }
        if last_dop.elapsed() > Duration::from_secs(1) {
            last_dop = Instant::now();
            if sat.is_none() {
                sat = ctx.orbit.lock().sats.get(p.sat_index).cloned();
            }
            if let Some(sat) = &sat {
                let now = Utc::now();
                let dop = sat.doppler(&obs, &now, p.freq_hz).unwrap_or(0.0);
                let look = sat.look(&obs, &now);
                nco.freq_hz = -(OFFSET + dop);
                let mut s = ctx.shared.lock();
                s.weather.doppler_hz = dop;
                s.weather.az = look.map(|l| l.az);
                s.weather.el = look.map(|l| l.el);
            }
        }
        src.read(&mut iq, chunk)?;
        nco.mix(&mut iq);
        dec.process(&iq, &mut bb);
        spec.feed(&bb);
        syms.clear();
        rx.process(&bb, &mut syms);
        if let Some(w) = writer.as_mut() {
            ibuf.clear();
            for s in &bb {
                let i = (s.re * 24_000.0).clamp(-32767.0, 32767.0) as i16;
                let q = (s.im * 24_000.0).clamp(-32767.0, 32767.0) as i16;
                ibuf.extend_from_slice(&i.to_le_bytes());
                ibuf.extend_from_slice(&q.to_le_bytes());
            }
            w.write_all(&ibuf)?;
            bytes += ibuf.len() as u64;
        }
        let sig = crate::dsp::power_db(&bb);
        {
            let mut s = ctx.shared.lock();
            let w = &mut s.weather;
            w.constellation.extend(syms.iter().rev().take(400).cloned());
            let n = w.constellation.len();
            if n > 1500 { w.constellation.drain(..n - 1500); }
            w.lock = rx.lock;
            w.carrier_hz = rx.carrier_hz;
            w.signal_db = sig;
            w.recorded_bytes = bytes;
        }
        if let Some(r) = spec.take_db() {
            ctx.publish_spectrum(r, p.freq_hz, BB_RATE as f64);
        }
    }
    if let Some(mut w) = writer {
        w.flush()?;
    }
    drop(src); // release the dongle before decoding
    if let Some(fp) = path {
        crate::okay!("meteor", "recording closed: {} ({:.1} MB)", fp.display(), bytes as f64 / 1e6);
        if p.auto_decode {
            if bytes < 5_000_000 {
                crate::warn!("meteor", "recording too short for a useful decode — skipped SatDump");
            } else {
                spawn_satdump(&ctx.cfg, &ctx.shared, &fp, p.baud);
            }
        }
    }
    Ok(())
}

/// Run SatDump on a recorded baseband in the background and collect the PNGs.
pub fn spawn_satdump(cfg: &crate::config::Config, shared: &std::sync::Arc<parking_lot::Mutex<crate::state::Shared>>, file: &Path, baud: u32) {
    let Some(bin) = sdr::which(&cfg.satdump_bin) else {
        crate::warn!("satdump", "SatDump not found — install it from the AUR (git clone https://aur.archlinux.org/satdump.git && cd satdump && makepkg -si) to turn recordings into images. Recording kept at {}", file.display());
        return;
    };
    let out = file.with_extension("");
    let out = PathBuf::from(format!("{}_decoded", out.display()));
    let _ = std::fs::create_dir_all(&out);
    let pipeline = if baud >= 80_000 { "meteor_m2-x_lrpt_80k" } else { "meteor_m2-x_lrpt" };
    let file = file.to_path_buf();
    let shared = shared.clone();
    shared.lock().weather.decoding = true;
    crate::info!("satdump", "decoding with pipeline {pipeline} → {}", out.display());
    std::thread::spawn(move || {
        use std::io::BufRead;
        let res = std::process::Command::new(bin)
            .arg(pipeline).arg("baseband").arg(&file).arg(&out)
            .arg("--samplerate").arg(BB_RATE.to_string())
            .arg("--baseband_format").arg("cs16")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn();
        // SatDump logs to stderr; keep everything in <output>/satdump.log and surface problems
        // (it exits 0 even when the pipeline fails, so the exit code alone means nothing)
        let log_path = out.join("satdump.log");
        let errors = std::sync::Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
        // best "Peak SNR" SatDump's demodulator reported; ~0 dB means the recording holds only noise
        let peak_snr = std::sync::Arc::new(parking_lot::Mutex::new(None::<f32>));
        match res {
            Ok(mut ch) => {
                let log = std::sync::Arc::new(parking_lot::Mutex::new(std::fs::File::create(&log_path).ok()));
                let mut readers = vec![];
                for stream in [ch.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), ch.stderr.take().map(|e| Box::new(e) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
                    let (log, errors, peak_snr) = (log.clone(), errors.clone(), peak_snr.clone());
                    readers.push(std::thread::spawn(move || {
                        for l in std::io::BufReader::new(stream).lines().map_while(Result::ok) {
                            let l = strip_ansi(&l);
                            let t = l.trim();
                            if t.is_empty() { continue; }
                            if let Some(f) = log.lock().as_mut() { let _ = std::io::Write::write_all(f, format!("{t}\n").as_bytes()); }
                            let low = t.to_lowercase();
                            if let Some(v) = parse_peak_snr(t) {
                                let mut p = peak_snr.lock();
                                if p.map_or(true, |o| v > o) { *p = Some(v); }
                            }
                            // SatDump refreshes TLEs from the internet first; failing that is harmless
                            // and must not be reported as the reason a decode failed
                            if low.contains("tle") {
                                crate::debug!("satdump", "{t}");
                            } else if low.contains("(e)") || low.contains("(c)") || low.contains("error") || low.contains("critical") || low.contains("does not exist") || low.contains("could not") {
                                crate::warn!("satdump", "{t}");
                                errors.lock().push(t.to_string());
                            } else if low.contains("progress") && !low.contains("100") {
                                continue;
                            } else {
                                crate::debug!("satdump", "{t}");
                            }
                        }
                    }));
                }
                for r in readers { let _ = r.join(); }
                match ch.wait() {
                    Ok(s) if s.success() => crate::okay!("satdump", "SatDump finished (full output: {})", log_path.display()),
                    Ok(s) => crate::error!("satdump", "SatDump exited with {s} — see {}", log_path.display()),
                    Err(e) => crate::error!("satdump", "{e}"),
                }
            }
            Err(e) => crate::error!("satdump", "failed to start: {e}"),
        }
        let imgs = find_pngs(&out);
        if imgs.is_empty() {
            let snr = *peak_snr.lock();
            let why = match (errors.lock().last().cloned(), snr) {
                (Some(e), _) => e,
                (None, Some(v)) if v < 3.0 => format!("no Meteor signal in the recording (SatDump's peak SNR was {v:.1} dB; a decodable pass shows 5 dB or more). The software side is fine: check the antenna (outdoors, clear sky view), the cable, and use a fixed gain around 35-40 dB"),
                (None, Some(v)) => format!("SatDump saw a signal (peak SNR {v:.1} dB) but could not lock onto frames. The signal was probably too weak or interrupted; a higher pass or a better antenna position should help"),
                (None, None) => "no error reported. Usually no signal was found in the recording (pass too low, antenna indoors, or wrong frequency)".into(),
            };
            crate::warn!("satdump", "no images from {}: {why}", file.file_name().unwrap_or_default().to_string_lossy());
        } else {
            crate::okay!("satdump", "{} image(s) produced", imgs.len());
        }
        let mut s = shared.lock();
        s.weather.decoding = false;
        for i in imgs {
            if !s.weather.images.contains(&i) { s.weather.images.push(i); }
        }
        s.weather.images_rev += 1;
    });
}

/// "(I) Progress 55.5%, SNR : 1.2dB, Peak SNR: 3.4dB" → 3.4
fn parse_peak_snr(line: &str) -> Option<f32> {
    let rest = &line[line.find("Peak SNR")? + "Peak SNR".len()..];
    let num: String = rest.trim_start_matches([':', ' ']).chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    num.parse().ok().filter(|v: &f32| v.is_finite())
}

#[cfg(test)]
mod tests {
    #[test]
    fn peak_snr() {
        assert_eq!(super::parse_peak_snr("[22:35:40 - 25/11/2026] (I) Progress 55.500000%, SNR : 0.000000dB, Peak SNR: 7.250000dB"), Some(7.25));
        assert_eq!(super::parse_peak_snr("(I) Progress -nan%, Viterbi : NOSYNC BER : 0.408936, Deframer : NOSYNC"), None);
    }
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut esc = false;
    for c in s.chars() {
        if esc { if c.is_ascii_alphabetic() { esc = false; } continue; }
        if c == '\u{1b}' { esc = true; continue; }
        out.push(c);
    }
    out
}

pub fn find_pngs(dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() { stack.push(p); }
                else if p.extension().map(|x| x.eq_ignore_ascii_case("png")).unwrap_or(false) { v.push(p); }
            }
        }
    }
    v.sort();
    v
}
