//! Overnight scheduler: records every good satellite pass and, in between, scans the airband
//! with auto-record on, by itself. One dongle, so it is always exactly one of the two.
//!
//! Runs inside the app (Recordings page → Overnight) or headless as `wave-scanner schedule`,
//! which is meant to be left running on the machine (or as a systemd user service).
use crate::engine::Engine;
use crate::modes::{self, Demod, ScanCfg, StartParams};
use crate::orbit::{Pass, SATS};
use crate::state::ModeKind;
use chrono::{DateTime, Duration, Local, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SchedConfig {
    /// satellites to record, names as in `passes` (METEOR-M2 3, ISS, SO-50…)
    pub sats: Vec<String>,
    /// only passes at least this high (degrees)
    pub min_el: f64,
    /// scan the airband with auto-record between passes
    pub airband: bool,
    pub airband_start_mhz: f64,
    pub airband_end_mhz: f64,
    pub airband_step_khz: f64,
    /// fixed tuner gain while the scheduler runs (38–40 dB works well here)
    pub gain_db: f32,
    /// switch to the satellite this many seconds before AOS
    pub lead_s: i64,
    /// audio volume of the airband scanner (0 = silent, for the night)
    pub volume: f32,
}

impl Default for SchedConfig {
    fn default() -> Self {
        Self {
            sats: vec!["METEOR-M2 3".into(), "METEOR-M2 4".into(), "ISS".into(), "SO-50".into()],
            min_el: 25.0,
            airband: true,
            airband_start_mhz: 118.0,
            airband_end_mhz: 137.0,
            airband_step_khz: 8.333,
            gain_db: 40.0,
            lead_s: 30,
            volume: 0.0,
        }
    }
}

fn norm(x: &str) -> String { x.to_lowercase().replace([' ', '-'], "") }

/// Index into `SATS` of a satellite name ("so50", "METEOR-M2 3"…).
pub fn sat_index(name: &str) -> Option<usize> {
    SATS.iter().position(|s| norm(s.name) == norm(name))
}

impl SchedConfig {
    fn wants(&self, p: &Pass) -> bool {
        p.max_el >= self.min_el && self.sats.iter().any(|s| norm(s) == norm(&p.sat))
    }
}

#[derive(Clone, Debug)]
pub enum Task {
    Pass(Pass),
    Airband,
    Idle,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub task: Task,
    pub from: DateTime<Utc>,
    pub until: DateTime<Utc>,
}

impl Step {
    pub fn describe(&self) -> String {
        let t = |d: &DateTime<Utc>| d.with_timezone(&Local).format("%a %H:%M").to_string();
        match &self.task {
            Task::Pass(p) => format!("{} → {}  {} pass, max {:.0}° ({})", t(&self.from), t(&self.until), p.sat, p.max_el, crate::orbit::pass_quality(p.max_el).0),
            Task::Airband => format!("{} → {}  airband scan + record every call", t(&self.from), t(&self.until)),
            Task::Idle => format!("{} → {}  idle", t(&self.from), t(&self.until)),
        }
    }
}

/// The passes worth recording, overlaps resolved in favour of the higher pass.
pub fn chosen_passes(passes: &[Pass], cfg: &SchedConfig, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<Pass> {
    let mut v: Vec<Pass> = passes.iter().filter(|p| cfg.wants(p) && p.los > from && p.aos < to).cloned().collect();
    v.sort_by_key(|p| p.aos);
    let mut out: Vec<Pass> = vec![];
    for p in v {
        let lead = Duration::seconds(cfg.lead_s);
        match out.last() {
            Some(last) if p.aos - lead < last.los => {
                if p.max_el > last.max_el { *out.last_mut().unwrap() = p; }
            }
            _ => out.push(p),
        }
    }
    out
}

/// What the scheduler will do from `now` to `end`.
pub fn timeline(now: DateTime<Utc>, end: DateTime<Utc>, passes: &[Pass], cfg: &SchedConfig) -> Vec<Step> {
    let gap = if cfg.airband { Task::Airband } else { Task::Idle };
    let mut out = vec![];
    let mut t = now;
    for p in chosen_passes(passes, cfg, now, end) {
        let start = (p.aos - Duration::seconds(cfg.lead_s)).max(now);
        if start > t { out.push(Step { task: gap.clone(), from: t, until: start }); }
        let until = p.los.min(end);
        out.push(Step { task: Task::Pass(p), from: start.max(t), until });
        t = until;
    }
    if end > t { out.push(Step { task: gap, from: t, until: end }); }
    out
}

/// The pass to be on right now, if any.
pub fn current_pass(now: DateTime<Utc>, passes: &[Pass], cfg: &SchedConfig) -> Option<Pass> {
    chosen_passes(passes, cfg, now, now + Duration::hours(2))
        .into_iter()
        .find(|p| now >= p.aos - Duration::seconds(cfg.lead_s) && now < p.los)
}

/// "07:00" (next time it is 07:00 here), "8h" / "90m" (from now) or an RFC 3339 time.
pub fn parse_until(s: &str, now: DateTime<Local>) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Some(h) = s.strip_suffix('h').and_then(|x| x.parse::<f64>().ok()) {
        return Some(now.with_timezone(&Utc) + Duration::seconds((h * 3600.0) as i64));
    }
    if let Some(m) = s.strip_suffix('m').and_then(|x| x.parse::<f64>().ok()) {
        return Some(now.with_timezone(&Utc) + Duration::seconds((m * 60.0) as i64));
    }
    if let Ok(t) = chrono::NaiveTime::parse_from_str(s, "%H:%M") {
        let today = now.date_naive().and_time(t).and_local_timezone(Local).earliest()?;
        let at = if today <= now { today + Duration::days(1) } else { today };
        return Some(at.with_timezone(&Utc));
    }
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

#[derive(Clone, Debug, PartialEq)]
enum Doing {
    Nothing,
    Pass { sat: String, aos: DateTime<Utc> },
    Airband,
}

/// The running scheduler. Call `tick` regularly (the engine does, from its own tick).
pub struct Scheduler {
    pub cfg: SchedConfig,
    pub until: Option<DateTime<Utc>>,
    pub started: DateTime<Utc>,
    doing: Doing,
    /// (sat, aos) → start attempts, so a pass that keeps failing is not retried forever
    attempts: HashMap<(String, i64), u32>,
    retry_at: Option<std::time::Instant>,
    pub passes_recorded: u32,
    pub calls_before: usize,
    pub status: String,
    journal: Option<std::path::PathBuf>,
    prev_gain: Option<Option<f32>>,
}

impl Scheduler {
    pub fn new(cfg: SchedConfig, until: Option<DateTime<Utc>>, data_dir: &std::path::Path) -> Self {
        let dir = data_dir.join("schedule");
        let _ = std::fs::create_dir_all(&dir);
        Self {
            cfg, until, started: Utc::now(), doing: Doing::Nothing, attempts: HashMap::new(), retry_at: None,
            passes_recorded: 0, calls_before: 0, status: "starting".into(), journal: Some(dir.join("journal.log")), prev_gain: None,
        }
    }

    fn note(&mut self, msg: String) {
        crate::okay!("sched", "{msg}");
        if let Some(p) = &self.journal {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                let _ = writeln!(f, "{} {msg}", Local::now().format("%Y-%m-%d %H:%M:%S"));
            }
        }
    }

    pub fn timeline(&self, eng: &Engine, hours: i64) -> Vec<Step> {
        let now = Utc::now();
        let end = self.until.unwrap_or(now + Duration::hours(hours)).min(now + Duration::hours(hours));
        timeline(now, end, &eng.orbit.lock().passes, &self.cfg)
    }

    fn start(&mut self, eng: &mut Engine, p: StartParams) {
        if self.prev_gain.is_none() { self.prev_gain = Some(eng.cfg.gain_db); }
        eng.cfg.gain_db = Some(self.cfg.gain_db);
        eng.start(p);
    }

    fn airband_params(&self) -> StartParams {
        let c = &self.cfg;
        StartParams::Radio(modes::radio::Params {
            freq_hz: c.airband_start_mhz * 1e6,
            demod: Demod::Am,
            // below the noise = automatic squelch (learned floor + 8 dB)
            squelch_db: -100.0,
            volume: c.volume,
            scan: Some(ScanCfg { start_hz: c.airband_start_mhz * 1e6, end_hz: c.airband_end_mhz * 1e6, step_hz: c.airband_step_khz * 1e3, voice_only: false }),
        })
    }

    /// Stop whatever the scheduler started and give the configured gain back.
    pub fn stop(&mut self, eng: &mut Engine) {
        if self.doing != Doing::Nothing { eng.stop(); }
        if let Some(g) = self.prev_gain.take() { eng.cfg.gain_db = g; }
        self.doing = Doing::Nothing;
        let calls = self.calls(eng);
        self.note(format!("scheduler stopped: {} pass(es) recorded, {} airband call(s) saved", self.passes_recorded, calls));
    }

    fn calls(&self, eng: &Engine) -> usize {
        eng.shared.lock().radio.tx_saved.len().saturating_sub(self.calls_before)
    }

    /// Returns false once the scheduler is finished (its end time passed).
    pub fn tick(&mut self, eng: &mut Engine) -> bool {
        let now = Utc::now();
        if self.until.is_some_and(|u| now >= u) {
            self.note("end time reached".into());
            self.stop(eng);
            return false;
        }
        let (loading, passes) = {
            let o = eng.orbit.lock();
            (o.loading && o.passes.is_empty(), o.passes.clone())
        };
        if loading {
            self.status = "waiting for the pass predictions…".into();
            return true;
        }
        let want = current_pass(now, &passes, &self.cfg).filter(|p| {
            self.attempts.get(&(p.sat.clone(), p.aos.timestamp())).copied().unwrap_or(0) < 2
        });
        let running = eng.active_kind();
        match (&want, &self.doing) {
            (Some(p), Doing::Pass { sat, aos }) if *sat == p.sat && *aos == p.aos => {
                if running != Some(ModeKind::Weather) {
                    // ended before LOS: count it once, retry once if it failed early
                    let failed = eng.shared.lock().last_error.clone();
                    if let Some(e) = failed {
                        self.note(format!("{} capture failed: {}", p.sat, e.lines().next().unwrap_or("")));
                        self.doing = Doing::Nothing;
                    }
                }
                self.status = format!("recording {} (max {:.0}°) until {}", p.sat, p.max_el, p.los.with_timezone(&Local).format("%H:%M:%S"));
            }
            (Some(p), _) => {
                let Some(i) = sat_index(&p.sat) else { return true };
                *self.attempts.entry((p.sat.clone(), p.aos.timestamp())).or_insert(0) += 1;
                let info = &SATS[i];
                let params = modes::weather::Params {
                    sat_index: i, freq_hz: info.freqs_mhz[0] * 1e6, baud: 72_000, oqpsk: true,
                    record: true, auto_decode: true, until: Some(p.los + Duration::seconds(10)),
                };
                self.note(format!("AOS {} — recording {:.3} MHz, max {:.0}°, LOS {}", p.sat, info.freqs_mhz[0], p.max_el, p.los.with_timezone(&Local).format("%H:%M:%S")));
                self.start(eng, StartParams::Weather(params));
                self.doing = Doing::Pass { sat: p.sat.clone(), aos: p.aos };
            }
            (None, Doing::Pass { sat, .. }) => {
                if running == Some(ModeKind::Weather) {
                    self.status = format!("finishing {sat}");
                } else {
                    self.passes_recorded += 1;
                    self.note(format!("{sat} pass done"));
                    self.doing = Doing::Nothing;
                }
            }
            (None, Doing::Airband) => {
                if running != Some(ModeKind::Radio) {
                    // crashed (dongle hiccup?): restart after a pause
                    let at = *self.retry_at.get_or_insert_with(|| std::time::Instant::now() + std::time::Duration::from_secs(30));
                    if std::time::Instant::now() >= at {
                        self.retry_at = None;
                        self.note("airband scanner stopped — restarting".into());
                        let p = self.airband_params();
                        eng.shared.lock().radio.auto_record = true;
                        self.start(eng, p);
                    }
                    self.status = "airband scanner restarting…".into();
                } else {
                    let next = chosen_passes(&passes, &self.cfg, now, now + Duration::hours(36)).into_iter().next();
                    self.status = format!("airband: {} call(s) saved{}", self.calls(eng),
                        next.map(|p| format!(" · next {} at {}", p.sat, p.aos.with_timezone(&Local).format("%H:%M"))).unwrap_or_default());
                }
            }
            (None, Doing::Nothing) => {
                if self.cfg.airband {
                    self.note(format!("airband scan {:.0}–{:.0} MHz, recording every call", self.cfg.airband_start_mhz, self.cfg.airband_end_mhz));
                    let p = self.airband_params();
                    {
                        let mut s = eng.shared.lock();
                        s.radio.auto_record = true;
                        s.radio.noise_reduction_off = false;
                    }
                    self.start(eng, p);
                    self.calls_before = eng.shared.lock().radio.tx_saved.len();
                    self.doing = Doing::Airband;
                } else {
                    if running.is_some() { eng.stop(); }
                    let next = chosen_passes(&passes, &self.cfg, now, now + Duration::hours(36)).into_iter().next();
                    self.status = match next {
                        Some(p) => format!("idle · next {} at {}", p.sat, p.aos.with_timezone(&Local).format("%H:%M")),
                        None => "idle · no wanted pass in the next 36 h".into(),
                    };
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(sat: &str, aos_min: i64, len_min: i64, el: f64) -> Pass {
        let t0 = DateTime::parse_from_rfc3339("2026-11-28T22:00:00Z").unwrap().with_timezone(&Utc);
        Pass { sat: sat.into(), norad: 0, aos: t0 + Duration::minutes(aos_min), los: t0 + Duration::minutes(aos_min + len_min), tca: t0 + Duration::minutes(aos_min + len_min / 2), max_el: el, aos_az: 0.0, los_az: 180.0 }
    }
    fn t(min: i64) -> DateTime<Utc> { DateTime::parse_from_rfc3339("2026-11-28T22:00:00Z").unwrap().with_timezone(&Utc) + Duration::minutes(min) }

    #[test]
    fn timeline_fills_gaps_with_airband_and_skips_low_or_unwanted_passes() {
        let passes = vec![
            pass("METEOR-M2 3", 30, 15, 60.0),
            pass("METEOR-M2 4", 100, 14, 12.0), // too low
            pass("NOAA 99", 150, 10, 80.0),     // not in the list
            pass("ISS", 200, 10, 40.0),
        ];
        let tl = timeline(t(0), t(300), &passes, &SchedConfig::default());
        let kinds: Vec<String> = tl.iter().map(|s| match &s.task { Task::Pass(p) => p.sat.clone(), Task::Airband => "air".into(), Task::Idle => "idle".into() }).collect();
        assert_eq!(kinds, ["air", "METEOR-M2 3", "air", "ISS", "air"]);
        assert_eq!(tl[1].from, t(30) - Duration::seconds(30));
        assert_eq!(tl[1].until, t(45));
        assert_eq!(tl.last().unwrap().until, t(300));
    }

    #[test]
    fn overlapping_passes_keep_the_higher_one() {
        let passes = vec![pass("ISS", 10, 10, 30.0), pass("SO-50", 15, 10, 70.0), pass("METEOR-M2 3", 40, 15, 45.0)];
        let v = chosen_passes(&passes, &SchedConfig::default(), t(0), t(100));
        assert_eq!(v.iter().map(|p| p.sat.as_str()).collect::<Vec<_>>(), ["SO-50", "METEOR-M2 3"]);
    }

    #[test]
    fn current_pass_starts_at_the_lead_time() {
        let passes = vec![pass("SO-50", 10, 10, 50.0)];
        let c = SchedConfig::default();
        assert!(current_pass(t(9), &passes, &c).is_none());
        assert!(current_pass(t(10) - Duration::seconds(20), &passes, &c).is_some());
        assert!(current_pass(t(19), &passes, &c).is_some());
        assert!(current_pass(t(20), &passes, &c).is_none());
    }

    #[test]
    fn no_airband_means_idle_gaps() {
        let c = SchedConfig { airband: false, ..Default::default() };
        let tl = timeline(t(0), t(60), &[pass("ISS", 20, 10, 50.0)], &c);
        assert!(matches!(tl[0].task, Task::Idle));
    }

    #[test]
    fn parses_end_times() {
        let now = Local::now();
        let u = parse_until("8h", now).unwrap();
        assert!((u - now.with_timezone(&Utc)).num_minutes() == 480);
        let u = parse_until("07:00", now).unwrap().with_timezone(&Local);
        assert_eq!(u.format("%H:%M").to_string(), "07:00");
        assert!(u > now && u - now <= Duration::hours(24));
        assert!(parse_until("soon", now).is_none());
    }

    #[test]
    fn knows_satellite_names() {
        assert!(sat_index("so50").is_some());
        assert!(sat_index("METEOR-M2 3").is_some());
        assert!(sat_index("nope").is_none());
    }

    /// End to end on the simulator: a pass in progress is recorded, then the airband scanner takes over.
    #[test]
    fn engine_records_the_pass_then_scans_the_airband() {
        let dir = crate::modes::testutil::temp_dir("sched");
        let cfg = crate::config::Config { simulate: true, data_dir: dir.clone(), ..Default::default() };
        let mut eng = Engine::new(cfg);
        let t0 = std::time::Instant::now();
        while eng.orbit.lock().loading && t0.elapsed().as_secs() < 20 { std::thread::sleep(std::time::Duration::from_millis(50)); }
        let now = Utc::now();
        let so50 = Pass { sat: "SO-50".into(), norad: 27607, aos: now - Duration::minutes(1), los: now + Duration::seconds(4), tca: now, max_el: 60.0, aos_az: 0.0, los_az: 180.0 };
        {
            let mut o = eng.orbit.lock();
            o.passes = vec![so50];
            o.computed_at = Some(std::time::Instant::now());
        }
        eng.start_schedule(SchedConfig::default(), Some(now + Duration::seconds(40)));
        let mut saw = vec![];
        while t0.elapsed().as_secs() < 60 {
            eng.tick();
            let k = eng.active_kind();
            if saw.last() != Some(&k) { saw.push(k); }
            if k == Some(ModeKind::Radio) { break; }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(saw.contains(&Some(ModeKind::Weather)), "{saw:?}");
        assert_eq!(saw.last(), Some(&Some(ModeKind::Radio)), "{saw:?}");
        assert!(eng.shared.lock().radio.auto_record);
        assert_eq!(eng.sched.as_ref().unwrap().passes_recorded, 1);
        assert_eq!(eng.cfg.gain_db, Some(40.0));
        eng.stop_schedule();
        assert!(eng.active_kind().is_none());
        assert_eq!(eng.cfg.gain_db, None, "gain given back");
        let files: Vec<_> = std::fs::read_dir(dir.join("satellites")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert!(files.iter().any(|f| f.contains("SO-50")), "{files:?}");
        let j = std::fs::read_to_string(dir.join("simulator/schedule/journal.log")).unwrap();
        assert!(j.contains("AOS SO-50") && j.contains("airband scan"), "{j}");
    }
}
