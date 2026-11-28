//! ISM band sensors (weather stations, TPMS, doorbells, remotes…) via `rtl_433 -F json`.
use super::{run_child, Ctx};
use crate::state::{IsmDevice, IsmEvent, ModeKind, Shared};
use anyhow::{anyhow, Result};
use parking_lot::Mutex;

#[derive(Clone, Debug)]
pub struct Params {
    pub freq_hz: f64,
}

pub fn run(ctx: Ctx, p: Params) -> Result<()> {
    if ctx.cfg.simulate {
        ctx.set_active(ModeKind::Ism, p.freq_hz, 250_000.0, "SIMULATOR".into(), "rtl_433 (sim)".into());
        return run_sim(ctx);
    }
    let bin = crate::sdr::which(&ctx.cfg.rtl_433_bin)
        .ok_or_else(|| anyhow!("`rtl_433` not found — install it — run: sudo pacman -S rtl_433"))?;
    ctx.set_active(ModeKind::Ism, p.freq_hz, 250_000.0, "rtl_433".into(), "decoding".into());
    crate::okay!("ism", "rtl_433 listening on {:.3} MHz", p.freq_hz / 1e6);
    let mut cmd = std::process::Command::new(bin);
    cmd.arg("-d").arg(ctx.cfg.device_index.to_string())
        .arg("-f").arg(format!("{}", p.freq_hz as u64))
        .arg("-F").arg("json")
        .arg("-M").arg("time:iso")
        .arg("-M").arg("level");
    if let Some(g) = ctx.cfg.gain_db { cmd.arg("-g").arg(format!("{g}")); }
    if ctx.cfg.ppm != 0 { cmd.arg("-p").arg(ctx.cfg.ppm.to_string()); }
    let shared = ctx.shared.clone();
    let dir = ctx.cfg.store_dir();
    let r = run_child(&ctx, "rtl_433", cmd, |line| {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            ingest_and_store(&shared, &v, &dir);
        }
    });
    ctx.shared.lock().ism.save_stations(&dir);
    r
}

/// One weather station heard on 433/868 MHz, with its last day of readings.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WxStation {
    pub model: String,
    pub id: String,
    pub channel: String,
    /// unix seconds
    pub first: i64,
    pub last: i64,
    pub packets: u64,
    pub temp_c: Option<f32>,
    pub humidity: Option<f32>,
    pub wind_kmh: Option<f32>,
    pub gust_kmh: Option<f32>,
    pub wind_dir: Option<f32>,
    pub rain_mm: Option<f32>,
    pub pressure_hpa: Option<f32>,
    pub battery_ok: Option<bool>,
    /// (unix s, °C, humidity %) — one point per reading, last 24 h
    pub history: std::collections::VecDeque<(i64, f32, Option<f32>)>,
}

impl WxStation {
    pub fn summary(&self) -> String {
        let mut v = vec![];
        if let Some(t) = self.temp_c { v.push(format!("{t:.1} °C")); }
        if let Some(h) = self.humidity { v.push(format!("{h:.0} %")); }
        if let Some(w) = self.wind_kmh { v.push(format!("wind {w:.0} km/h{}", self.gust_kmh.map(|g| format!(" (gusts {g:.0})")).unwrap_or_default())); }
        if let Some(d) = self.wind_dir { v.push(format!("from {} ({d:.0}°)", crate::orbit::compass(d as f64))); }
        if let Some(r) = self.rain_mm { v.push(format!("rain {r:.1} mm")); }
        if let Some(p) = self.pressure_hpa { v.push(format!("{p:.0} hPa")); }
        v.join(" · ")
    }
}

fn num(obj: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<f32> {
    keys.iter().find_map(|k| obj.get(*k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))).map(|x| x as f32)
}

