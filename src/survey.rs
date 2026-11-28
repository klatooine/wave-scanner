//! SURVEY: an unattended tour of everything worth receiving around Madrid. It runs the existing
//! modes one after another (ADS-B, ACARS, the fast radio scanner with auto-record on airband,
//! PMR446, marine and ham bands, APRS, the DMR/POCSAG hunt, ISM sensors, an FM broadcast pass),
//! takes a short raw IQ health capture of each band, and writes a report of what was found:
//! things to listen to (recorded WAVs), to read (decoded messages) and to look at (aircraft,
//! sensors, stations). `report.md` is for people (and Claude), `report.json` for programs.
use crate::config::Config;
use crate::engine::Engine;
use crate::modes::{self, Demod, ScanCfg, StartParams};
use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SRC: &str = "survey";

#[derive(clap::Args, Clone, Debug)]
pub struct SurveyArgs {
    /// Only these targets (comma separated ids, see --list)
    #[arg(long, value_delimiter = ',')]
    pub only: Vec<String>,
    /// Skip these targets
    #[arg(long, value_delimiter = ',')]
    pub skip: Vec<String>,
    /// Multiply every listening time (0.25 = a quick look, 3 = a long session)
    #[arg(long, default_value_t = 1.0)]
    pub scale: f64,
    /// Fixed tuner gain in dB for the whole survey ("auto" or unset = the configured gain)
    #[arg(long)]
    pub gain: Option<String>,
    /// Play the audio while scanning (default: silent; transmissions are recorded anyway)
    #[arg(long)]
    pub audio: bool,
    /// Skip the short raw-IQ health capture of each band
    #[arg(long)]
    pub no_iq: bool,
    /// Print the targets and exit
    #[arg(long)]
    pub list: bool,
}

#[derive(Clone)]
pub struct Target {
    pub id: &'static str,
    pub name: &'static str,
    /// what you can do with what is found here
    pub what: &'static str,
    pub secs: f64,
    pub params: StartParams,
    /// where the band sits (for the IQ health capture)
    pub center_hz: f64,
}

fn scan(start: f64, end: f64, step: f64, demod: Demod, volume: f32) -> StartParams {
    StartParams::Radio(modes::radio::Params {
        freq_hz: start * 1e6,
        demod,
        // below the noise: the scanner then uses its learned floor + 8 dB
        squelch_db: -100.0,
        volume,
        scan: Some(ScanCfg { start_hz: start * 1e6, end_hz: end * 1e6, step_hz: step * 1e3, voice_only: false }),
    })
}

fn data(proto: modes::data::Proto, band: (f64, f64)) -> StartParams {
    StartParams::Data(modes::data::Params { proto, custom_hz: 0.0, band: (band.0 * 1e6, band.1 * 1e6) })
}

