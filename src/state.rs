//! State shared between the radio worker threads and the UI.
use num_complex::Complex32;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModeKind {
    Spectrum,
    Sweep,
    Adsb,
    Weather,
    Radio,
    Ism,
    Data,
    Tv,
}

impl ModeKind {
    pub fn name(self) -> &'static str {
        match self {
            ModeKind::Spectrum => "SPECTRUM",
            ModeKind::Sweep => "BAND SWEEP",
            ModeKind::Adsb => "ADS-B SKY",
            ModeKind::Weather => "METEOR SAT",
            ModeKind::Radio => "RADIO RX",
            ModeKind::Ism => "ISM SENSORS",
            ModeKind::Data => "DIGITAL DATA",
            ModeKind::Tv => "DVB-T TV",
        }
    }
    pub const ALL: [ModeKind; 8] = [
        ModeKind::Spectrum, ModeKind::Sweep, ModeKind::Adsb, ModeKind::Weather, ModeKind::Radio, ModeKind::Ism, ModeKind::Data, ModeKind::Tv,
    ];
}

#[derive(Clone, Debug)]
pub struct ActiveInfo {
    pub kind: ModeKind,
    pub started: Instant,
    pub center_hz: f64,
    pub sample_rate: f64,
    pub source: String,
    pub detail: String,
}

pub const WF_ROWS: usize = 300;

#[derive(Default)]
pub struct SpectrumView {
    pub row: Vec<f32>,
    pub center_hz: f64,
    pub span_hz: f64,
    pub waterfall: VecDeque<Vec<f32>>,
    pub rev: u64,
}

impl SpectrumView {
    pub fn push(&mut self, row: Vec<f32>, center: f64, span: f64) {
        if (center - self.center_hz).abs() > 1.0 || (span - self.span_hz).abs() > 1.0
            || self.waterfall.front().map(|r| r.len()) != Some(row.len())
        {
            self.waterfall.clear();
        }
        self.center_hz = center;
        self.span_hz = span;
        self.waterfall.push_front(row.clone());
        self.waterfall.truncate(WF_ROWS);
        self.row = row;
        self.rev += 1;
    }
    pub fn clear(&mut self) {
        self.row.clear();
        self.waterfall.clear();
        self.rev += 1;
    }
}

#[derive(Clone, Debug, Default)]
pub struct Aircraft {
    pub icao: u32,
    pub callsign: String,
    pub alt_ft: Option<i32>,
    pub gs_kt: Option<f32>,
    pub track: Option<f32>,
    pub vrate: Option<i32>,
    pub squawk: Option<u16>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub dist_km: Option<f64>,
    pub bearing: Option<f64>,
    pub msgs: u64,
    pub signal: f32,
    pub last_seen: Option<Instant>,
    pub last_seen_utc: Option<chrono::DateTime<chrono::Utc>>,
    pub first_seen_utc: Option<chrono::DateTime<chrono::Utc>>,
    /// (type code 1-4, category 0-7) from the identification message
    pub category: Option<(u8, u8)>,
    pub trail: VecDeque<(f64, f64)>,
    pub cpr_even: Option<(u32, u32, Instant)>,
    pub cpr_odd: Option<(u32, u32, Instant)>,
}

#[derive(Default)]
pub struct AdsbState {
    pub aircraft: HashMap<u32, Aircraft>,
    pub frames: u64,
    pub decoded: u64,
    pub rate_msgs: f32,
    pub max_range_seen_km: f64,
}

#[derive(Default)]
pub struct WeatherState {
    pub constellation: Vec<Complex32>,
    pub lock: f32,
    pub signal_db: f32,
    pub carrier_hz: f32,
    pub doppler_hz: f64,
    pub az: Option<f64>,
    pub el: Option<f64>,
    pub recording: Option<PathBuf>,
    pub recorded_bytes: u64,
    pub decoding: bool,
    pub images: Vec<PathBuf>,
    pub images_rev: u64,
    pub armed: bool,
}