/// Weather readings in an rtl_433 event, if it is a weather station (not a tyre sensor, meter…).
pub fn weather_reading(obj: &serde_json::Map<String, serde_json::Value>) -> Option<WxStation> {
    let model = obj.get("model").and_then(|m| m.as_str()).unwrap_or("");
    let lm = model.to_lowercase();
    if lm.contains("tpms") || lm.contains("schrader") || obj.contains_key("pressure_kPa") || obj.contains_key("pressure_PSI") { return None; }
    let temp_c = num(obj, &["temperature_C"]).or_else(|| num(obj, &["temperature_F"]).map(|f| (f - 32.0) / 1.8));
    let humidity = num(obj, &["humidity"]);
    let wind_kmh = num(obj, &["wind_avg_km_h"]).or_else(|| num(obj, &["wind_avg_m_s", "wind_speed_m_s"]).map(|x| x * 3.6)).or_else(|| num(obj, &["wind_avg_mi_h"]).map(|x| x * 1.609));
    let gust_kmh = num(obj, &["wind_max_km_h"]).or_else(|| num(obj, &["wind_max_m_s", "gust_speed_m_s"]).map(|x| x * 3.6)).or_else(|| num(obj, &["wind_max_mi_h"]).map(|x| x * 1.609));
    let rain_mm = num(obj, &["rain_mm"]).or_else(|| num(obj, &["rain_in"]).map(|x| x * 25.4));
    if temp_c.is_none() && humidity.is_none() && wind_kmh.is_none() && rain_mm.is_none() { return None; }
    let s = |k: &str| obj.get(k).map(|x| match x { serde_json::Value::String(s) => s.clone(), o => o.to_string() }).unwrap_or_default();
    Some(WxStation {
        model: model.to_string(), id: s("id"), channel: s("channel"),
        temp_c, humidity, wind_kmh, gust_kmh, rain_mm,
        wind_dir: num(obj, &["wind_dir_deg"]),
        pressure_hpa: num(obj, &["pressure_hPa"]),
        battery_ok: obj.get("battery_ok").and_then(|b| b.as_i64().map(|x| x != 0).or(b.as_bool())),
        ..Default::default()
    })
}

impl crate::state::IsmState {
    fn stations_path(dir: &std::path::Path) -> std::path::PathBuf { dir.join("ism").join("weather_stations.json") }

    pub fn load_stations(&mut self, dir: &std::path::Path) {
        if let Ok(s) = std::fs::read_to_string(Self::stations_path(dir)) {
            if let Ok(m) = serde_json::from_str(&s) { self.stations = m; }
        }
    }

    pub fn save_stations(&mut self, dir: &std::path::Path) {
        let p = Self::stations_path(dir);
        if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
        if let Ok(j) = serde_json::to_string(&self.stations) {
            let _ = std::fs::write(&p, j);
        }
        self.stations_dirty = false;
        self.stations_saved = Some(std::time::Instant::now());
    }

    /// Merge one reading into its station (and its 24 h history).
    pub fn add_reading(&mut self, r: WxStation, now: i64) -> String {
        let key = format!("{}#{}{}", r.model, r.id, if r.channel.is_empty() { String::new() } else { format!("/{}", r.channel) });
        let st = self.stations.entry(key.clone()).or_insert_with(|| WxStation { model: r.model.clone(), id: r.id.clone(), channel: r.channel.clone(), first: now, ..Default::default() });
        st.last = now;
        st.packets += 1;
        macro_rules! upd { ($($f:ident),*) => { $( if r.$f.is_some() { st.$f = r.$f; } )* } }
        upd!(temp_c, humidity, wind_kmh, gust_kmh, wind_dir, rain_mm, pressure_hpa, battery_ok);
        if let Some(t) = r.temp_c {
            // sensors often repeat a packet 2–3 times in a second: keep one point
            if st.history.back().map(|h| now - h.0 >= 20).unwrap_or(true) { st.history.push_back((now, t, r.humidity)); }
        }
        while st.history.front().is_some_and(|h| now - h.0 > 86_400) { st.history.pop_front(); }
        self.stations_dirty = true;
        key
    }
}

/// Append a reading to `<dir>/ism/weather/<station>.csv` (time, °C, %, km/h, gust, dir, rain mm).
fn append_csv(dir: &std::path::Path, key: &str, st: &WxStation) {
    use std::io::Write;
    let d = dir.join("ism").join("weather");
    let _ = std::fs::create_dir_all(&d);
    let name: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let p = d.join(format!("{name}.csv"));
    let new = !p.exists();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let o = |x: Option<f32>| x.map(|v| format!("{v:.1}")).unwrap_or_default();
        if new { let _ = writeln!(f, "time,temp_c,humidity,wind_kmh,gust_kmh,wind_dir,rain_mm,pressure_hpa"); }
        let _ = writeln!(f, "{},{},{},{},{},{},{},{}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), o(st.temp_c), o(st.humidity), o(st.wind_kmh), o(st.gust_kmh), o(st.wind_dir), o(st.rain_mm), o(st.pressure_hpa));
    }
}

/// Feed an rtl_433 event and keep the weather-station table on disk up to date.
pub fn ingest_and_store(shared: &Mutex<Shared>, v: &serde_json::Value, dir: &std::path::Path) {
    ingest(shared, v);
    let Some(obj) = v.as_object() else { return };
    let Some(r) = weather_reading(obj) else { return };
    let mut s = shared.lock();
    let key = s.ism.add_reading(r, chrono::Utc::now().timestamp());
    if let Some(st) = s.ism.stations.get(&key) { append_csv(dir, &key, st); }
    if s.ism.stations_saved.map(|t| t.elapsed().as_secs() >= 60).unwrap_or(true) { s.ism.save_stations(dir); }
}

