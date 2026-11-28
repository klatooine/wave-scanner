//! Decoded messages (ACARS, POCSAG, AIS, APRS, DMR) kept on disk, one JSON line per message in
//! `<data dir>/decoded/<date>.jsonl`, so they survive restarts and other pages can use them
//! (the ADS-B map shows each aircraft's ACARS messages, even when they were heard earlier:
//! there is one dongle, so ACARS and ADS-B can't run at the same moment).
use crate::decoders::Decoded;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LogMsg {
    pub time: DateTime<Utc>,
    pub freq: f64,
    pub proto: String,
    pub from: String,
    pub summary: String,
    pub fields: Vec<(String, String)>,
    pub pos: Option<(f64, f64)>,
}

impl LogMsg {
    pub fn field(&self, k: &str) -> Option<&str> {
        self.fields.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
    }
}

fn dir(store: &Path) -> PathBuf { store.join("decoded") }

pub fn append(store: &Path, time: DateTime<Utc>, freq: f64, d: &Decoded) {
    let m = LogMsg { time, freq, proto: d.proto.to_string(), from: d.from.clone(), summary: d.summary.clone(), fields: d.fields.clone(), pos: d.pos };
    let d = dir(store);
    let _ = std::fs::create_dir_all(&d);
    let p = d.join(format!("{}.jsonl", time.with_timezone(&chrono::Local).format("%Y-%m-%d")));
    if let (Ok(mut f), Ok(j)) = (std::fs::OpenOptions::new().create(true).append(true).open(&p), serde_json::to_string(&m)) {
        let _ = writeln!(f, "{j}");
    }
}

/// Messages of `proto` (or all, with "") from the last `hours`, oldest first.
pub fn recent(store: &Path, proto: &str, hours: i64) -> Vec<LogMsg> {
    let since = Utc::now() - chrono::Duration::hours(hours);
    let mut out = vec![];
    let days = (hours / 24 + 2).max(2);
    for k in (0..days).rev() {
        let day = (chrono::Local::now() - chrono::Duration::days(k)).format("%Y-%m-%d").to_string();
        let Ok(f) = std::fs::File::open(dir(store).join(format!("{day}.jsonl"))) else { continue };
        for l in std::io::BufReader::new(f).lines().map_while(Result::ok) {
            if let Ok(m) = serde_json::from_str::<LogMsg>(&l) {
                if m.time >= since && (proto.is_empty() || m.proto == proto) { out.push(m); }
            }
        }
    }
    out
}

/// "EC-MLD", ".EC-MLD", "ecmld" → "ECMLD"
pub fn norm_reg(r: &str) -> String {
    r.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase()
}

/// ICAO airline designator (as in ADS-B callsigns) → IATA code (as in ACARS flight ids).
const AIRLINES: &[(&str, &str)] = &[
    ("IBE", "IB"), ("IBS", "I2"), ("ANE", "YW"), ("AEA", "UX"), ("VLG", "VY"), ("IBB", "NT"), ("BTI", "BT"), ("PVG", "P6"),
    ("RYR", "FR"), ("EZY", "U2"), ("EJU", "EC"), ("EZS", "DS"), ("WZZ", "W6"), ("TVF", "TO"), ("TRA", "HV"), ("NAX", "DY"), ("NOZ", "DY"),
    ("AFR", "AF"), ("KLM", "KL"), ("DLH", "LH"), ("BAW", "BA"), ("SWR", "LX"), ("AUA", "OS"), ("TAP", "TP"), ("ITY", "AZ"),
    ("SAS", "SK"), ("FIN", "AY"), ("BEL", "SN"), ("LOT", "LO"), ("EIN", "EI"), ("VKG", "DK"), ("CFG", "DE"), ("EWG", "EW"), ("TUI", "X3"), ("TOM", "BY"),
    ("UAE", "EK"), ("QTR", "QR"), ("ETD", "EY"), ("THY", "TK"), ("RAM", "AT"), ("MSR", "MS"), ("SVA", "SV"), ("ELY", "LY"),
    ("AAL", "AA"), ("DAL", "DL"), ("UAL", "UA"), ("ACA", "AC"), ("AMX", "AM"), ("AVA", "AV"), ("LAN", "LA"), ("TAM", "JJ"), ("ARG", "AR"), ("CMP", "CM"), ("AEU", "UX"),
    ("CCA", "CA"), ("CES", "MU"), ("CSN", "CZ"), ("CPA", "CX"), ("JAL", "JL"), ("ANA", "NH"), ("KAL", "KE"), ("SIA", "SQ"),
    ("FDX", "FX"), ("UPS", "5X"), ("DHK", "D0"), ("BCS", "QY"), ("GEC", "LH"), ("CLX", "CV"), ("SWT", "WT"),
];

