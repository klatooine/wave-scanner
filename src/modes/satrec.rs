//! Recording any non-LRPT satellite (ISS, amateur FM repeaters, telemetry beacons): offset-tuned
//! capture with live Doppler correction from the orbit, down to a 48 kHz channel, saved as
//! - `<sat>_<freq>_iq48k.wav`: stereo 16-bit I/Q, for SatDump, the FUNcube dashboard, GNU Radio…
//! - `<sat>_<freq>.wav` (FM satellites): the demodulated audio, for listening, SSTV or APRS decoders.
//! Files go to `<data dir>/satellites/`. Started by the Satellites page or by an armed pass.
use super::weather::Params;
use super::{Cmd, Ctx};
use crate::dsp::{Decim, FmDemod, Nco, Spectrum};
use crate::orbit::{Observer, SatKind};
use crate::sdr;
use crate::state::ModeKind;
use anyhow::Result;
use chrono::Utc;
use std::time::{Duration, Instant};

const RATE: u32 = 960_000;
const OFFSET: f64 = 200_000.0;
const D1: usize = 4; // → 240 kHz
const D2: usize = 5; // → 48 kHz
const CH_RATE: f64 = (RATE as usize / D1 / D2) as f64;

pub fn run(ctx: Ctx, p: Params) -> Result<()> {
    let info = crate::orbit::SATS.get(p.sat_index).cloned().ok_or_else(|| anyhow::anyhow!("unknown satellite #{}", p.sat_index))?;
    let center = p.freq_hz - OFFSET;
    let mut src = sdr::open(&ctx.cfg, center as u32, RATE)?;
    ctx.set_active(ModeKind::Weather, p.freq_hz, CH_RATE, src.describe(), format!("{} {} {:.3} MHz", info.name, info.kind.name(), p.freq_hz / 1e6));
    crate::okay!("sat", "receiving {} on {:.3} MHz ({})", info.name, p.freq_hz / 1e6, info.kind.name());
    let obs = Observer { lat: ctx.cfg.station_lat, lon: ctx.cfg.station_lon, alt_m: ctx.cfg.station_alt_m };
    let mut sat = ctx.orbit.lock().sats.iter().find(|s| s.info.norad == info.norad).cloned();
    if sat.is_none() {
        crate::warn!("sat", "orbit of {} not loaded — recording without Doppler correction (±10 kHz drift on 70 cm)", info.name);
    }
    let fm = info.kind == SatKind::Fm;
    let (mut iqw, mut afw, mut path) = (None, None, None);
    if p.record {
        let dir = ctx.cfg.subdir("satellites");
        let base = format!("{}_{}_{:.3}MHz", Utc::now().format("%Y%m%d_%H%M%S"), info.name.replace(' ', "-"), p.freq_hz / 1e6);
        let spec = |ch| hound::WavSpec { channels: ch, sample_rate: CH_RATE as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let ip = dir.join(format!("{base}_iq48k.wav"));
        iqw = Some(hound::WavWriter::create(&ip, spec(2))?);
        if fm {
            let ap = dir.join(format!("{base}.wav"));
            afw = Some(hound::WavWriter::create(&ap, spec(1))?);
            path = Some(ap);
        } else {
            path = Some(ip.clone());
        }
        crate::info!("sat", "recording → {}", ip.display());
    }
    {
        let mut s = ctx.shared.lock();
        s.weather.recording = path.clone();
        s.weather.recorded_bytes = 0;
        s.weather.constellation.clear();
        s.weather.lock = 0.0;
    }
    let mut nco = Nco::new(-OFFSET, RATE as f64);
    let mut d1 = Decim::new(D1, 60_000.0 / RATE as f32, 63);
    // ±10 kHz: FM voice plus what is left of the Doppler
    let mut d2 = Decim::new(D2, 10_000.0 / (RATE as f32 / D1 as f32), 63);
    let mut demod = FmDemod::new(5_000.0, CH_RATE as f32);
    let mut spec = Spectrum::new(1024);
    let chunk = (RATE / 20) as usize;
    let (mut iq, mut a, mut ch, mut af) = (vec![], vec![], vec![], vec![]);
    let mut bytes = 0u64;
    let mut last_dop = Instant::now() - Duration::from_secs(5);
    while !ctx.stopped() {
        if p.until.is_some_and(|u| Utc::now() > u) {
            crate::okay!("sat", "{} pass ended (LOS) — stopping", info.name);
            break;
        }
        while let Ok(c) = ctx.rx.try_recv() {
            if let Cmd::Gain(g) = c { src.set_gain(g)?; }
        }
        if last_dop.elapsed() > Duration::from_secs(1) {
            last_dop = Instant::now();
            if sat.is_none() { sat = ctx.orbit.lock().sats.iter().find(|s| s.info.norad == info.norad).cloned(); }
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
        d1.process(&iq, &mut a);
        d2.process(&a, &mut ch);
        spec.feed(&ch);
        if let Some(w) = iqw.as_mut() {
            for c in &ch {
                w.write_sample((c.re * 16384.0).clamp(-32767.0, 32767.0) as i16)?;
                w.write_sample((c.im * 16384.0).clamp(-32767.0, 32767.0) as i16)?;
            }
            bytes += ch.len() as u64 * 4;
        }
        if fm {
            demod.process(&ch, &mut af);
            if let Some(w) = afw.as_mut() {
                for v in &af { w.write_sample((v.clamp(-1.0, 1.0) * 30000.0) as i16)?; }
                bytes += af.len() as u64 * 2;
            }
        }
        {
            let mut s = ctx.shared.lock();
            s.weather.signal_db = crate::dsp::power_db(&ch);
            s.weather.recorded_bytes = bytes;
        }
        if let Some(r) = spec.take_db() {
            ctx.publish_spectrum(r, p.freq_hz, CH_RATE);
        }
    }
    if let Some(w) = iqw { w.finalize()?; }
    if let Some(w) = afw { w.finalize()?; }
    if let Some(pth) = &path { crate::okay!("sat", "saved {} ({:.1} MB)", pth.display(), bytes as f64 / 1e6); }
    ctx.shared.lock().weather.recording = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::testutil::Harness;

    /// Recording an FM satellite writes both WAVs (with no orbit loaded: no Doppler, still records).
    #[test]
    fn fm_satellite_records_audio_and_iq() {
        let iss = crate::orbit::SATS.iter().position(|s| s.name == "ISS").unwrap();
        let p = Params { sat_index: iss, freq_hz: 145.8e6, baud: 0, oqpsk: false, record: true, auto_decode: false, until: None };
        let mut h = Harness::start("satrec", |_| {}, move |ctx| run(ctx, p));
        assert!(h.wait_for(30, |s| s.weather.recorded_bytes > 200_000), "nothing recorded");
        h.finish().unwrap();
        let dir = h.dir.join("satellites");
        let files: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(files.iter().any(|f| f.ends_with("ISS_145.800MHz_iq48k.wav")), "{files:?}");
        assert!(files.iter().any(|f| f.ends_with("ISS_145.800MHz.wav")), "{files:?}");
        let r = hound::WavReader::open(dir.join(files.iter().find(|f| f.ends_with("_iq48k.wav")).unwrap())).unwrap();
        assert_eq!(r.spec().channels, 2);
        assert_eq!(r.spec().sample_rate, 48_000);
        assert!(r.len() > 48_000, "{}", r.len());
    }
}