/// The tour, roughly ordered by how likely it is to give something in Madrid.
pub fn plan(volume: f32) -> Vec<Target> {
    use modes::data::Proto;
    vec![
        Target { id: "adsb", name: "ADS-B aircraft (1090 MHz)", what: "see: aircraft positions, callsigns, altitudes", secs: 60.0, params: StartParams::Adsb, center_hz: 1090e6 },
        Target { id: "acars", name: "ACARS airline datalink (131 MHz)", what: "read: airliner ↔ airline text messages", secs: 90.0, params: data(Proto::Acars, (0.0, 0.0)), center_hz: 131.5e6 },
        Target { id: "airband", name: "Airband voice 118–137 MHz (AM)", what: "listen: pilots and Barajas / Cuatro Vientos / Torrejón controllers", secs: 150.0, params: scan(118.0, 137.0, 8.333, Demod::Am, volume), center_hz: 127.5e6 },
        Target { id: "pmr", name: "PMR446 walkie-talkies", what: "listen: licence-free radios (hunters, building sites, events, kids)", secs: 60.0, params: scan(446.00625, 446.19375, 12.5, Demod::Nfm, volume), center_hz: 446.1e6 },
        Target { id: "ham2m", name: "2 m ham voice 144–146 MHz", what: "listen: radio amateurs, repeaters (R0–R7 at 145.6–145.8)", secs: 75.0, params: scan(144.0, 146.0, 12.5, Demod::Nfm, volume), center_hz: 145.0e6 },
        Target { id: "aprs", name: "APRS packet (144.800 MHz)", what: "read: ham positions, weather stations, messages", secs: 60.0, params: data(Proto::Aprs, (0.0, 0.0)), center_hz: 144.8e6 },
        Target { id: "ham70", name: "70 cm ham voice 430–440 MHz", what: "listen: repeaters and simplex (DMR repeaters show up as digital)", secs: 75.0, params: scan(430.0, 440.0, 12.5, Demod::Nfm, volume), center_hz: 435.0e6 },
        Target { id: "marine", name: "Marine VHF 156–162 MHz", what: "listen: ships / ports (rare inland — the reservoirs and river rescue at most)", secs: 40.0, params: scan(156.0, 162.025, 25.0, Demod::Nfm, volume), center_hz: 159.0e6 },
        Target { id: "uhfhunt", name: "UHF business 440–470 MHz (DMR / POCSAG hunt)", what: "read: DMR radio IDs and talkgroups, pager messages", secs: 120.0, params: data(Proto::Hunt, (440.0, 470.0)), center_hz: 455e6 },
        Target { id: "vhfhunt", name: "VHF business / pagers 146–174 MHz (hunt)", what: "read: pager messages (hospitals, industry), DMR IDs", secs: 100.0, params: data(Proto::Hunt, (146.0, 174.0)), center_hz: 160e6 },
        Target { id: "ism", name: "ISM 433.92 MHz sensors (rtl_433)", what: "see: weather stations, tyre sensors, remotes, doorbells", secs: 60.0, params: StartParams::Ism(modes::ism::Params { freq_hz: 433.92e6 }), center_hz: 433.92e6 },
        Target { id: "fm", name: "FM broadcast 87.5–108 MHz", what: "listen: broadcast stations (names from RDS where learned)", secs: 45.0,
            params: StartParams::Discover(modes::discover::Params { start_hz: 87.5e6, end_hz: 108e6, dwell_ms: 300, threshold_db: 15.0 }), center_hz: 98e6 },
    ]
}

#[derive(Serialize, Default, Clone)]
pub struct Item {
    /// listen / read / see
    pub kind: String,
    pub freq_mhz: f64,
    pub title: String,
    pub detail: String,
    pub count: u64,
    pub files: Vec<String>,
}

#[derive(Serialize, Default, Clone)]
pub struct TargetResult {
    pub id: String,
    pub name: String,
    pub what: String,
    pub secs: f64,
    pub error: Option<String>,
    pub items: Vec<Item>,
    /// short raw-IQ health capture of the band
    pub iq: Option<String>,
    pub iq_verdict: Vec<String>,
    pub iq_floor_db: Option<f32>,
    pub iq_rms_codes: Option<f32>,
}

#[derive(Serialize, Default)]
pub struct Report {
    pub started_local: String,
    pub finished_local: String,
    pub station: (f64, f64),
    pub gain: String,
    pub simulated: bool,
    pub targets: Vec<TargetResult>,
}

pub fn run(cfg: &Config, a: &SurveyArgs) -> Result<PathBuf> {
    let mut cfg = cfg.clone();
    if let Some(g) = &a.gain {
        cfg.gain_db = if g.eq_ignore_ascii_case("auto") { None } else { Some(g.parse()?) };
    }
    let all = plan(if a.audio { 0.6 } else { 0.0 });
    if a.list {
        for t in &all { println!("{:<8} {:>4.0} s  {}  — {}", t.id, t.secs, t.name, t.what); }
        return Ok(PathBuf::new());
    }
    let targets: Vec<Target> = all.into_iter()
        .filter(|t| a.only.is_empty() || a.only.iter().any(|o| o == t.id))
        .filter(|t| !a.skip.iter().any(|o| o == t.id))
        .collect();
    let started = chrono::Local::now();
    let dir = cfg.subdir("survey").join(format!("{}{}", started.format("%Y%m%d-%H%M%S"), if cfg.simulate { "_SIM" } else { "" }));
    std::fs::create_dir_all(&dir)?;
    let total: f64 = targets.iter().map(|t| t.secs * a.scale).sum();
    crate::okay!(SRC, "{} targets, ~{:.0} min — report in {}", targets.len(), total / 60.0 + targets.len() as f64 * 0.1, dir.display());
    let mut eng = Engine::new(cfg.clone());
    let mut rep = Report {
        started_local: started.to_rfc3339(),
        station: (cfg.station_lat, cfg.station_lon),
        gain: cfg.gain_db.map(|g| format!("{g:.1} dB")).unwrap_or("auto".into()),
        simulated: cfg.simulate,
        ..Default::default()
    };
    for (i, t) in targets.iter().enumerate() {
        crate::okay!(SRC, "[{}/{}] {} ({:.0} s)", i + 1, targets.len(), t.name, t.secs * a.scale);
        let r = run_target(&mut eng, &cfg, t, a, &dir);
        crate::info!(SRC, "{}: {} findings{}", t.id, r.items.len(), r.error.as_ref().map(|e| format!(", error: {e}")).unwrap_or_default());
        rep.targets.push(r);
        // write as we go, so an interrupted survey still leaves a report
        rep.finished_local = chrono::Local::now().to_rfc3339();
        write(&dir, &rep)?;
    }
    eng.stop();
    rep.finished_local = chrono::Local::now().to_rfc3339();
    write(&dir, &rep)?;
    crate::okay!(SRC, "done: {}", dir.join("report.md").display());
    Ok(dir.join("report.md"))
}

