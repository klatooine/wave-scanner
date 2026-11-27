//! Offline aircraft database (registration / type / model by ICAO address).
//! Source: wiedehopf/tar1090-db `aircraft.csv.gz` (~9 MB, ~650k airframes), stored in the data dir.
use parking_lot::Mutex;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const URL: &str = "https://raw.githubusercontent.com/wiedehopf/tar1090-db/csv/aircraft.csv.gz";

#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub registration: String,
    pub icao_type: String,
    pub model: String,
    pub military: bool,
}

pub struct AircraftDb {
    text: String,
    /// (icao, byte offset of the line)
    idx: Vec<(u32, u32)>,
    pub built: Option<std::time::SystemTime>,
}

impl AircraftDb {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("aircraft.csv.gz")
    }

    pub fn load(file: &Path) -> anyhow::Result<Self> {
        let raw = std::fs::read(file)?;
        let mut text = String::new();
        flate2::read::GzDecoder::new(&raw[..]).read_to_string(&mut text)?;
        let mut idx = Vec::with_capacity(700_000);
        let mut off = 0usize;
        for line in text.split_inclusive('\n') {
            if let Some(h) = line.get(..6) {
                if let Ok(icao) = u32::from_str_radix(h, 16) {
                    idx.push((icao, off as u32));
                }
            }
            off += line.len();
        }
        idx.sort_unstable_by_key(|e| e.0);
        let built = std::fs::metadata(file).and_then(|m| m.modified()).ok();
        Ok(Self { text, idx, built })
    }

    pub fn len(&self) -> usize {
        self.idx.len()
    }

    pub fn get(&self, icao: u32) -> Option<Entry> {
        let i = self.idx.binary_search_by_key(&icao, |e| e.0).ok()?;
        let off = self.idx[i].1 as usize;
        let line = self.text[off..].lines().next()?;
        // icao;registration;type;flags;description;year;owner;
        let f: Vec<&str> = line.split(';').collect();
        let e = Entry {
            registration: f.get(1).unwrap_or(&"").to_string(),
            icao_type: f.get(2).unwrap_or(&"").to_string(),
            military: f.get(3).map(|x| x.starts_with('1')).unwrap_or(false),
            model: f.get(4).unwrap_or(&"").to_string(),
        };
        if e.registration.is_empty() && e.model.is_empty() { None } else { Some(e) }
    }
}

/// Shared handle: loaded in the background at startup, replaceable after a download.
#[derive(Clone, Default)]
pub struct DbHandle {
    pub db: Arc<Mutex<Option<Arc<AircraftDb>>>>,
    pub status: Arc<Mutex<String>>,
}

impl DbHandle {
    pub fn start(data_dir: PathBuf) -> Self {
        let h = Self::default();
        h.load_in_background(data_dir);
        h
    }

    fn load_in_background(&self, data_dir: PathBuf) {
        let h = self.clone();
        std::thread::spawn(move || {
            let f = AircraftDb::path(&data_dir);
            if !f.exists() {
                *h.status.lock() = "not downloaded".into();
                return;
            }
            match AircraftDb::load(&f) {
                Ok(db) => {
                    crate::okay!("acdb", "offline aircraft database: {} airframes", db.len());
                    *h.status.lock() = format!("{} airframes", db.len());
                    *h.db.lock() = Some(Arc::new(db));
                }
                Err(e) => *h.status.lock() = format!("unreadable: {e}"),
            }
        });
    }

    pub fn get(&self, icao: u32) -> Option<Entry> {
        self.db.lock().as_ref()?.get(icao)
    }

    pub fn download(&self, data_dir: PathBuf) {
        let h = self.clone();
        *h.status.lock() = "downloading…".into();
        std::thread::spawn(move || {
            let r = (|| -> anyhow::Result<usize> {
                let mut resp = ureq::get(URL).call()?;
                let mut v = Vec::new();
                resp.body_mut().with_config().limit(200 << 20).reader().read_to_end(&mut v)?;
                let tmp = data_dir.join("aircraft.csv.gz.part");
                std::fs::write(&tmp, &v)?;
                std::fs::rename(&tmp, AircraftDb::path(&data_dir))?;
                Ok(v.len())
            })();
            match r {
                Ok(n) => {
                    crate::okay!("acdb", "aircraft database downloaded ({:.1} MB)", n as f64 / 1e6);
                    h.load_in_background(data_dir);
                }
                Err(e) => {
                    crate::error!("acdb", "aircraft database download failed: {e}");
                    *h.status.lock() = format!("download failed: {e}");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lookup() {
        let csv = "000001;;;10;;;Miscode - VARIOUS;\n34368C;EC-LJX;CRJX;00;BOMBARDIER Regional Jet CRJ-1000;;;\n02012C;CN-RGV;B738;00;BOEING 737-800;;;\n";
        let dir = std::env::temp_dir().join("acdb_test");
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("aircraft.csv.gz");
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, csv.as_bytes()).unwrap();
        std::fs::write(&f, gz.finish().unwrap()).unwrap();
        let db = AircraftDb::load(&f).unwrap();
        let e = db.get(0x34368c).unwrap();
        assert_eq!(e.registration, "EC-LJX");
        assert_eq!(e.icao_type, "CRJX");
        assert!(db.get(0x000001).is_none());
        assert_eq!(db.get(0x02012c).unwrap().model, "BOEING 737-800");
    }
}