/// ADS-B callsign "IBE03456" → ACARS-style flight "IB3456" (airline IATA + number without zeros).
pub fn callsign_to_flight(cs: &str) -> Option<String> {
    let cs = cs.trim().to_uppercase();
    if cs.len() < 4 || !cs[..3].chars().all(|c| c.is_ascii_alphabetic()) { return None; }
    let iata = AIRLINES.iter().find(|(i, _)| *i == &cs[..3])?.1;
    Some(norm_flight(&format!("{iata}{}", &cs[3..])))
}

/// "IB03456" / "IB 3456" → "IB3456"
pub fn norm_flight(f: &str) -> String {
    let f: String = f.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    if f.len() < 3 { return f; }
    let (a, n) = f.split_at(2);
    let n = n.trim_start_matches('0');
    format!("{a}{}", if n.is_empty() { "0" } else { n })
}

/// ACARS messages indexed by registration and by flight, for the ADS-B page.
#[derive(Default)]
pub struct AcarsIndex {
    pub loaded: Option<std::time::Instant>,
    pub by_reg: std::collections::HashMap<String, Vec<LogMsg>>,
    pub by_flight: std::collections::HashMap<String, Vec<LogMsg>>,
    pub total: usize,
}

impl AcarsIndex {
    pub fn build(msgs: Vec<LogMsg>) -> Self {
        let mut ix = Self { loaded: Some(std::time::Instant::now()), total: msgs.len(), ..Default::default() };
        for m in msgs {
            if let Some(r) = m.field("registration") { ix.by_reg.entry(norm_reg(r)).or_default().push(m.clone()); }
            if let Some(f) = m.field("flight") { ix.by_flight.entry(norm_flight(f)).or_default().push(m.clone()); }
        }
        ix
    }

    /// Reload from disk at most every `secs`.
    pub fn refresh(&mut self, store: &Path, secs: u64) {
        if self.loaded.map(|t| t.elapsed().as_secs() < secs).unwrap_or(false) { return; }
        *self = Self::build(recent(store, "ACARS", 24));
    }

    /// Messages of an aircraft (registration from the offline database, callsign from ADS-B), newest first.
    pub fn for_aircraft(&self, reg: Option<&str>, callsign: &str) -> Vec<&LogMsg> {
        let mut v: Vec<&LogMsg> = vec![];
        if let Some(r) = reg.map(norm_reg).filter(|r| !r.is_empty()) {
            if let Some(x) = self.by_reg.get(&r) { v.extend(x); }
            // private aircraft use their registration as callsign: ECODU
        }
        if let Some(x) = self.by_reg.get(&norm_reg(callsign)).filter(|_| !callsign.trim().is_empty()) { v.extend(x); }
        if let Some(f) = callsign_to_flight(callsign) {
            if let Some(x) = self.by_flight.get(&f) { v.extend(x); }
        }
        v.sort_by(|a, b| b.time.cmp(&a.time));
        v.dedup_by(|a, b| a.time == b.time && a.summary == b.summary);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_callsigns_to_acars_flights() {
        assert_eq!(callsign_to_flight("IBE03456").as_deref(), Some("IB3456"));
        assert_eq!(callsign_to_flight("VLG12AB").as_deref(), Some("VY12AB"));
        assert_eq!(callsign_to_flight("ECODU"), None);
        assert_eq!(norm_flight("IB0345"), "IB345");
        assert_eq!(norm_reg(".EC-MLD"), "ECMLD");
    }

    #[test]
    fn stores_and_finds_acars_by_registration_and_flight() {
        let dir = crate::modes::testutil::temp_dir("msglog");
        let mut d = Decoded { proto: "ACARS", from: "EC-MLD".into(), summary: "AIB3456 position report".into(), ..Default::default() };
        d.field("registration", "EC-MLD");
        d.field("flight", "IB3456");
        append(&dir, Utc::now(), 131.725e6, &d);
        let mut p = Decoded { proto: "POCSAG", from: "1234567".into(), summary: "TEST".into(), ..Default::default() };
        p.field("text", "TEST");
        append(&dir, Utc::now(), 466.0e6, &p);
        assert_eq!(recent(&dir, "", 24).len(), 2);
        let ix = AcarsIndex::build(recent(&dir, "ACARS", 24));
        assert_eq!(ix.total, 1);
        assert_eq!(ix.for_aircraft(Some("EC-MLD"), "IBE3456").len(), 1, "same message by reg and flight counts once");
        assert_eq!(ix.for_aircraft(None, "IBE03456").len(), 1);
        assert_eq!(ix.for_aircraft(Some("EC-XXX"), "RYR1").len(), 0);
    }
}
