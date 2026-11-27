//! Human explanations for ADS-B data (callsigns, categories, squawks) and online aircraft /
//! route lookup via the free adsbdb.com API (cached on disk).
use eframe::egui::ColorImage;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// ICAO airline designators commonly seen over Spain / Europe.
const AIRLINES: &[(&str, &str)] = &[
    ("IBE", "Iberia"), ("IBS", "Iberia Express"), ("ANE", "Air Nostrum (Iberia Regional)"), ("AEA", "Air Europa"),
    ("VLG", "Vueling"), ("VOE", "Volotea"), ("IBB", "Binter Canarias"), ("EVE", "Evelop"), ("WFL", "World2Fly"),
    ("SWT", "Swiftair"), ("RYR", "Ryanair"), ("RUK", "Ryanair UK"), ("MAY", "Malta Air (Ryanair)"), ("LDM", "Lauda Europe (Ryanair)"),
    ("EZY", "easyJet"), ("EJU", "easyJet Europe"), ("EZS", "easyJet Switzerland"), ("TVF", "Transavia France"),
    ("TRA", "Transavia"), ("AFR", "Air France"), ("KLM", "KLM"), ("DLH", "Lufthansa"), ("EWG", "Eurowings"),
    ("CFG", "Condor"), ("BAW", "British Airways"), ("SHT", "British Airways Shuttle"), ("VIR", "Virgin Atlantic"),
    ("EIN", "Aer Lingus"), ("SWR", "Swiss"), ("AUA", "Austrian"), ("BEL", "Brussels Airlines"), ("TAP", "TAP Air Portugal"),
    ("ITY", "ITA Airways"), ("SAS", "SAS Scandinavian"), ("FIN", "Finnair"), ("NOZ", "Norwegian"), ("NSZ", "Norwegian Air Sweden"),
    ("NAX", "Norwegian"), ("WZZ", "Wizz Air"), ("WMT", "Wizz Air Malta"), ("WUK", "Wizz Air UK"), ("EXS", "Jet2"),
    ("TOM", "TUI Airways"), ("TUI", "TUIfly"), ("JAF", "TUI fly Belgium"), ("AEE", "Aegean"), ("LOT", "LOT Polish"),
    ("BTI", "airBaltic"), ("ICE", "Icelandair"), ("THY", "Turkish Airlines"), ("PGT", "Pegasus"), ("UAE", "Emirates"),
    ("QTR", "Qatar Airways"), ("ETD", "Etihad"), ("SVA", "Saudia"), ("RAM", "Royal Air Maroc"), ("MSR", "EgyptAir"),
    ("ELY", "El Al"), ("AAL", "American Airlines"), ("DAL", "Delta"), ("UAL", "United"), ("ACA", "Air Canada"),
    ("AMX", "Aeroméxico"), ("ARG", "Aerolíneas Argentinas"), ("AVA", "Avianca"), ("LAN", "LATAM"), ("TAM", "LATAM Brasil"),
    ("CMP", "Copa Airlines"), ("CCA", "Air China"), ("CES", "China Eastern"), ("CSN", "China Southern"), ("KAL", "Korean Air"),
    ("FDX", "FedEx"), ("UPS", "UPS"), ("DHK", "DHL Air"), ("BCS", "DHL (EAT Leipzig)"), ("GTI", "Atlas Air"),
    ("CLX", "Cargolux"), ("NJE", "NetJets Europe"), ("VJT", "VistaJet"), ("AME", "Spanish Air Force"), ("SAF", "Spanish Air Force (SAR)"),
];