fn run_target(eng: &mut Engine, cfg: &Config, t: &Target, a: &SurveyArgs, dir: &std::path::Path) -> TargetResult {
    let mut r = TargetResult { id: t.id.into(), name: t.name.into(), what: t.what.into(), secs: t.secs * a.scale, ..Default::default() };
    if !a.no_iq {
        match crate::sdr::capture::capture_one(cfg, t.center_hz, 2_048_000, cfg.gain_db, 0.5, t.name, &dir.join("iq")) {
            Ok(p) => {
                r.iq = Some(p.display().to_string());
                if let Some(s) = std::fs::read_to_string(p.with_extension("json")).ok()
                    .and_then(|j| serde_json::from_str::<crate::sdr::capture::Meta>(&j).ok()).and_then(|m| m.stats) {
                    r.iq_verdict = s.verdict;
                    r.iq_floor_db = Some(s.noise_floor_db);
                    r.iq_rms_codes = Some(s.rms_i.max(s.rms_q));
                }
            }
            Err(e) => r.error = Some(format!("IQ capture: {e:#}")),
        }
    }
    {
        let mut s = eng.shared.lock();
        s.radio = Default::default();
        s.radio.auto_record = true;
        s.data = Default::default();
        s.adsb = Default::default();
        s.ism = Default::default();
    }
    let t0_unix = chrono::Utc::now().timestamp();
    eng.start(t.params.clone());
    let t0 = Instant::now();
    let dur = Duration::from_secs_f64(r.secs);
    while t0.elapsed() < dur {
        std::thread::sleep(Duration::from_millis(250));
        eng.tick();
        if eng.active_kind().is_none() { break; }
        if let StartParams::Discover(_) = t.params {
            if eng.shared.lock().discover.as_ref().is_some_and(|d| d.pass >= 2) { break; }
        }
    }
    let crashed = eng.active_kind().is_none();
    eng.stop();
    let s = eng.shared.lock();
    if crashed {
        if let Some(e) = &s.last_error { r.error = Some(e.lines().next().unwrap_or("").to_string()); }
    }
    r.items = harvest(&s, &t.params, t0_unix);
    r
}