#[derive(Default)]
pub struct RadioState {
    pub rds: Option<crate::dsp::rds::RdsInfo>,
    pub stereo: bool,
    pub freq_hz: f64,
    pub signal_db: f32,
    pub squelch_open: bool,
    pub audio_level: f32,
    pub scanning: bool,
    pub audio_ok: bool,
    pub hits: VecDeque<(String, f64, f32)>,
    /// sub-audible CTCSS tone of the current NFM transmission
    pub ctcss: Option<f32>,
    /// digital signalling decoded on the NFM channel: (time, proto, summary)
    pub digital: VecDeque<(String, String, String)>,
    /// last time a digital burst was decoded (to label the signal as digital)
    pub digital_at: Option<std::time::Instant>,
    /// scanner range (start, end, step) and the last level seen on every step
    pub scan_range: Option<(f64, f64, f64)>,
    pub scan_levels: Vec<f32>,
    /// WAV recording in progress: (file, seconds written)
    pub recording: Option<(std::path::PathBuf, f32)>,
    /// scanner: what it is doing right now, the squelch it actually uses, locked-out channels
    pub scan_status: String,
    pub scan_threshold: f32,
    pub lockouts: Vec<f64>,
    /// scanner paused by manual tuning: the scan position it will resume from
    pub scan_paused: Option<f64>,
    /// what the current transmission looks like (blind analysis): "analog FM (voice?)", "4-FSK …"
    pub signal_kind: Option<String>,
    /// save every transmission to its own file (set by the UI, read by the worker)
    pub auto_record: bool,
    /// voice noise reduction for AM / NFM is on unless this is set (set by the UI)
    pub noise_reduction_off: bool,
    /// transmission being auto-recorded now: (file, seconds)
    pub tx_recording: Option<(std::path::PathBuf, f32)>,
    /// auto-recorded transmissions, newest first: (time, freq, seconds, audio file)
    pub tx_saved: VecDeque<(String, f64, f32, std::path::PathBuf)>,
}

#[derive(Clone, Debug)]
pub struct IsmEvent {
    pub time: String,
    pub model: String,
    pub id: String,
    pub summary: String,
}

#[derive(Clone, Debug)]
pub struct IsmDevice {
    pub model: String,
    pub id: String,
    pub count: u64,
    pub last: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Default)]
pub struct IsmState {
    pub events: VecDeque<IsmEvent>,
    pub devices: BTreeMap<String, IsmDevice>,
    /// 433/868 MHz weather stations (temperature, humidity, wind, rain), kept across restarts
    pub stations: BTreeMap<String, crate::modes::ism::WxStation>,
    pub stations_dirty: bool,
    pub stations_saved: Option<std::time::Instant>,
}

#[derive(Default)]
pub struct SweepState {
    pub start_hz: f64,
    pub end_hz: f64,
    pub bins: Vec<f32>,
    pub peak_hold: Vec<f32>,
    pub sweeps: u64,
    pub last_sweep_ms: u64,
    pub waterfall: VecDeque<Vec<f32>>,
    pub rev: u64,
}

#[derive(Clone, Debug)]
pub struct DataChannel {
    pub freq: f64,
    pub label: String,
    pub level_db: f32,
    pub msgs: u64,
}

#[derive(Clone, Debug)]
pub struct DataMsg {
    pub time: chrono::DateTime<chrono::Utc>,
    pub freq: f64,
    pub d: crate::decoders::Decoded,
}

/// A sender heard by a digital decoder (ship, aircraft, ham station, pager, talkgroup).
#[derive(Clone, Debug)]
pub struct DataEntity {
    pub id: String,
    pub name: String,
    pub proto: &'static str,
    pub first: chrono::DateTime<chrono::Utc>,
    pub last: chrono::DateTime<chrono::Utc>,
    pub count: u64,
    pub last_summary: String,
    pub pos: Option<(f64, f64)>,
    pub dist_km: Option<f64>,
}

/// A channel HUNT found active, with what we know about it.
#[derive(Clone, Debug)]
pub struct HuntFinding {
    pub freq: f64,
    pub first: chrono::DateTime<chrono::Utc>,
    pub last: chrono::DateTime<chrono::Utc>,
    pub visits: u32,
    pub peak_db: f32,
    pub snr_db: f32,
    pub bw_hz: f64,
    pub decoded: BTreeMap<String, u32>,
    pub probe: crate::dsp::probe::ProbeResult,
    pub samples: Vec<String>,
}

