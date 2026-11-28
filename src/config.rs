//! Persistent settings (~/.config/wave-scanner/config.toml).
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Use the built-in signal simulator instead of real hardware.
    pub simulate: bool,
    /// Spawn a local `rtl_tcp` process (otherwise connect to an existing server).
    pub spawn_rtl_tcp: bool,
    pub rtl_tcp_host: String,
    pub rtl_tcp_port: u16,
    pub device_index: u32,
    /// Tuner gain in dB; None = automatic gain.
    pub gain_db: Option<f32>,
    pub ppm: i32,
    /// Enable the RTL-SDR Blog bias-tee (powers LNAs / active antennas).
    pub bias_tee: bool,
    pub station_lat: f64,
    pub station_lon: f64,
    pub station_alt_m: f64,
    pub data_dir: PathBuf,
    /// Path to SatDump binary (used to fully decode Meteor LRPT recordings).
    pub satdump_bin: String,
    pub rtl_433_bin: String,
    pub rtl_power_bin: String,
    pub rtl_tcp_bin: String,
    /// CRT scanline overlay on/off.
    pub scanlines: bool,
    pub adsb_max_range_km: f32,
    /// Vector basemap (OpenFreeMap) under the ADS-B radar.
    pub map_enabled: bool,
    pub map_opacity: f32,
    pub map_labels: bool,
    /// TileJSON URL (or a direct `.../{z}/{x}/{y}.pbf` template) of an OpenMapTiles-schema vector source.
    pub map_tilejson: String,
    /// Ask adsbdb.com for aircraft photos / routes (the offline database covers registration & type).
    pub online_lookups: bool,
    /// Convert finished TV recordings to H.265 (needs ffmpeg).
    pub tv_rec_h265: bool,
    /// Overnight scheduler settings (Recordings page / `wave-scanner schedule`).
    pub schedule: crate::sched::SchedConfig,
}

impl Default for Config {
    fn default() -> Self {
        let data_dir = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("wave-scanner-data");
        Self {
            simulate: false,
            spawn_rtl_tcp: true,
            rtl_tcp_host: "127.0.0.1".into(),
            rtl_tcp_port: 12345,
            device_index: 0,
            gain_db: None,
            ppm: 0,
            bias_tee: false,
            // Madrid (Puerta del Sol) — change in SETTINGS
            station_lat: 40.4168,
            station_lon: -3.7038,
            station_alt_m: 650.0,
            data_dir,
            satdump_bin: "satdump".into(),
            rtl_433_bin: "rtl_433".into(),
            rtl_power_bin: "rtl_power".into(),
            rtl_tcp_bin: "rtl_tcp".into(),
            scanlines: true,
            adsb_max_range_km: 250.0,
            map_enabled: true,
            map_opacity: 0.6,
            map_labels: true,
            map_tilejson: "https://tiles.openfreemap.org/planet".into(),
            online_lookups: true,
            tv_rec_h265: false,
            schedule: Default::default(),
        }
    }
}

impl Config {
    /// Where found signals, learned station names and simulator files are kept: a separate
    /// `simulator` folder in simulator mode, so simulated signals never mix with real ones.
    pub fn store_dir(&self) -> PathBuf {
        if self.simulate {
            let d = self.data_dir.join("simulator");
            let _ = std::fs::create_dir_all(&d);
            d
        } else {
            self.data_dir.clone()
        }
    }

    pub fn path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("wave-scanner")
            .join("config.toml")
    }

    pub fn load() -> Self {
        let p = Self::path();
        match std::fs::read_to_string(&p) {
            Ok(s) => toml::from_str(&s).unwrap_or_else(|e| {
                crate::warn!("config", "bad config {}: {e} — using defaults", p.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let p = Self::path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&p, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn subdir(&self, name: &str) -> PathBuf {
        let d = self.data_dir.join(name);
        let _ = std::fs::create_dir_all(&d);
        d
    }
}
