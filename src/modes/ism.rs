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
    run_child(&ctx, "rtl_433", cmd, |line| {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            ingest(&shared, &v);
        }
    })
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
        ingest(&ctx.shared, &v);
        for _ in 0..30 {
            if ctx.stopped() { break; }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    Ok(())
}