#[derive(Default)]
pub struct DataState {
    /// HUNT results keyed by frequency in 100 Hz units
    pub hunt: BTreeMap<u64, HuntFinding>,
    pub proto: Option<&'static str>,
    pub channels: Vec<DataChannel>,
    pub messages: VecDeque<DataMsg>,
    pub entities: BTreeMap<String, DataEntity>,
    pub total: u64,
}

/// One DVB-T multiplex (UHF channel) found by a scan. Persisted to tv_channels.json.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct TvMux {
    pub ch: u32,
    pub freq_hz: u32,
    /// unix seconds
    pub last_seen: i64,
    pub locked: bool,
    pub strength: f32,
    pub cnr_db: Option<f32>,
    pub params: Option<String>,
    pub network: Option<String>,
    pub tsid: Option<u16>,
    pub services: Vec<crate::tv::ts::Service>,
}

#[derive(Clone, Debug, Default)]
pub struct TvLive {
    pub ch: u32,
    pub status: crate::tv::rtl::Status,
    pub mbps: f64,
    pub packets: u64,
    pub tei: u64,
    pub cc_errors: u64,
    pub services: Vec<crate::tv::ts::Service>,
    pub network: Option<String>,
    /// signal history for the quality chart (CNR dB)
    pub cnr_hist: VecDeque<f32>,
}

#[derive(Default)]
pub struct TvState {
    /// (current channel, done, total)
    pub scanning: Option<(u32, usize, usize)>,
    pub muxes: BTreeMap<u32, TvMux>,
    /// channels tried in the last scan with their FSM stage / strength, for the scan chart
    pub probe: BTreeMap<u32, (u32, f32)>,
    pub live: Option<TvLive>,
    /// service id being played in the external player
    pub playing: Option<u16>,
    pub player: Option<String>,
    pub recording: Option<(u16, std::path::PathBuf, u64)>,
    /// in-app viewer: service shown, latest RGBA frame (w, h, pixels) and its sequence number
    pub viewing: Option<u16>,
    pub frame: Option<std::sync::Arc<(usize, usize, Vec<u8>)>>,
    pub frame_seq: u64,
    pub fps: f32,
    /// H.265 conversion running: (file, progress text)
    pub converting: Option<String>,
    /// audio spectrum of the channel being shown (dB per log-spaced band, ~40 Hz–16 kHz)
    pub audio_bands: Vec<f32>,
    pub audio_seq: u64,
}

impl TvState {
    pub fn load(&mut self, dir: &std::path::Path) {
        if let Ok(s) = std::fs::read_to_string(dir.join("tv_channels.json")) {
            if let Ok(v) = serde_json::from_str::<Vec<TvMux>>(&s) {
                self.muxes = v.into_iter().map(|m| (m.ch, m)).collect();
            }
        }
    }
    pub fn save(&self, dir: &std::path::Path) {
        let v: Vec<&TvMux> = self.muxes.values().collect();
        let _ = std::fs::write(dir.join("tv_channels.json"), serde_json::to_string_pretty(&v).unwrap_or_default());
    }
}

/// A signal seen in SPECTRUM mode. Kept after it disappears (with last-seen time).
#[derive(Clone, Debug)]
pub struct Carrier {
    pub freq: f64,
    pub first_seen: chrono::DateTime<chrono::Utc>,
    pub last_seen: chrono::DateTime<chrono::Utc>,
    pub last_seen_i: Instant,
    pub peak_db: f32,
    pub last_db: f32,
    pub snr_db: f32,
    pub bw_hz: f64,
    pub hits: u64,
    /// identification (RDS station name, analyzer guess…)
    pub label: Option<String>,
}

