//! Which air-traffic-control frequency is an aircraft most likely talking to? Used by the
//! ADS-B page: select a plane → "Hear its controller" tunes the radio (AM) there.
//!
//! The table is a starting point for Madrid and is written to `<data dir>/atc.json` the first
//! time it is used, so it can be corrected by hand (frequencies change; check ENAIRE's AIP).
//! Frequencies where the app has actually recorded calls rank first within a role.
use crate::state::Aircraft;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash, PartialOrd, Ord)]
pub enum Role {
    Ground,
    Tower,
    Approach,
    Area,
    Emergency,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self { Role::Ground => "ground", Role::Tower => "tower", Role::Approach => "approach", Role::Area => "area control", Role::Emergency => "emergency" }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AtcFreq {
    pub mhz: f64,
    pub name: String,
    pub role: Role,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AtcTable {
    /// the main airport (lat, lon), name
    pub airport: (f64, f64),
    pub airport_name: String,
    pub freqs: Vec<AtcFreq>,
}

impl Default for AtcTable {
    fn default() -> Self {
        let f = |mhz, name: &str, role| AtcFreq { mhz, name: name.into(), role };
        Self {
            airport: (40.4936, -3.5668),
            airport_name: "Madrid-Barajas (LEMD)".into(),
            freqs: vec![
                f(121.700, "Barajas Ground", Role::Ground),
                f(121.850, "Barajas Ground (2)", Role::Ground),
                f(118.150, "Barajas Tower", Role::Tower),
                f(118.680, "Barajas Tower (2)", Role::Tower),
                f(127.500, "Madrid Approach", Role::Approach),
                f(127.100, "Madrid Approach (2)", Role::Approach),
                f(119.625, "Madrid Approach (3)", Role::Approach),
                f(132.000, "Madrid Control", Role::Area),
                f(134.950, "Madrid Control (2)", Role::Area),
                f(128.690, "Madrid Control (3)", Role::Area),
                f(121.500, "Guard (emergency)", Role::Emergency),
            ],
        }
    }
}

impl AtcTable {
    pub fn path(data_dir: &Path) -> std::path::PathBuf { data_dir.join("atc.json") }

    /// Load `atc.json`, writing the default table there first if it doesn't exist.
    pub fn load(data_dir: &Path) -> Self {
        let p = Self::path(data_dir);
        if let Some(t) = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str(&s).ok()) { return t; }
        let t = Self::default();
        if !p.exists() {
            if let Ok(j) = serde_json::to_string_pretty(&t) { let _ = std::fs::write(&p, j); }
        }
        t
    }
}

#[derive(Clone, Debug)]
pub struct Pick {
    pub freq: AtcFreq,
    /// calls recorded on this frequency (last 7 days)
    pub heard: u32,
    pub why: String,
}

fn km(a: (f64, f64), b: (f64, f64)) -> f64 { crate::modes::adsb::dist_bearing(a.0, a.1, b.0, b.1).0 }

/// The role an aircraft is most likely on, and why.
pub fn role_for(a: &Aircraft, t: &AtcTable) -> (Role, String) {
    let d = match (a.lat, a.lon) { (Some(la), Some(lo)) => Some(km((la, lo), t.airport)), _ => None };
    let alt = a.alt_ft;
    let vs = a.vrate.unwrap_or(0);
    let near = |k: f64| d.map(|x| x < k).unwrap_or(false);
    let ds = d.map(|x| format!("{x:.0} km from {}", t.airport_name)).unwrap_or_else(|| "no position".into());
    if matches!(a.squawk, Some(7500 | 7600 | 7700)) { return (Role::Emergency, format!("squawking {:04}", a.squawk.unwrap())); }
    let ground_speed = a.gs_kt.unwrap_or(0.0);
    if near(6.0) && (alt.map(|x| x < 2_500).unwrap_or(true)) && ground_speed < 60.0 {
        return (Role::Ground, format!("on the ground / taxiing, {ds}"));
    }
    match alt {
        Some(h) if h < 5_000 && near(25.0) => (Role::Tower, format!("{h} ft, {}, {ds}", if vs < -300 { "landing" } else if vs > 300 { "just took off" } else { "near the runway" })),
        Some(h) if h < 19_500 && near(90.0) => (Role::Approach, format!("{h} ft {}, {ds}", if vs < -300 { "descending" } else if vs > 300 { "climbing" } else { "level" })),
        Some(h) => (Role::Area, format!("FL{:03} en route, {ds}", h / 100)),
        None => (Role::Area, format!("altitude unknown, {ds}")),
    }
}

/// Candidate frequencies, best first: the likely role (frequencies with recorded calls
/// first), then the neighbouring roles as fallbacks.
pub fn pick(a: &Aircraft, t: &AtcTable, heard: &HashMap<u64, u32>) -> Vec<Pick> {
    let (role, why) = role_for(a, t);
    let order: &[Role] = match role {
        Role::Ground => &[Role::Ground, Role::Tower],
        Role::Tower => &[Role::Tower, Role::Approach, Role::Ground],
        Role::Approach => &[Role::Approach, Role::Tower, Role::Area],
        Role::Area => &[Role::Area, Role::Approach],
        Role::Emergency => &[Role::Emergency, Role::Approach, Role::Area],
    };
    let mut out = vec![];
    for (k, r) in order.iter().enumerate() {
        let mut v: Vec<Pick> = t.freqs.iter().filter(|f| f.role == *r).map(|f| Pick {
            freq: f.clone(),
            heard: heard_near(heard, f.mhz),
            why: if k == 0 { why.clone() } else { format!("fallback: {}", r.name()) },
        }).collect();
        v.sort_by(|a, b| b.heard.cmp(&a.heard));
        out.extend(v);
    }
    out
}

/// `heard` is keyed by frequency in kHz. Calls recorded within ±3 kHz of `mhz` (the scanner's 8.33 kHz grid writes 128.6917 for 128.690).
fn heard_near(heard: &HashMap<u64, u32>, mhz: f64) -> u32 {
    heard.iter().filter(|(k, _)| ((**k as f64) - mhz * 1e3).abs() <= 3.0).map(|(_, n)| *n).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(lat: f64, lon: f64, alt: Option<i32>, vs: i32, gs: f32) -> Aircraft {
        Aircraft { lat: Some(lat), lon: Some(lon), alt_ft: alt, vrate: Some(vs), gs_kt: Some(gs), ..Default::default() }
    }

    #[test]
    fn picks_the_controller_by_phase_of_flight() {
        let t = AtcTable::default();
        let h = HashMap::new();
        assert_eq!(role_for(&plane(40.495, -3.567, Some(2_000), 0, 15.0), &t).0, Role::Ground);
        assert_eq!(role_for(&plane(40.40, -3.60, Some(3_000), -800, 150.0), &t).0, Role::Tower);
        assert_eq!(role_for(&plane(40.10, -3.90, Some(11_000), -1_200, 260.0), &t).0, Role::Approach);
        assert_eq!(role_for(&plane(41.5, -2.0, Some(37_000), 0, 450.0), &t).0, Role::Area);
        let mut sq = plane(41.5, -2.0, Some(37_000), 0, 450.0);
        sq.squawk = Some(7700);
        assert_eq!(pick(&sq, &t, &h)[0].freq.mhz, 121.5);
    }

    #[test]
    fn frequencies_with_recorded_calls_rank_first() {
        let t = AtcTable::default();
        let mut h = HashMap::new();
        h.insert(134_950, 5); // keys: kHz
        let p = pick(&plane(41.5, -2.0, Some(37_000), 0, 450.0), &t, &h);
        assert_eq!(p[0].freq.mhz, 134.95);
        assert_eq!(p[0].heard, 5);
        assert!(p.iter().all(|x| matches!(x.freq.role, Role::Area | Role::Approach)));
    }

    #[test]
    fn table_is_written_once_and_read_back() {
        let dir = crate::modes::testutil::temp_dir("atc");
        let t = AtcTable::load(&dir);
        assert!(AtcTable::path(&dir).exists());
        assert_eq!(AtcTable::load(&dir).freqs, t.freqs);
    }
}