/// Turn what the mode left in the shared state into report items.
fn harvest(s: &crate::state::Shared, p: &StartParams, since_unix: i64) -> Vec<Item> {
    let mut items = vec![];
    match p {
        StartParams::Adsb => {
            let mut v: Vec<_> = s.adsb.aircraft.values().filter(|a| a.msgs > 0).collect();
            v.sort_by(|a, b| a.dist_km.unwrap_or(1e9).partial_cmp(&b.dist_km.unwrap_or(1e9)).unwrap());
            for a in v {
                items.push(Item {
                    kind: "see".into(), freq_mhz: 1090.0,
                    title: format!("{:06X} {}", a.icao, a.callsign.trim()),
                    detail: format!("{} ft · {} kt · {}", a.alt_ft.map(|x| x.to_string()).unwrap_or("?".into()),
                        a.gs_kt.map(|x| format!("{x:.0}")).unwrap_or("?".into()),
                        a.dist_km.map(|d| format!("{d:.0} km away")).unwrap_or("no position".into())),
                    count: a.msgs, files: vec![],
                });
            }
        }
        StartParams::Radio(_) => {
            // stops of the scanner, grouped by channel, with the recordings made there
            let mut by: BTreeMap<i64, (Item, f32)> = BTreeMap::new();
            let key = |f: f64| (f / 100.0).round() as i64;
            let blank = |f: f64| (Item { kind: "listen".into(), freq_mhz: f / 1e6, title: crate::modes::discover::guess_kind(f, 10e3), ..Default::default() }, f32::MIN);
            for (_, f, sig) in &s.radio.hits {
                let e = by.entry(key(*f)).or_insert_with(|| blank(*f));
                e.0.count += 1;
                e.1 = e.1.max(*sig);
            }
            for (_, f, secs, path) in &s.radio.tx_saved {
                let e = by.entry(key(*f)).or_insert_with(|| blank(*f));
                e.0.files.push(format!("{} ({secs:.1} s)", path.display()));
            }
            for (_, proto, what) in &s.radio.digital {
                items.push(Item { kind: "read".into(), title: proto.clone(), detail: what.clone(), count: 1, ..Default::default() });
            }
            let mut v: Vec<Item> = by.into_values().map(|(mut i, sig)| { if sig > f32::MIN { i.detail = format!("strongest {sig:.0} dB"); } i }).collect();
            v.sort_by(|a, b| b.files.len().cmp(&a.files.len()).then(b.count.cmp(&a.count)));
            items.extend(v);
        }
        StartParams::Data(_) => {
            for e in s.data.entities.values() {
                items.push(Item { kind: "read".into(), title: format!("{} {}", e.proto, e.name), detail: e.last_summary.clone(), count: e.count,
                    freq_mhz: 0.0, files: vec![] });
            }
            // distinct messages (the same text repeated is counted, not listed again)
            let mut seen: BTreeMap<(String, String), Item> = BTreeMap::new();
            for m in &s.data.messages {
                let e = seen.entry((m.d.from.clone(), m.d.summary.clone())).or_insert_with(|| Item {
                    kind: "read".into(), freq_mhz: m.freq / 1e6, title: format!("{} from {}", m.d.proto, m.d.from), detail: m.d.summary.clone(), count: 0, files: vec![] });
                e.count += 1;
            }
            items.extend(seen.into_values().take(80));
            for h in s.data.hunt.values() {
                let dec: Vec<String> = h.decoded.iter().map(|(k, n)| format!("{k}×{n}")).collect();
                items.push(Item {
                    kind: if dec.is_empty() { "see".into() } else { "read".into() }, freq_mhz: h.freq / 1e6,
                    title: format!("active channel, +{:.0} dB, {:.1} kHz", h.snr_db, h.bw_hz / 1e3),
                    detail: format!("{}{}{}", if dec.is_empty() { "nothing decoded".into() } else { dec.join(", ") },
                        if h.probe.kind.is_empty() { String::new() } else { format!(" · looks like {}", h.probe.kind) },
                        h.samples.first().map(|x| format!(" · e.g. {x}")).unwrap_or_default()),
                    count: h.visits as u64, files: vec![],
                });
            }
        }
        StartParams::Ism(_) => {
            for d in s.ism.devices.values() {
                items.push(Item { kind: "see".into(), freq_mhz: 433.92, title: format!("{} id {}", d.model, d.id), detail: d.last.clone(), count: d.count, files: vec![] });
            }
        }
        StartParams::Discover(_) => {
            let mut v: Vec<_> = s.discoveries.items.iter().filter(|f| f.last >= since_unix && (87.5e6..108e6).contains(&f.freq)).collect();
            v.sort_by(|a, b| a.freq.partial_cmp(&b.freq).unwrap());
            for f in v {
                let key = ((f.freq / 50e3).round() * 50e3 / 1e3) as u64;
                let name = s.stations.iter().find(|(k, _)| (**k as i64 - key as i64).abs() <= 50 || (**k as i64 - (f.freq.round() as i64)).abs() <= 50_000).map(|(_, n)| n.clone());
                items.push(Item { kind: "listen".into(), freq_mhz: f.freq / 1e6, title: name.unwrap_or_else(|| "FM station".into()),
                    detail: format!("+{:.0} dB", f.snr_db), count: 1, files: vec![] });
            }
        }
        _ => {}
    }
    items
}