/// Signal analyzer output for the carrier being inspected.
#[derive(Clone, Default)]
pub struct AnalyzerState {
    pub freq: Option<f64>,
    pub auto_id: bool,
    pub auto_target: Option<f64>,
    pub rate: f64,
    pub zoom: Vec<f32>,
    pub bw20_hz: f64,
    pub bw6_hz: f64,
    pub peak_db: f32,
    pub floor_db: f32,
    pub snr_db: f32,
    pub offset_hz: f64,
    pub env_cv: f32,
    pub dev_hz: f32,
    pub envelope: Vec<f32>,
    pub instfreq: Vec<f32>,
    pub iq: Vec<Complex32>,
    pub guess: String,
    pub detail: String,
    pub rds: Option<crate::dsp::rds::RdsInfo>,
    pub stereo: bool,
    pub rev: u64,
    /// demodulator currently feeding the speakers (None = not listening)
    pub listening: Option<String>,
    pub audio_level: f32,
    /// Inspect: probe + try-all decoders are running on this signal
    pub decoding: bool,
    pub probe: Option<crate::dsp::probe::ProbeResult>,
    pub probe_rate: f32,
    pub decoder_hits: Vec<(&'static str, u32)>,
    pub decoded: Vec<InspectMsg>,
}

/// A message decoded while inspecting one signal.
#[derive(Clone, Debug, Default)]
pub struct InspectMsg {
    pub at: String,
    pub proto: &'static str,
    pub from: String,
    pub summary: String,
    pub fields: String,
}

#[derive(Default)]
pub struct Shared {
    pub active: Option<ActiveInfo>,
    pub last_error: Option<String>,
    pub spectrum: SpectrumView,
    pub adsb: AdsbState,
    pub weather: WeatherState,
    pub radio: RadioState,
    pub ism: IsmState,
    pub sweep: SweepState,
    pub carriers: Vec<Carrier>,
    pub data: DataState,
    pub analyzer: AnalyzerState,
    pub tv: TvState,
    /// learned station names (kHz → RDS PS), persisted to stations.json
    pub stations: BTreeMap<u64, String>,
    pub discoveries: Discoveries,
    pub discover: Option<DiscoverState>,
}

impl Shared {
    /// Remember an FM station name (persisted).
    pub fn learn_station(&mut self, freq_hz: f64, name: &str, data_dir: &std::path::Path) {
        let k = ((freq_hz / 1e3) / 50.0).round() as u64 * 50; // 50 kHz grid
        let name = name.trim().to_string();
        if name.is_empty() || self.stations.get(&k) == Some(&name) {
            return;
        }
        crate::okay!("rds", "{:.2} MHz is \"{}\"", k as f64 / 1e3, name);
        self.stations.insert(k, name);
        let _ = std::fs::write(data_dir.join("stations.json"), serde_json::to_string_pretty(&self.stations).unwrap_or_default());
    }
    pub fn station_name(&self, freq_hz: f64) -> Option<&String> {
        let khz = (freq_hz / 1e3) as u64;
        self.stations.range(khz.saturating_sub(75)..=khz + 75)
            .min_by_key(|(k, _)| (**k as i64 - khz as i64).abs())
            .map(|(_, v)| v)
    }
    pub fn load_stations(&mut self, data_dir: &std::path::Path) {
        if let Ok(s) = std::fs::read_to_string(data_dir.join("stations.json")) {
            if let Ok(m) = serde_json::from_str(&s) { self.stations = m; }
        }
    }
}

// ------------------------------------------------------------------ discoveries (persistent)

/// One signal found by any mode; persisted to discoveries.json. Favourites survive refreshes.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Finding {
    pub freq: f64,
    pub bw_hz: f64,
    pub peak_db: f32,
    pub snr_db: f32,
    /// unix seconds
    pub first: i64,
    pub last: i64,
    pub hits: u32,
    /// which modes saw it: discover, spectrum, scanner, hunt…
    pub sources: Vec<String>,
    /// what it looks like (classification / decoder / station)
    pub kind: String,
    #[serde(default)]
    pub favourite: bool,
    #[serde(default)]
    pub note: String,
}

#[derive(Default)]
pub struct Discoveries {
    pub items: Vec<Finding>,
    pub dirty: bool,
    pub last_save: Option<std::time::Instant>,
    /// bumped on every change, for the UI
    pub rev: u64,
}

