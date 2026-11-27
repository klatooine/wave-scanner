//! ADS-B receiver worker (1090 MHz, 2 Msps) + aircraft tracker.
use super::adsb_codec::{self as codec, Msg};
use super::{Cmd, Ctx};
use crate::dsp::Spectrum;
use crate::sdr;
use crate::state::{AdsbState, Aircraft, ModeKind};
use anyhow::Result;
use std::time::{Duration, Instant};

pub const FREQ: f64 = 1_090_000_000.0;
pub const RATE: u32 = 2_000_000;
/// Aircraft are kept (greyed out) for 10 minutes after the last message.
pub const RETAIN_S: u64 = 600;

pub fn run(ctx: Ctx) -> Result<()> {
    let mut src = sdr::open(&ctx.cfg, FREQ as u32, RATE)?;
    ctx.set_active(ModeKind::Adsb, FREQ, RATE as f64, src.describe(), "Mode S / 1090ES".into());
    crate::okay!("adsb", "listening on 1090 MHz — station {:.4}, {:.4}", ctx.cfg.station_lat, ctx.cfg.station_lon);
    {
        let mut s = ctx.shared.lock();
        s.adsb = AdsbState::default();
    }
    let chunk = (RATE / 10) as usize;
    let mut iq = Vec::with_capacity(chunk);
    let mut mag: Vec<f32> = Vec::with_capacity(chunk + 512);
    let mut frames = Vec::new();
    let mut spec = Spectrum::new(1024);
    let mut last_rate = Instant::now();
    let mut decoded_since = 0u64;
    let (slat, slon) = (ctx.cfg.station_lat, ctx.cfg.station_lon);
    while !ctx.stopped() {
        while let Ok(c) = ctx.rx.try_recv() {
            if let Cmd::Gain(g) = c { src.set_gain(g)?; }
        }
        src.read(&mut iq, chunk)?;
        spec.feed(&iq[..8192]);
        if let Some(r) = spec.take_db() {
            ctx.publish_spectrum(r, FREQ, RATE as f64);
        }
        mag.extend(iq.iter().map(|c| c.norm()));
        frames.clear();
        let used = codec::demodulate(&mag, &mut frames);
        mag.drain(..used);
        let now = Instant::now();
        let mut s = ctx.shared.lock();
        let st = &mut s.adsb;
        for f in &frames {
            st.frames += 1;
            if let Some(m) = codec::decode(&f.bytes) {
                if apply(st, m, f.signal, now, slat, slon) {
                    st.decoded += 1;
                    decoded_since += 1;
                }
            }
        }
        if last_rate.elapsed() >= Duration::from_secs(1) {
            st.rate_msgs = decoded_since as f32 / last_rate.elapsed().as_secs_f32();
            decoded_since = 0;
            last_rate = Instant::now();
            let before = st.aircraft.len();
            st.aircraft.retain(|_, a| a.last_seen.map(|t| t.elapsed() < Duration::from_secs(RETAIN_S)).unwrap_or(false));
            let gone = before - st.aircraft.len();
            if gone > 0 {
                crate::debug!("adsb", "{gone} aircraft not heard for 10 min — removed");
            }
            let n = st.aircraft.len();
            drop(s);
            ctx.update_active(|a| a.detail = format!("{n} aircraft"));
        }
    }
    Ok(())
}

