//! Auto-capture ("arm"): record the next passes of the chosen satellites, or of every
//! satellite, by itself while the app is open. Several satellites can be armed at once;
//! overlapping passes go to the higher one. "Arm all" can stop after a number of passes.
//!
//! The choice is kept in `<data dir>/armed.json` so it survives a restart of the app.
use crate::orbit::{Pass, SATS};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Start this long before AOS.
pub const LEAD_S: i64 = 20;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ArmConfig {
    /// armed satellites, names as in `SATS`
    pub sats: Vec<String>,
    /// every satellite in `SATS`, whatever `sats` says
    pub all: bool,
    /// disarm after this many recorded passes (0 = keep going)
    pub max_passes: u32,
    /// only passes at least this high (degrees)
    pub min_el: f64,
    /// Meteor LRPT settings for the captures
    pub baud80: bool,
    pub oqpsk: bool,
    pub auto_decode: bool,
    /// frequency per satellite when not its first one (MHz)
    pub freqs: std::collections::BTreeMap<String, f64>,
}

impl Default for ArmConfig {
    fn default() -> Self {
        Self { sats: vec![], all: false, max_passes: 0, min_el: 10.0, baud80: false, oqpsk: true, auto_decode: true, freqs: Default::default() }
    }
}

fn norm(x: &str) -> String { x.to_lowercase().replace([' ', '-'], "") }

impl ArmConfig {
    pub fn path(store_dir: &Path) -> PathBuf { store_dir.join("armed.json") }

    pub fn load(store_dir: &Path) -> Self {
        std::fs::read_to_string(Self::path(store_dir)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self, store_dir: &Path) {
        if let Ok(j) = serde_json::to_string_pretty(self) { let _ = std::fs::write(Self::path(store_dir), j); }
    }

    /// Anything armed at all.
    pub fn any(&self) -> bool { self.all || !self.sats.is_empty() }

    pub fn is_armed(&self, name: &str) -> bool {
        self.all || self.sats.iter().any(|s| norm(s) == norm(name))
    }

    /// Capture settings for a pass of satellite `i` (index into `SATS`).
    pub fn params(&self, i: usize, until: DateTime<Utc>) -> crate::modes::weather::Params {
        let info = &SATS[i];
        let f = self.freqs.get(info.name).copied().unwrap_or(info.freqs_mhz[0]);
        crate::modes::weather::Params {
            sat_index: i, freq_hz: f * 1e6, baud: if self.baud80 { 80_000 } else { 72_000 }, oqpsk: self.oqpsk,
            record: true, auto_decode: self.auto_decode, until: Some(until),
        }
    }

    pub fn set(&mut self, name: &str, on: bool) {
        self.sats.retain(|s| norm(s) != norm(name));
        if on { self.sats.push(name.to_string()); }
    }

    /// The names this arms.
    pub fn names(&self) -> Vec<String> {
        if self.all { SATS.iter().map(|s| s.name.to_string()).collect() } else { self.sats.clone() }
    }

    /// The armed passes from `from` on, earliest first, overlaps resolved in favour of the
    /// higher pass (same rule as the overnight scheduler).
    pub fn passes(&self, passes: &[Pass], from: DateTime<Utc>) -> Vec<Pass> {
        let sc = crate::sched::SchedConfig { sats: self.names(), min_el: self.min_el, lead_s: LEAD_S, ..Default::default() };
        crate::sched::chosen_passes(passes, &sc, from, from + Duration::hours(36))
    }

    /// One line for the tray and the Satellites page.
    pub fn describe(&self) -> String {
        let what = if self.all { "all satellites".to_string() } else { self.sats.join(", ") };
        let max = if self.max_passes > 0 { format!(", stops after {} pass(es)", self.max_passes) } else { String::new() };
        format!("{what} (≥{:.0}°{max})", self.min_el)
    }
}

/// What the engine keeps while armed (not saved).
#[derive(Default, Debug)]
pub struct ArmRun {
    /// the pass being recorded now
    pub current: Option<Pass>,
    /// passes already started, so a capture that ends early is not restarted in a loop
    pub started: HashSet<(String, i64)>,
    /// passes recorded since the app started (counts towards `max_passes`)
    pub done: u32,
}

impl ArmRun {
    pub fn key(p: &Pass) -> (String, i64) { (p.sat.clone(), p.aos.timestamp()) }

    /// The pass to start now, if any (not already started, AOS within the lead time).
    pub fn due(&self, cfg: &ArmConfig, passes: &[Pass], now: DateTime<Utc>) -> Option<Pass> {
        cfg.passes(passes, now)
            .into_iter()
            .filter(|p| !self.started.contains(&Self::key(p)))
            .find(|p| now >= p.aos - Duration::seconds(LEAD_S) && now < p.los)
    }