impl Discoveries {
    fn path(dir: &std::path::Path) -> std::path::PathBuf { dir.join("discoveries.json") }

    pub fn load(&mut self, dir: &std::path::Path) {
        if let Ok(s) = std::fs::read_to_string(Self::path(dir)) {
            match serde_json::from_str::<Vec<Finding>>(&s) {
                Ok(v) => self.items = v,
                // never silently overwrite a list we could not read: keep a copy aside
                Err(_) => { let _ = std::fs::copy(Self::path(dir), dir.join("discoveries.unreadable.json")); }
            }
        }
        self.rev += 1;
    }

    pub fn save(&mut self, dir: &std::path::Path) {
        for f in &mut self.items {
            if !f.peak_db.is_finite() { f.peak_db = -120.0; }
            if !f.snr_db.is_finite() { f.snr_db = 0.0; }
            if !f.bw_hz.is_finite() { f.bw_hz = 0.0; }
        }
        let Ok(js) = serde_json::to_string_pretty(&self.items) else { return };
        let tmp = dir.join("discoveries.json.tmp");
        if std::fs::write(&tmp, js).is_ok() { let _ = std::fs::rename(&tmp, Self::path(dir)); }
        self.dirty = false;
        self.last_save = Some(std::time::Instant::now());
    }

    /// save at most every 3 s while things are changing (survives a kill / crash)
    pub fn autosave(&mut self, dir: &std::path::Path) {
        if self.dirty && self.last_save.map(|t| t.elapsed().as_secs() >= 3).unwrap_or(true) { self.save(dir); }
    }

    /// Merge tolerance: FM broadcast ±80 kHz, wide signals half their width, narrow ±5 kHz.
    fn tol(freq: f64, bw: f64) -> f64 {
        if (87.5e6..108.0e6).contains(&freq) { 80e3 } else { (bw / 2.0).clamp(5e3, 100e3) }
    }

    /// Record a sighting. Returns true when it is a new finding.
    pub fn record(&mut self, freq: f64, bw: f64, peak_db: f32, snr_db: f32, source: &str, kind: &str) -> bool {
        let now = chrono::Utc::now().timestamp();
        let freq = if (87.5e6..108.0e6).contains(&freq) { (freq / 50e3).round() * 50e3 } else { freq };
        let tol = Self::tol(freq, bw);
        self.dirty = true;
        self.rev += 1;
        if let Some(f) = self.items.iter_mut().filter(|f| (f.freq - freq).abs() < tol.max(Self::tol(f.freq, f.bw_hz)))
            .min_by(|a, b| (a.freq - freq).abs().partial_cmp(&(b.freq - freq).abs()).unwrap()) {
            f.last = now;
            f.hits += 1;
            f.peak_db = f.peak_db.max(peak_db);
            f.snr_db = f.snr_db.max(snr_db);
            if bw > 0.0 { f.bw_hz = if f.bw_hz > 0.0 { f.bw_hz * 0.8 + bw * 0.2 } else { bw }; }
            if !f.sources.iter().any(|s| s == source) { f.sources.push(source.to_string()); }
            // a decoder's or analysis' verdict beats a generic guess
            if !kind.is_empty() && (f.kind.is_empty() || source != "discover") { f.kind = kind.to_string(); }
            return false;
        }
        self.items.push(Finding { freq, bw_hz: bw, peak_db, snr_db, first: now, last: now, hits: 1, sources: vec![source.to_string()], kind: kind.to_string(), favourite: false, note: String::new() });
        self.items.sort_by(|a, b| a.freq.partial_cmp(&b.freq).unwrap());
        true
    }

    /// Clear everything except favourites.
    pub fn refresh(&mut self) {
        self.items.retain(|f| f.favourite);
        self.dirty = true;
        self.rev += 1;
    }
}

/// Live progress of the DISCOVER sweep.
#[derive(Clone, Debug, Default)]
pub struct DiscoverState {
    pub start: f64,
    pub end: f64,
    pub step: f64,
    pub pos: f64,
    pub pass: u32,
    pub new_this_pass: u32,
    /// strongest signal (dB over noise) per hop, for the overview strip
    pub hop_snr: Vec<f32>,
}

