//! DIGITAL DATA mode: channelizes one or more frequencies from a single capture and runs the
//! native decoders (ACARS, AIS, APRS, POCSAG, DMR) on each.
use super::{Cmd, Ctx};
use crate::decoders::{acars::AcarsDecoder, ais::AisDecoder, aprs::AprsDecoder, dmr::DmrDecoder, pocsag::PocsagDecoder, Decoded};
use crate::dsp::{self, Decim, Nco, Spectrum};
use crate::sdr;
use crate::state::{DataEntity, DataMsg, ModeKind};
use anyhow::Result;
use num_complex::Complex32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proto {
    Acars,
    Ais,
    Aprs,
    Pocsag,
    Dmr,
    /// sweep a band, find active narrowband channels and try DMR + POCSAG on each
    Hunt,
}

impl Proto {
    pub const ALL: [Proto; 6] = [Proto::Acars, Proto::Ais, Proto::Aprs, Proto::Pocsag, Proto::Dmr, Proto::Hunt];
    pub fn name(self) -> &'static str {
        match self { Proto::Acars => "ACARS", Proto::Ais => "AIS", Proto::Aprs => "APRS", Proto::Pocsag => "POCSAG", Proto::Dmr => "DMR", Proto::Hunt => "HUNT" }
    }
    pub fn what(self) -> &'static str {
        match self {
            Proto::Acars => "airliner ↔ airline text messages: positions, weather, crew & ops messages",
            Proto::Ais => "ship transponders: name, position, speed, destination",
            Proto::Aprs => "ham-radio packet: positions, weather stations, messages",
            Proto::Pocsag => "pagers: hospitals, fire brigades, industry",
            Proto::Dmr => "digital two-way radio: radio IDs, talkgroups, colour code (voice is encrypted-ish AMBE+2 → not decodable)",
            Proto::Hunt => "sweeps a band 1 MHz at a time, finds active narrow channels and tries the DMR and POCSAG decoders on each",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Proto::Acars => "very active around Madrid-Barajas — a good first test",
            Proto::Ais => "only near coasts / large waterways — expect little in Madrid",
            Proto::Aprs => "a few active digipeaters/iGates around Madrid",
            Proto::Pocsag => "no fixed frequency: find regular short bursts with BAND SWEEP / SPECTRUM (often 146–174 or 440–470 MHz) and enter it",
            Proto::Dmr => "find a DMR signal with SPECTRUM (ham repeaters 438–439.5 MHz, business 400–470 MHz) and enter its frequency",
            Proto::Hunt => "pick a band below; ~3 s per MHz. Found channels and what was decoded on them are listed on the right",
        }
    }
    /// Default channels (frequency, label); POCSAG/DMR use the user's frequency.
    pub fn channels(self, custom: f64) -> Vec<(f64, String)> {
        match self {
            Proto::Acars => crate::decoders::acars::CHANNELS.iter().map(|(f, l)| (*f, l.to_string())).collect(),
            Proto::Ais => crate::decoders::ais::CHANNELS.iter().map(|(f, l)| (*f, l.to_string())).collect(),
            Proto::Aprs => crate::decoders::aprs::CHANNELS.iter().map(|(f, l)| (*f, l.to_string())).collect(),
            Proto::Pocsag => vec![(custom, format!("POCSAG {:.4}", custom / 1e6))],
            Proto::Dmr => vec![(custom, format!("DMR {:.4}", custom / 1e6))],
            Proto::Hunt => vec![],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Params {
    pub proto: Proto,
    pub custom_hz: f64,
    /// HUNT band (start, end) in Hz
    pub band: (f64, f64),
}

/// HUNT presets: (name, start MHz, end MHz)
pub const HUNT_BANDS: [(&str, f64, f64); 5] = [
    ("70 cm ham (DMR repeaters)", 430.0, 440.0),
    ("PMR446 / dPMR446 / DMR446", 445.9, 446.3),
    ("UHF business / security", 440.0, 470.0),
    ("VHF business / pagers", 146.0, 174.0),
    ("2 m ham", 144.0, 146.0),
];

enum Dec {
    Acars(AcarsDecoder),
    Ais(AisDecoder),
    Aprs(AprsDecoder),
    Pocsag(PocsagDecoder),
    Dmr(DmrDecoder),
}

impl Dec {
    fn process(&mut self, x: &[Complex32], out: &mut Vec<Decoded>) {
        match self {
            Dec::Acars(d) => d.process(x, out),
            Dec::Ais(d) => d.process(x, out),
            Dec::Aprs(d) => d.process(x, out),
            Dec::Pocsag(d) => d.process(x, out),
            Dec::Dmr(d) => d.process(x, out),
        }
    }
}

const RATE: u32 = 1_200_000;
const CH_RATE: f32 = 48_000.0;
const OFFSET: f64 = 200_000.0;

struct Channel {
    freq: f64,
    nco: Nco,
    d1: Decim,
    d2: Decim,
    dec: Dec,
    a: Vec<Complex32>,
    b: Vec<Complex32>,
    c: Vec<Complex32>,
}

pub fn run(ctx: Ctx, p: Params) -> Result<()> {
    if p.proto == Proto::Hunt {
        return hunt(ctx, p.band);
    }
    let chans = p.proto.channels(p.custom_hz);
    let lo = chans.iter().map(|c| c.0).fold(f64::MAX, f64::min);
    let hi = chans.iter().map(|c| c.0).fold(f64::MIN, f64::max);
    if hi - lo > RATE as f64 * 0.7 {
        anyhow::bail!("channels span {:.0} kHz — too wide for one capture", (hi - lo) / 1e3);
    }
    let center = lo - OFFSET;
    let mut src = sdr::open(&ctx.cfg, center as u32, RATE)?;
    ctx.set_active(ModeKind::Data, (lo + hi) / 2.0, RATE as f64, src.describe(), format!("{} · {} ch", p.proto.name(), chans.len()));
    crate::okay!("data", "{} decoder on {}", p.proto.name(), chans.iter().map(|c| format!("{:.4}", c.0 / 1e6)).collect::<Vec<_>>().join(", "));
    let mut channels: Vec<Channel> = chans.iter().map(|(f, _)| Channel {
        freq: *f,
        nco: Nco::new(-(f - center), RATE as f64),
        d1: Decim::new(5, 20_000.0 / RATE as f32, 63),
        d2: Decim::new(5, 12_000.0 / 240_000.0, 95),
        dec: match p.proto {
            Proto::Acars => Dec::Acars(AcarsDecoder::new(CH_RATE)),
            Proto::Ais => Dec::Ais(AisDecoder::new(CH_RATE)),
            Proto::Aprs => Dec::Aprs(AprsDecoder::new(CH_RATE)),
            Proto::Pocsag => Dec::Pocsag(PocsagDecoder::new(CH_RATE)),
            Proto::Dmr | Proto::Hunt => Dec::Dmr(DmrDecoder::new(CH_RATE)),
        },
        a: vec![], b: vec![], c: vec![],
    }).collect();
    {
        let mut s = ctx.shared.lock();
        s.data.proto = Some(p.proto.name());
        s.data.channels = chans.iter().map(|(f, l)| crate::state::DataChannel { freq: *f, label: l.clone(), level_db: -100.0, msgs: 0 }).collect();
    }
    let mut spec = Spectrum::new(2048);
    let chunk = (RATE / 20) as usize;
    let mut iq = Vec::with_capacity(chunk);
    let mut out = vec![];
    while !ctx.stopped() {
        while let Ok(c) = ctx.rx.try_recv() {
            if let Cmd::Gain(g) = c { src.set_gain(g)?; }
        }
        src.read(&mut iq, chunk)?;
        spec.feed(&iq);
        if let Some(r) = spec.take_db() { ctx.publish_spectrum(r, center, RATE as f64); }
        let mut levels = vec![];
        for ch in channels.iter_mut() {
            ch.a.clear();
            ch.a.extend_from_slice(&iq);
            ch.nco.mix(&mut ch.a);
            ch.d1.process(&ch.a, &mut ch.b);
            ch.d2.process(&ch.b, &mut ch.c);
            levels.push(dsp::power_db(&ch.c));
            out.clear();
            ch.dec.process(&ch.c, &mut out);
            if !out.is_empty() {
                let mut s = ctx.shared.lock();
                for d in out.drain(..) {
                    record(&mut s, ch.freq, d, &ctx.cfg);
                }
            }
        }
        let mut s = ctx.shared.lock();
        for (c, l) in s.data.channels.iter_mut().zip(levels) { c.level_db = l; }
    }
    Ok(())
}

fn record(s: &mut crate::state::Shared, freq: f64, d: Decoded, cfg: &crate::config::Config) {
    let now = chrono::Utc::now();
    crate::data!(d.proto, "{} {}", d.from, d.summary);
    crate::msglog::append(&cfg.store_dir(), now, freq, &d);
    if let Some(c) = s.data.channels.iter_mut().find(|c| c.freq == freq) { c.msgs += 1; }
    if let Some((key, name)) = &d.entity {
        let e = s.data.entities.entry(key.clone()).or_insert_with(|| DataEntity {
            id: d.from.clone(), name: String::new(), proto: d.proto, first: now, last: now, count: 0, last_summary: String::new(), pos: None, dist_km: None,
        });
        e.last = now;
        e.count += 1;
        if !name.is_empty() { e.name = name.clone(); }
        if d.proto != "DMR" || e.id.is_empty() { e.id = d.from.clone(); }
        e.last_summary = d.summary.clone();
        if let Some((la, lo)) = d.pos {
            e.pos = Some((la, lo));
            e.dist_km = Some(crate::modes::adsb::dist_bearing(cfg.station_lat, cfg.station_lon, la, lo).0);
        }
    }
    s.data.messages.push_front(DataMsg { time: now, freq, d });
    s.data.messages.truncate(2000);
    s.data.total += 1;
}

// ------------------------------------------------------------------ HUNT

struct HuntChan {
    freq: f64,
    nco: Nco,
    d1: Decim,
    d2: Decim,
    dmr: DmrDecoder,
    pocsag: PocsagDecoder,
    a: Vec<Complex32>,
    b: Vec<Complex32>,
    c: Vec<Complex32>,
    probe: dsp::probe::Probe,
    powers: Vec<f32>,
    peak_db: f32,
    snr_db: f32,
    bw: f64,
    decoded: std::collections::BTreeMap<String, u32>,
    samples: Vec<String>,
}

impl HuntChan {
    fn new(freq: f64, center: f64) -> Self {
        Self {
            freq,
            nco: Nco::new(-(freq - center), RATE as f64),
            d1: Decim::new(5, 20_000.0 / RATE as f32, 63),
            d2: Decim::new(5, 12_000.0 / 240_000.0, 95),
            dmr: DmrDecoder::new(CH_RATE),
            pocsag: PocsagDecoder::new(CH_RATE),
            a: vec![], b: vec![], c: vec![],
            probe: Default::default(),
            powers: vec![],
            peak_db: -120.0, snr_db: 0.0, bw: 0.0,
            decoded: Default::default(),
            samples: vec![],
        }
    }
}

/// Narrow carriers (2.5–22 kHz wide, >10 dB over the floor) in a max-hold spectrum row.
fn find_channels(row: &[f32], center: f64) -> Vec<(f64, f32, f32, f64)> {
    let n = row.len();
    let bin = RATE as f64 / n as f64;
    let mut out = vec![];
    for (i, v) in dsp::find_peaks(row, 10.0, (12_500.0 / bin) as usize, 12) {
        if i < n / 12 || i > n - n / 12 || (i as i64 - n as i64 / 2).abs() < (8_000.0 / bin) as i64 { continue; }
        let lvl = v - 10.0;
        let (mut a, mut b) = (i, i);
        while a > 0 && row[a - 1] > lvl { a -= 1; }
        while b + 1 < n && row[b + 1] > lvl { b += 1; }
        let bw = (b - a + 1) as f64 * bin;
        if !(2_500.0..=22_000.0).contains(&bw) { continue; }
        let f = center - RATE as f64 / 2.0 + (i as f64 + 0.5) * bin;
        out.push(((f / 6_250.0).round() * 6_250.0, v, v - dsp::noise_floor(row), bw));
    }
    out
}

fn hunt(ctx: Ctx, band: (f64, f64)) -> Result<()> {
    let (start, end) = (band.0.min(band.1), band.0.max(band.1));
    let usable = RATE as f64 * 0.8;
    let hops: Vec<f64> = {
        let mut v = vec![];
        let mut c = start + usable / 2.0;
        loop { v.push(c); if c + usable / 2.0 >= end { break; } c += usable; }
        v
    };
    let mut src = sdr::open(&ctx.cfg, hops[0] as u32, RATE)?;
    ctx.set_active(ModeKind::Data, hops[0], RATE as f64, src.describe(), format!("HUNT {:.1}–{:.1} MHz", start / 1e6, end / 1e6));
    crate::okay!("hunt", "hunting {:.3}–{:.3} MHz in {} hops for DMR / POCSAG", start / 1e6, end / 1e6, hops.len());
    {
        let mut s = ctx.shared.lock();
        s.data.proto = Some("HUNT");
        s.data.channels.clear();
    }
    let chunk = (RATE / 20) as usize;
    let mut iq = Vec::with_capacity(chunk);
    let mut out = vec![];
    let mut sweep = 0u32;
    'outer: while !ctx.stopped() {
        sweep += 1;
        for (hi, &center) in hops.iter().enumerate() {
            if ctx.stopped() { break 'outer; }
            while let Ok(c) = ctx.rx.try_recv() { if let Cmd::Gain(g) = c { src.set_gain(g)?; } }
            src.set_center(center as u32)?;
            ctx.update_active(|a| { a.center_hz = center; a.detail = format!("HUNT {:.3} MHz · hop {}/{} · sweep {sweep}", center / 1e6, hi + 1, hops.len()); });
            for _ in 0..3 { src.read(&mut iq, chunk)?; } // ~150 ms: drop samples still in flight from the previous hop
            let mut spec = Spectrum::new(2048);
            let mut hold: Vec<f32> = vec![];
            let mut chans: Vec<HuntChan> = vec![];
            let t0 = std::time::Instant::now();
            let mut busy_until = t0 + std::time::Duration::from_millis(2800);
            while std::time::Instant::now() < busy_until && !ctx.stopped() {
                src.read(&mut iq, chunk)?;
                spec.feed(&iq);
                if let Some(r) = spec.take_db() {
                    if hold.len() != r.len() { hold = r.clone(); } else { for (h, v) in hold.iter_mut().zip(&r) { *h = h.max(*v); } }
                    ctx.publish_spectrum(r, center, RATE as f64);
                    for (f, lvl, snr, bw) in find_channels(&hold, center) {
                        if let Some(c) = chans.iter_mut().find(|c| (c.freq - f).abs() < 7_000.0) {
                            c.peak_db = c.peak_db.max(lvl);
                            c.snr_db = c.snr_db.max(snr);
                            c.bw = c.bw.max(bw);
                        } else if (start..=end).contains(&f) && chans.len() < 8 {
                            crate::debug!("hunt", "active channel {:.5} MHz", f / 1e6);
                            let mut c = HuntChan::new(f, center);
                            c.peak_db = lvl; c.snr_db = snr; c.bw = bw;
                            chans.push(c);
                        }
                    }
                    let mut s = ctx.shared.lock();
                    s.data.channels = chans.iter().map(|c| crate::state::DataChannel { freq: c.freq, label: format!("{:.4}", c.freq / 1e6), level_db: -100.0, msgs: 0 }).collect();
                }
                for ch in chans.iter_mut() {
                    ch.a.clear();
                    ch.a.extend_from_slice(&iq);
                    ch.nco.mix(&mut ch.a);
                    ch.d1.process(&ch.a, &mut ch.b);
                    ch.d2.process(&ch.b, &mut ch.c);
                    // analyse only while the signal is on: gate 6 dB over the quietest chunks seen
                    let pw = ch.c.iter().map(|z| z.norm_sqr()).sum::<f32>() / ch.c.len().max(1) as f32;
                    ch.powers.push(pw);
                    let mut q = ch.powers.clone();
                    q.sort_by(|a, b| a.partial_cmp(b).unwrap());
                    let quiet = q[q.len() / 5];
                    let loud = q[q.len() * 9 / 10];
                    // bursty channel: the quiet chunks are the noise → gate 6 dB above them;
                    // continuous channel (quiet ≈ loud): analyse everything
                    let gate = if loud > quiet * 8.0 { quiet * 4.0 } else { 0.0 };
                    ch.probe.push(&ch.c, gate);
                    out.clear();
                    ch.dmr.process(&ch.c, &mut out);
                    ch.pocsag.process(&ch.c, &mut out);
                    if !out.is_empty() {
                        // something decodes here: stay a bit longer on this hop (max 20 s)
                        busy_until = busy_until.max(std::time::Instant::now() + std::time::Duration::from_secs(3)).min(t0 + std::time::Duration::from_secs(20));
                        let mut s = ctx.shared.lock();
                        for mut d in out.drain(..) {
                            crate::okay!("hunt", "{} found on {:.5} MHz: {} {}", d.proto, ch.freq / 1e6, d.from, d.summary);
                            *ch.decoded.entry(d.proto.to_string()).or_default() += 1;
                            ch.samples.push(format!("{} {} {}", d.proto, d.from, d.summary));
                            d.entity = Some((format!("{}@{:.0}", d.proto, ch.freq / 100.0), format!("{} on {:.4} MHz", d.proto, ch.freq / 1e6)));
                            d.field("frequency", format!("{:.5} MHz", ch.freq / 1e6));
                            record(&mut s, ch.freq, d, &ctx.cfg);
                        }
                    }
                }
            }
            // store what we learned about each channel on this hop
            let now = chrono::Utc::now();
            let mut s = ctx.shared.lock();
            for ch in &chans {
                let dec = ch.decoded.keys().cloned().collect::<Vec<_>>().join("+");
                let res = ch.probe.analyze(&dec);
                s.discoveries.record(ch.freq, ch.bw, ch.peak_db, ch.snr_db, "hunt", &res.kind);
                let key = (ch.freq / 100.0).round() as u64;
                let e = s.data.hunt.entry(key).or_insert_with(|| crate::state::HuntFinding {
                    freq: ch.freq, first: now, last: now, visits: 0, peak_db: -120.0, snr_db: 0.0, bw_hz: 0.0,
                    decoded: Default::default(), probe: Default::default(), samples: vec![],
                });
                e.last = now;
                e.visits += 1;
                e.peak_db = e.peak_db.max(ch.peak_db);
                e.snr_db = ch.snr_db;
                e.bw_hz = ch.bw;
                for (k, v) in &ch.decoded { *e.decoded.entry(k.clone()).or_default() += v; }
                // keep the analysis with the most signal
                if res.active_s >= e.probe.active_s * 0.7 || !dec.is_empty() { e.probe = res; }
                e.samples.extend(ch.samples.iter().cloned());
                let n = e.samples.len();
                if n > 30 { e.samples.drain(..n - 30); }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::testutil::Harness;

    #[test]
    fn find_channels_keeps_narrow_carriers_on_the_6_25k_grid() {
        let n = 2048;
        let bin = RATE as f64 / n as f64; // ~586 Hz
        let center = 446.1e6;
        let mut row = vec![-90.0f32; n];
        let narrow = 446.30625e6; // 12 kHz wide channel
        let i = ((narrow - (center - RATE as f64 / 2.0)) / bin) as usize;
        for k in i - 10..=i + 10 { row[k] = -50.0 - 2.0 * (k as f32 - i as f32).abs(); }
        // a 100 kHz wide blob (broadcast/data) is not a hunt channel
        for k in 300..470 { row[k] = -50.0; }
        // nor the DC spike
        for k in n / 2 - 2..=n / 2 + 2 { row[k] = -40.0; }
        let ch = find_channels(&row, center);
        assert_eq!(ch.len(), 1, "{ch:?}");
        let (f, _, snr, bw) = ch[0];
        assert_eq!(f, narrow);
        assert!(snr > 30.0 && (2_500.0..=22_000.0).contains(&bw));
    }

    /// HUNT over PMR446 finds the simulated walkie-talkie and reports it as not decodable data.
    #[test]
    fn hunt_finds_the_pmr_channel() {
        let mut h = Harness::start("hunt", |_| {}, |ctx| run(ctx, Params { proto: Proto::Hunt, custom_hz: 0.0, band: (446.0e6, 446.2e6) }));
        let near = |s: &crate::state::Shared| s.data.hunt.values().any(|f| (f.freq - 446.00625e6).abs() < 1.0);
        assert!(h.wait_for(60, near), "PMR channel not found");
        h.finish().unwrap();
        let s = h.shared.lock();
        let f = s.data.hunt.values().find(|f| (f.freq - 446.00625e6).abs() < 1.0).unwrap();
        assert!(f.decoded.is_empty(), "analog voice decoded as {:?}", f.decoded);
        assert!(f.snr_db > 10.0);
        assert!(s.data.hunt.values().all(|f| (446.0e6..=446.2e6).contains(&f.freq)), "finding outside the band");
    }

    /// The ACARS path end to end: three channels at once, simulated airliner messages decoded.
    #[test]
    fn acars_decodes_simulated_messages() {
        let mut h = Harness::start("acars", |_| {}, |ctx| run(ctx, Params { proto: Proto::Acars, custom_hz: 0.0, band: (0.0, 0.0) }));
        assert!(h.wait_for(60, |s| s.data.messages.iter().any(|m| m.d.from.contains("EC-MLD"))), "no ACARS message decoded");
        h.finish().unwrap();
        let s = h.shared.lock();
        assert!(s.data.messages.iter().all(|m| m.d.proto == "ACARS"));
        assert!(s.data.entities.values().any(|e| e.id.contains("EC-MLD") || e.name.contains("EC-MLD")));
    }
}