/// ICAO nationality marks used as callsigns by private / general-aviation aircraft.
const REG_PREFIXES: &[(&str, &str)] = &[
    ("EC", "Spain"), ("CS", "Portugal"), ("OO", "Belgium"), ("PH", "Netherlands"), ("HB", "Switzerland"), ("OE", "Austria"),
    ("SE", "Sweden"), ("LN", "Norway"), ("OY", "Denmark"), ("OH", "Finland"), ("EI", "Ireland"), ("SP", "Poland"),
    ("OK", "Czechia"), ("HA", "Hungary"), ("9H", "Malta"), ("TC", "Turkey"), ("SX", "Greece"), ("YR", "Romania"),
    ("LZ", "Bulgaria"), ("9A", "Croatia"), ("S5", "Slovenia"), ("LX", "Luxembourg"), ("CN", "Morocco"), ("A6", "UAE"),
    ("A7", "Qatar"), ("4X", "Israel"), ("VH", "Australia"), ("F", "France"), ("D", "Germany"), ("G", "United Kingdom"),
    ("I", "Italy"), ("N", "USA"), ("C", "Canada"), ("M", "Isle of Man"),
];

pub fn airline(code: &str) -> Option<&'static str> {
    AIRLINES.iter().find(|a| a.0 == code).map(|a| a.1)
}

/// Explain what a callsign means.
pub fn explain_callsign(cs: &str) -> String {
    let cs = cs.trim();
    let b = cs.as_bytes();
    if b.len() >= 4 && b[..3].iter().all(|c| c.is_ascii_uppercase()) && b[3].is_ascii_digit() {
        let code = &cs[..3];
        let flight = &cs[3..];
        return match airline(code) {
            Some(n) => format!("{n} flight {flight} (airline code {code})"),
            None => format!("airline code {code}, flight {flight}"),
        };
    }
    for (p, country) in REG_PREFIXES {
        if cs.starts_with(p) && cs.len() > p.len() && cs[p.len()..].chars().all(|c| c.is_ascii_alphanumeric()) && !cs[p.len()..].chars().all(|c| c.is_ascii_digit()) {
            return format!("registration {}-{} — private/general aviation, {country}", p, &cs[p.len()..]);
        }
    }
    "non-standard callsign (military, police, test or private)".into()
}

pub fn category_name(tc: u8, cat: u8) -> &'static str {
    match (tc, cat) {
        (4, 1) => "light (<7 t)",
        (4, 2) => "small (7–34 t)",
        (4, 3) => "large (34–136 t)",
        (4, 4) => "large, high vortex (B757)",
        (4, 5) => "heavy (>136 t)",
        (4, 6) => "high performance / fast",
        (4, 7) => "rotorcraft (helicopter)",
        (3, 1) => "glider / sailplane",
        (3, 2) => "balloon / airship",
        (3, 3) => "parachutist",
        (3, 4) => "ultralight",
        (3, 6) => "drone (UAV)",
        (3, 7) => "space vehicle",
        (2, 1) => "airport emergency vehicle",
        (2, 3) => "airport service vehicle",
        (2, 4..=7) => "ground obstacle",
        _ => "not reported",
    }
}

pub fn squawk_meaning(sq: u16) -> Option<&'static str> {
    Some(match sq {
        7500 => "HIJACK (unlawful interference)",
        7600 => "radio failure",
        7700 => "general EMERGENCY",
        7000 => "VFR, no ATC code (Europe)",
        2000 => "entering controlled airspace, no code yet",
        1200 => "VFR (Americas)",
        7400 => "drone lost link",
        _ => return None,
    })
}

// ------------------------------------------------------------------ online lookup

#[derive(Clone, Debug, Default)]
pub struct Airport {
    pub icao: String,
    pub iata: String,
    pub name: String,
    pub city: String,
    pub country: String,
}

impl Airport {
    pub fn short(&self) -> String {
        let code = if self.iata.is_empty() { &self.icao } else { &self.iata };
        format!("{} {}", code, if self.city.is_empty() { &self.name } else { &self.city })
    }
}

#[derive(Clone, Debug, Default)]
pub struct AircraftInfo {
    pub registration: Option<String>,
    pub model: Option<String>,
    pub icao_type: Option<String>,
    pub manufacturer: Option<String>,
    pub owner: Option<String>,
    pub owner_country: Option<String>,
    pub photo_url: Option<String>,
    pub airline: Option<String>,
    pub origin: Option<Airport>,
    pub destination: Option<Airport>,
}