/// Apply a decoded message to the tracker. Returns false when the message was rejected.
pub fn apply(st: &mut AdsbState, m: Msg, signal: f32, now: Instant, slat: f64, slon: f64) -> bool {
    let icao = m.icao();
    // Address/parity frames (DF4/5/20/21) are only trusted for already-known aircraft.
    let needs_known = matches!(m, Msg::Altitude { .. } | Msg::Squawk { .. });
    if needs_known && !st.aircraft.contains_key(&icao) {
        return false;
    }
    let is_new = !st.aircraft.contains_key(&icao);
    let a = st.aircraft.entry(icao).or_insert_with(|| Aircraft { icao, ..Default::default() });
    if is_new {
        crate::data!("adsb", "new aircraft {:06X}", icao);
    }
    a.msgs += 1;
    a.signal = signal;
    a.last_seen = Some(now);
    a.last_seen_utc = Some(chrono::Utc::now());
    if a.first_seen_utc.is_none() { a.first_seen_utc = a.last_seen_utc; }
    match m {
        Msg::Ident { callsign, category, tc, .. } => {
            a.category = Some((tc, category));
            if a.callsign != callsign && !callsign.is_empty() {
                crate::data!("adsb", "{:06X} callsign {} — {}", icao, callsign, crate::modes::adsb_info::explain_callsign(&callsign));
                a.callsign = callsign;
            }
        }
        Msg::AirbornePos { alt_ft, odd, lat_cpr, lon_cpr, .. } => {
            if alt_ft.is_some() { a.alt_ft = alt_ft; }
            if odd { a.cpr_odd = Some((lat_cpr, lon_cpr, now)); } else { a.cpr_even = Some((lat_cpr, lon_cpr, now)); }
            let mut pos = None;
            if let (Some(e), Some(o)) = (a.cpr_even, a.cpr_odd) {
                let dt = if e.2 > o.2 { e.2 - o.2 } else { o.2 - e.2 };
                if dt < Duration::from_secs(10) {
                    pos = codec::cpr_global((e.0, e.1), (o.0, o.1), o.2 > e.2);
                }
            }
            if pos.is_none() {
                // local decode against last known position, or the station itself
                let (rl, ro) = match (a.lat, a.lon) { (Some(la), Some(lo)) => (la, lo), _ => (slat, slon) };
                if a.lat.is_some() || (a.cpr_even.is_some() ^ a.cpr_odd.is_some()) {
                    pos = Some(codec::cpr_local((lat_cpr, lon_cpr), odd, rl, ro));
                }
            }
            if let Some((lat, lon)) = pos {
                let (d, b) = dist_bearing(slat, slon, lat, lon);
                // sanity: reject wildly implausible jumps
                if d < 600.0 {
                    if a.lat.is_none() {
                        crate::data!("adsb", "{:06X} {} position {:.4},{:.4} {:.0} km", icao, a.callsign, lat, lon, d);
                    }
                    a.lat = Some(lat);
                    a.lon = Some(lon);
                    a.dist_km = Some(d);
                    a.bearing = Some(b);
                    if a.trail.back().map(|p| (p.0 - lat).abs() + (p.1 - lon).abs() > 0.002).unwrap_or(true) {
                        a.trail.push_back((lat, lon));
                        if a.trail.len() > 200 { a.trail.pop_front(); }
                    }
                    st.max_range_seen_km = st.max_range_seen_km.max(d);
                }
            }
        }
        Msg::Velocity { gs_kt, track_deg, vrate_fpm, .. } => {
            a.gs_kt = Some(gs_kt);
            a.track = Some(track_deg);
            a.vrate = Some(vrate_fpm);
        }
        Msg::Heading { heading_deg, vrate_fpm, .. } => {
            a.track = Some(heading_deg);
            a.vrate = Some(vrate_fpm);
        }
        Msg::Altitude { alt_ft, .. } => a.alt_ft = Some(alt_ft),
        Msg::Squawk { squawk, .. } => {
            if a.squawk != Some(squawk) && matches!(squawk, 7500 | 7600 | 7700) {
                crate::warn!("adsb", "{:06X} {} EMERGENCY SQUAWK {:04}", icao, a.callsign, squawk);
            }
            a.squawk = Some(squawk);
        }
        _ => {}
    }
    true
}

/// Great-circle distance (km) and initial bearing (deg).
pub fn dist_bearing(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> (f64, f64) {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    let d = 2.0 * 6371.0 * a.sqrt().asin();
    let y = dl.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
    (d, y.atan2(x).to_degrees().rem_euclid(360.0))
}