    /// The next armed pass that will be recorded.
    pub fn next(&self, cfg: &ArmConfig, passes: &[Pass], now: DateTime<Utc>) -> Option<Pass> {
        if let Some(c) = &self.current { return Some(c.clone()); }
        cfg.passes(passes, now).into_iter().find(|p| !self.started.contains(&Self::key(p)))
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
    fn several_satellites_stay_armed_together() {
        // the bug: arming ISS after METEOR-M2 4 replaced it, so only ISS passes were recorded
        let mut c = ArmConfig::default();
        c.set("METEOR-M2 4", true);
        c.set("ISS", true);
        assert!(c.is_armed("METEOR-M2 4") && c.is_armed("iss"));
        let passes = vec![pass("METEOR-M2 4", 30, 14, 50.0), pass("ISS", 100, 10, 40.0), pass("SO-50", 150, 10, 60.0)];
        let v: Vec<String> = c.passes(&passes, t(0)).into_iter().map(|p| p.sat).collect();
        assert_eq!(v, ["METEOR-M2 4", "ISS"]);
        c.set("ISS", false);
        assert!(!c.is_armed("ISS") && c.is_armed("METEOR-M2 4"));
    }

    #[test]
    fn arm_all_takes_every_satellite_but_respects_elevation() {
        let c = ArmConfig { all: true, min_el: 20.0, ..Default::default() };
        let passes = vec![pass("METEOR-M2 3", 30, 14, 15.0), pass("ISS", 100, 10, 40.0), pass("SO-50", 150, 10, 60.0)];
        let v: Vec<String> = c.passes(&passes, t(0)).into_iter().map(|p| p.sat).collect();
        assert_eq!(v, ["ISS", "SO-50"]);
    }

    #[test]
    fn due_starts_at_the_lead_time_and_never_twice() {
        let c = ArmConfig { sats: vec!["ISS".into()], ..Default::default() };
        let passes = vec![pass("ISS", 10, 10, 40.0), pass("ISS", 100, 10, 40.0)];
        let mut run = ArmRun::default();
        assert!(run.due(&c, &passes, t(9)).is_none());
        let p = run.due(&c, &passes, t(10) - Duration::seconds(10)).unwrap();
        run.started.insert(ArmRun::key(&p));
        assert!(run.due(&c, &passes, t(12)).is_none(), "a capture that ended early is not restarted");
        assert_eq!(run.next(&c, &passes, t(12)).unwrap().aos, t(100));
    }

    #[test]
    fn saved_and_loaded() {
        let dir = crate::modes::testutil::temp_dir("arm");
        let c = ArmConfig { sats: vec!["SO-50".into()], all: true, max_passes: 3, ..Default::default() };
        c.save(&dir);
        assert_eq!(ArmConfig::load(&dir), c);
    }

    /// End to end on the simulator: two armed satellites, a pass of each, "stop after 2".
    #[test]
    fn engine_records_both_armed_satellites_then_disarms() {
        use crate::state::ModeKind;
        let dir = crate::modes::testutil::temp_dir("armeng");
        let cfg = crate::config::Config { simulate: true, data_dir: dir.clone(), ..Default::default() };
        let mut eng = crate::engine::Engine::new(cfg);
        let t0 = std::time::Instant::now();
        while eng.orbit.lock().loading && t0.elapsed().as_secs() < 20 { std::thread::sleep(std::time::Duration::from_millis(50)); }
        let now = Utc::now();
        let mk = |sat: &str, norad, aos: i64, los: i64| Pass { sat: sat.into(), norad, aos: now + Duration::seconds(aos), los: now + Duration::seconds(los), tca: now, max_el: 60.0, aos_az: 0.0, los_az: 180.0 };
        {
            let mut o = eng.orbit.lock();
            o.passes = vec![mk("SO-50", 27607, -60, 3), mk("ISS", 25544, 25, 45)];
            o.computed_at = Some(std::time::Instant::now());
        }
        eng.arm = ArmConfig { sats: vec!["SO-50".into(), "ISS".into()], max_passes: 2, ..Default::default() };
        let mut seen = vec![];
        while t0.elapsed().as_secs() < 120 && eng.arm.any() {
            eng.tick();
            if let Some(p) = &eng.arm_run.current { if seen.last() != Some(&p.sat) { seen.push(p.sat.clone()); } }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(seen, ["SO-50", "ISS"], "after {:?}", t0.elapsed());
        assert!(!eng.arm.any(), "disarmed after 2 passes");
        assert!(eng.active_kind() != Some(ModeKind::Weather));
        let files: Vec<String> = std::fs::read_dir(dir.join("satellites")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert!(files.iter().any(|f| f.contains("SO-50")) && files.iter().any(|f| f.contains("ISS")), "{files:?}");
    }
}