fn write(dir: &std::path::Path, rep: &Report) -> Result<()> {
    std::fs::write(dir.join("report.json"), serde_json::to_string_pretty(rep)?)?;
    std::fs::write(dir.join("report.md"), markdown(rep))?;
    Ok(())
}

pub fn markdown(rep: &Report) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "# Signal survey {}{}\n", &rep.started_local[..16.min(rep.started_local.len())].replace('T', " "), if rep.simulated { " (SIMULATOR)" } else { "" });
    let _ = writeln!(o, "Station {:.4}, {:.4} · gain {} · finished {}\n", rep.station.0, rep.station.1, rep.gain, &rep.finished_local[11..19.min(rep.finished_local.len())]);
    // highlights first: the bands where something can actually be heard / read
    let _ = writeln!(o, "## Summary\n\n| band | found | listen | read | see | band health |\n|---|---:|---:|---:|---:|---|");
    for t in &rep.targets {
        let n = |k: &str| t.items.iter().filter(|i| i.kind == k).count();
        let rec: usize = t.items.iter().map(|i| i.files.len()).sum();
        let health = match (&t.error, t.iq_rms_codes) {
            (Some(e), _) => format!("ERROR {e}"),
            (_, Some(rms)) => format!("floor {:.0} dB, RMS {rms:.1} codes{}", t.iq_floor_db.unwrap_or(0.0),
                t.iq_verdict.iter().find(|v| v.starts_with("OVERLOAD") || v.contains("tiny") || v.contains("comb")).map(|v| format!(" — {}", v.split(':').next().unwrap_or(v))).unwrap_or_default()),
            _ => "-".into(),
        };
        let _ = writeln!(o, "| {} | {} | {}{} | {} | {} | {} |", t.name, t.items.len(), n("listen"), if rec > 0 { format!(" ({rec} rec)") } else { String::new() }, n("read"), n("see"), health);
    }
    for t in &rep.targets {
        let _ = writeln!(o, "\n## {}\n\n_{}_ · {:.0} s{}\n", t.name, t.what, t.secs, t.error.as_ref().map(|e| format!(" · **error:** {e}")).unwrap_or_default());
        if t.items.is_empty() { let _ = writeln!(o, "Nothing found."); }
        for i in t.items.iter().take(40) {
            let f = if i.freq_mhz > 0.0 { format!("{:.4} MHz ", i.freq_mhz) } else { String::new() };
            let _ = writeln!(o, "- **{}** {f}{} — {}{}", i.kind, i.title, i.detail, if i.count > 1 { format!(" (×{})", i.count) } else { String::new() });
            for p in i.files.iter().take(5) { let _ = writeln!(o, "  - `{p}`"); }
        }
        if t.items.len() > 40 { let _ = writeln!(o, "- … {} more in report.json", t.items.len() - 40); }
        if let Some(iq) = &t.iq {
            let _ = writeln!(o, "\nIQ health capture: `{iq}`");
            for v in &t.iq_verdict { let _ = writeln!(o, "  - {v}"); }
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quick survey against the simulator finds the simulated aircraft and PMR traffic and
    /// writes both reports.
    #[test]
    fn survey_writes_a_report() {
        let dir = crate::modes::testutil::temp_dir("survey");
        let cfg = Config { simulate: true, data_dir: dir.clone(), ..Default::default() };
        let a = SurveyArgs { only: vec!["pmr".into(), "fm".into()], skip: vec![], scale: 0.25, gain: Some("30".into()), audio: false, no_iq: false, list: false };
        let md = run(&cfg, &a).unwrap();
        let text = std::fs::read_to_string(&md).unwrap();
        assert!(text.contains("PMR446") && text.contains("FM broadcast"), "{text}");
        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(md.with_file_name("report.json")).unwrap()).unwrap();
        let t = json["targets"].as_array().unwrap();
        assert_eq!(t.len(), 2);
        assert!(t[0]["iq"].is_string(), "no IQ capture: {}", t[0]);
        assert!(t[1]["items"].as_array().unwrap().iter().any(|i| (i["freq_mhz"].as_f64().unwrap() - 98.0).abs() < 0.1), "simulated 98.0 MHz station missing: {}", t[1]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