#[derive(Clone)]
pub enum Lookup {
    Pending,
    Done(Arc<AircraftInfo>),
    Unknown,
    Failed(String, std::time::Instant),
}

pub struct Lookups {
    map: Arc<Mutex<HashMap<(u32, String), Lookup>>>,
    photos: Arc<Mutex<HashMap<String, Option<ColorImage>>>>,
    tx: crossbeam_channel::Sender<Job>,
}

enum Job {
    Info(u32, String),
    Photo(String),
}

const UA: &str = concat!("wave-scanner/", env!("CARGO_PKG_VERSION"), " (RTL-SDR ADS-B receiver)");

fn get(url: &str) -> Result<Vec<u8>, (u16, String)> {
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(12))).build().into();
    match agent.get(url).header("User-Agent", UA).call() {
        Ok(mut r) => {
            let st = r.status().as_u16();
            let mut v = Vec::new();
            let _ = r.body_mut().as_reader().read_to_end(&mut v);
            if st == 200 { Ok(v) } else { Err((st, format!("HTTP {st}"))) }
        }
        Err(e) => Err((0, e.to_string())),
    }
}

fn airport(v: &serde_json::Value) -> Option<Airport> {
    if !v.is_object() { return None; }
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    Some(Airport { icao: s("icao_code"), iata: s("iata_code"), name: s("name"), city: s("municipality"), country: s("country_name") })
}

fn parse(body: &[u8]) -> Option<AircraftInfo> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let r = &v["response"];
    if !r.is_object() { return None; }
    let a = &r["aircraft"];
    let f = &r["flightroute"];
    let s = |x: &serde_json::Value, k: &str| x[k].as_str().map(|s| s.to_string()).filter(|s| !s.is_empty());
    Some(AircraftInfo {
        registration: s(a, "registration"),
        model: s(a, "type"),
        icao_type: s(a, "icao_type"),
        manufacturer: s(a, "manufacturer"),
        owner: s(a, "registered_owner"),
        owner_country: s(a, "registered_owner_country_name"),
        photo_url: s(a, "url_photo_thumbnail").or_else(|| s(a, "url_photo")),
        airline: s(&f["airline"], "name"),
        origin: airport(&f["origin"]),
        destination: airport(&f["destination"]),
    })
}