pub fn ingest(shared: &Mutex<Shared>, v: &serde_json::Value) {
    let Some(obj) = v.as_object() else { return };
    let get = |k: &str| obj.get(k).map(|x| match x { serde_json::Value::String(s) => s.clone(), o => o.to_string() });
    let model = get("model").unwrap_or_else(|| "?".into());
    let id = get("id").or_else(|| get("channel")).unwrap_or_default();
    let time: String = get("time").map(|t| t.chars().skip(11).take(8).collect()).unwrap_or_default();
    let mut fields = std::collections::BTreeMap::new();
    let mut summary = vec![];
    for (k, val) in obj {
        if matches!(k.as_str(), "model" | "id" | "time" | "mic") { continue; }
        let s = match val { serde_json::Value::String(s) => s.clone(), o => o.to_string() };
        if !matches!(k.as_str(), "rssi" | "snr" | "noise" | "mod" | "freq" | "freq1" | "freq2") {
            summary.push(format!("{k}={s}"));
        }
        fields.insert(k.clone(), s);
    }
    let summary = summary.join(" ");
    crate::data!("ism", "{model} #{id} {summary}");
    let mut s = shared.lock();
    let key = format!("{model}#{id}");
    let d = s.ism.devices.entry(key).or_insert_with(|| IsmDevice { model: model.clone(), id: id.clone(), count: 0, last: String::new(), fields: Default::default() });
    d.count += 1;
    d.last = time.clone();
    d.fields = fields;
    s.ism.events.push_front(IsmEvent { time, model, id, summary });
    s.ism.events.truncate(500);
}

fn run_sim(ctx: Ctx) -> Result<()> {
    let mut k = 0u64;
    while !ctx.stopped() {
        k += 1;
        let t = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
        let v = match k % 4 {
            0 => serde_json::json!({"time": t, "model": "Nexus-TH", "id": 211, "channel": 1, "battery_ok": 1, "temperature_C": 14.2 + (k % 7) as f64 * 0.1, "humidity": 61}),
            1 => serde_json::json!({"time": t, "model": "Acurite-Tower", "id": 9832, "channel": "A", "temperature_C": 9.8, "humidity": 77, "rssi": -8.1}),
            2 => serde_json::json!({"time": t, "model": "Schrader-EG53MA4", "id": "0A1B2C3D", "pressure_kPa": 231.5, "temperature_C": 18.0}),
            _ => serde_json::json!({"time": t, "model": "Generic-Remote", "id": 4421, "cmd": 3, "tristate": "ZX00ZXZ0ZZ0X"}),
        };
        ingest_and_store(&ctx.shared, &v, &ctx.cfg.store_dir());
        for _ in 0..30 {
            if ctx.stopped() { break; }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    ctx.shared.lock().ism.save_stations(&ctx.cfg.store_dir());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weather_stations_are_kept_and_tyre_sensors_are_not() {
        let dir = crate::modes::testutil::temp_dir("ismwx");
        let sh = Mutex::new(Shared::default());
        let t = "2026-11-28T23:00:00";
        ingest_and_store(&sh, &serde_json::json!({"time": t, "model": "Nexus-TH", "id": 211, "channel": 1, "battery_ok": 1, "temperature_C": 14.2, "humidity": 61}), &dir);
        ingest_and_store(&sh, &serde_json::json!({"time": t, "model": "Fineoffset-WHx080", "id": 7, "temperature_C": 9.0, "humidity": 80, "wind_avg_km_h": 12.0, "wind_max_km_h": 20.5, "wind_dir_deg": 225, "rain_mm": 3.3}), &dir);
        ingest_and_store(&sh, &serde_json::json!({"time": t, "model": "Schrader-EG53MA4", "id": "0A1B", "pressure_kPa": 231.5, "temperature_C": 18.0}), &dir);
        ingest_and_store(&sh, &serde_json::json!({"time": t, "model": "Generic-Remote", "id": 4421, "cmd": 3}), &dir);
        let mut s = sh.lock();
        assert_eq!(s.ism.stations.len(), 2, "{:?}", s.ism.stations.keys());
        let n = &s.ism.stations["Nexus-TH#211/1"];
        assert_eq!(n.temp_c, Some(14.2));
        assert_eq!(n.battery_ok, Some(true));
        assert_eq!(n.history.len(), 1);
        let f = s.ism.stations.values().find(|x| x.model.starts_with("Fineoffset")).unwrap();
        assert!(f.summary().contains("wind 12 km/h (gusts 20)"), "{}", f.summary());
        assert!(f.summary().contains("SW"), "{}", f.summary());
        s.ism.save_stations(&dir);
        drop(s);
        let mut back = crate::state::IsmState::default();
        back.load_stations(&dir);
        assert_eq!(back.stations.len(), 2);
        assert!(dir.join("ism/weather").read_dir().unwrap().count() == 2);
    }
}