#[cfg(test)]
mod disc_tests {
    use super::*;
    #[test]
    fn favourites_survive_refresh_and_reload() {
        let dir = std::env::temp_dir().join(format!("ws-disc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut d = Discoveries::default();
        assert!(d.record(145.5e6, 12e3, -30.0, 25.0, "discover", "2 m ham"));
        assert!(!d.record(145.502e6, 12e3, -28.0, 27.0, "scanner", "2 m ham"));
        assert!(d.record(433.92e6, 50e3, -40.0, 15.0, "discover", "ISM"));
        assert_eq!(d.items.len(), 2);
        d.items[0].favourite = true;
        d.items[0].note = "repeater".into();
        d.save(&dir);
        let mut e = Discoveries::default();
        e.load(&dir);
        assert_eq!(e.items.len(), 2);
        e.refresh();
        assert_eq!(e.items.len(), 1);
        assert!(e.items[0].favourite && e.items[0].note == "repeater");
        assert_eq!(e.items[0].hits, 2);
        assert!(e.items[0].sources.len() == 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod disc_save_tests {
    use super::*;
    use crate::modes::testutil::temp_dir;

    #[test]
    fn unreadable_file_is_kept_aside_not_overwritten() {
        let dir = temp_dir("disc-bad");
        std::fs::write(dir.join("discoveries.json"), "{ not json").unwrap();
        let mut d = Discoveries::default();
        d.load(&dir);
        assert!(d.items.is_empty());
        assert_eq!(std::fs::read_to_string(dir.join("discoveries.unreadable.json")).unwrap(), "{ not json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// serde_json writes NaN as null, which would make the next load fail and lose the list.
    #[test]
    fn non_finite_values_still_round_trip() {
        let dir = temp_dir("disc-nan");
        let mut d = Discoveries::default();
        d.record(145.5e6, f64::NAN, f32::NEG_INFINITY, f32::NAN, "spectrum", "");
        d.save(&dir);
        assert!(!d.dirty && !dir.join("discoveries.json.tmp").exists());
        let mut e = Discoveries::default();
        e.load(&dir);
        assert_eq!(e.items.len(), 1);
        assert!(!dir.join("discoveries.unreadable.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn autosave_waits_three_seconds_between_writes() {
        let dir = temp_dir("disc-auto");
        let mut d = Discoveries::default();
        d.record(100e6, 200e3, -30.0, 30.0, "discover", "");
        d.autosave(&dir); // first change: saved right away
        assert!(dir.join("discoveries.json").exists() && !d.dirty);
        d.record(200e6, 10e3, -30.0, 30.0, "discover", "");
        d.autosave(&dir); // too soon: stays dirty
        assert!(d.dirty);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merging_rules() {
        let mut d = Discoveries::default();
        // FM broadcast snaps to the 50 kHz grid and merges within ±80 kHz
        assert!(d.record(98.02e6, 150e3, -30.0, 30.0, "discover", "FM broadcast"));
        assert!(!d.record(97.97e6, 150e3, -30.0, 30.0, "spectrum", ""));
        assert_eq!(d.items[0].freq, 98.0e6);
        // adjacent 12.5 kHz PMR channels stay separate
        assert!(d.record(446.00625e6, 8e3, -50.0, 20.0, "scanner", "NFM"));
        assert!(d.record(446.01875e6, 8e3, -50.0, 20.0, "scanner", "NFM"));
        assert_eq!(d.items.len(), 3);
        // a decoder's verdict replaces a generic guess, but discover never overwrites one
        assert!(!d.record(446.00625e6, 8e3, -50.0, 20.0, "hunt", "DMR"));
        assert!(!d.record(446.00625e6, 8e3, -50.0, 20.0, "discover", "narrow"));
        let pmr = d.items.iter().find(|f| f.freq == 446.00625e6).unwrap();
        assert_eq!(pmr.kind, "DMR");
        assert_eq!(pmr.hits, 3);
        // sorted by frequency
        assert!(d.items.windows(2).all(|w| w[0].freq <= w[1].freq));
    }
}