impl Lookups {
    pub fn new(cache: PathBuf) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let map: Arc<Mutex<HashMap<(u32, String), Lookup>>> = Arc::default();
        let photos: Arc<Mutex<HashMap<String, Option<ColorImage>>>> = Arc::default();
        let (m2, p2) = (map.clone(), photos.clone());
        let _ = std::fs::create_dir_all(&cache);
        std::thread::spawn(move || {
            for job in rx.iter() {
                match job {
                    Job::Info(icao, cs) => {
                        let file = cache.join(format!("{icao:06x}_{}.json", if cs.is_empty() { "-" } else { &cs }));
                        let fresh = std::fs::metadata(&file).and_then(|m| m.modified()).map(|t| t.elapsed().map(|e| e.as_secs() < 3 * 86_400).unwrap_or(false)).unwrap_or(false);
                        let res = if fresh {
                            Ok(std::fs::read(&file).unwrap_or_default())
                        } else {
                            let url = if cs.is_empty() {
                                format!("https://api.adsbdb.com/v0/aircraft/{icao:06X}")
                            } else {
                                format!("https://api.adsbdb.com/v0/aircraft/{icao:06X}?callsign={cs}")
                            };
                            let r = get(&url);
                            // unknown aircraft → try the route alone
                            let r = match r {
                                Err((404, _)) if !cs.is_empty() => get(&format!("https://api.adsbdb.com/v0/callsign/{cs}")),
                                x => x,
                            };
                            std::thread::sleep(Duration::from_millis(1100)); // be polite
                            match &r {
                                Ok(b) => { let _ = std::fs::write(&file, b); }
                                Err((404, _)) => { let _ = std::fs::write(&file, b"{\"response\":\"unknown\"}"); }
                                _ => {}
                            }
                            r
                        };
                        let state = match res {
                            Ok(b) => match parse(&b) {
                                Some(i) => {
                                    crate::data!("lookup", "{:06X} {}: {} {} {}", icao, cs,
                                        i.registration.clone().unwrap_or_default(), i.model.clone().unwrap_or_default(),
                                        match (&i.origin, &i.destination) { (Some(o), Some(d)) => format!("{} → {}", o.short(), d.short()), _ => String::new() });
                                    Lookup::Done(Arc::new(i))
                                }
                                None => Lookup::Unknown,
                            },
                            Err((404, _)) => Lookup::Unknown,
                            Err((_, e)) => {
                                static LAST: Mutex<String> = Mutex::new(String::new());
                                let mut l = LAST.lock();
                                if *l != e { crate::warn!("lookup", "adsbdb.com unreachable: {e} (retrying every minute)"); *l = e.clone(); }
                                Lookup::Failed(e, std::time::Instant::now())
                            }
                        };
                        m2.lock().insert((icao, cs), state);
                    }
                    Job::Photo(url) => {
                        let img = get(&url).ok().and_then(|b| image::load_from_memory(&b).ok()).map(|im| {
                            let im = im.thumbnail(480, 320).to_rgba8();
                            ColorImage::from_rgba_unmultiplied([im.width() as usize, im.height() as usize], im.as_raw())
                        });
                        p2.lock().insert(url, img);
                    }
                }
            }
        });
        Self { map, photos, tx }
    }

    /// Get (and request if needed) info for an aircraft.
    pub fn get(&self, icao: u32, callsign: &str) -> Lookup {
        let key = (icao, callsign.trim().to_string());
        let mut m = self.map.lock();
        if let Some(l) = m.get(&key) {
            match l {
                Lookup::Failed(_, at) if at.elapsed() > Duration::from_secs(60) => {}
                other => return other.clone(),
            }
        }
        m.insert(key.clone(), Lookup::Pending);
        let _ = self.tx.send(Job::Info(key.0, key.1));
        Lookup::Pending
    }

    pub fn photo(&self, url: &str) -> Option<ColorImage> {
        let mut p = self.photos.lock();
        match p.get(url) {
            Some(i) => i.clone(),
            None => {
                p.insert(url.to_string(), None);
                let _ = self.tx.send(Job::Photo(url.to_string()));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callsigns() {
        assert!(explain_callsign("TVF40EH").starts_with("Transavia France flight 40EH"));
        assert!(explain_callsign("ECODU").contains("EC-ODU"));
        assert!(explain_callsign("ECODU").contains("Spain"));
        assert!(explain_callsign("IBE6250").starts_with("Iberia flight 6250"));
        assert!(explain_callsign("FHBXA").contains("F-HBXA"));
    }
    #[test]
    fn parses_adsbdb() {
        let body = r#"{"response":{"aircraft":{"type":"A320 214","icao_type":"A320","manufacturer":"Airbus","mode_s":"39DD03","registration":"F-HTVA","registered_owner_country_name":"France","registered_owner":"Transavia France","url_photo_thumbnail":"https://x/y.jpg"},"flightroute":{"callsign":"TVF40EH","airline":{"name":"Transavia France","icao":"TVF"},"origin":{"iata_code":"ORY","icao_code":"LFPO","municipality":"Paris","name":"Paris Orly","country_name":"France"},"destination":{"iata_code":"AGP","icao_code":"LEMG","municipality":"Málaga","name":"Málaga Airport","country_name":"Spain"}}}}"#.as_bytes();
        let i = parse(body).unwrap();
        assert_eq!(i.registration.as_deref(), Some("F-HTVA"));
        assert_eq!(i.destination.unwrap().short(), "AGP Málaga");
    }
}
