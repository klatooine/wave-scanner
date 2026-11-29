//! A slowly turning 3D Earth with every tracked satellite, its orbit for the next revolution and
//! your station. Coastlines and borders come from the same OpenFreeMap vector tiles as the ADS-B
//! map (zoom 2, 16 small tiles, cached on disk); without them a latitude/longitude grid is drawn.
//! Drag to turn it, double-click to let it spin again, click a satellite to select it.
use super::theme::{AMBER, CYAN, GREEN, GREEN_DARK, GREEN_DIM, GRID, PANEL2};
use crate::map::{Kind, MapTiles};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Sense, Shape, Stroke, Vec2};
use std::sync::Arc;

const EARTH_KM: f64 = 6371.0;

pub struct GlobeSat {
    pub name: String,
    pub color: Color32,
    /// (lat°, lon°, altitude km) now
    pub now: (f64, f64, f64),
    /// the next revolution, same units
    pub track: Vec<(f64, f64, f64)>,
    pub selected: bool,
    /// above your horizon right now
    pub visible: bool,
}

#[derive(Clone)]
struct View {
    yaw: f64,
    pitch: f64,
    spin: bool,
    coast: Option<Arc<Vec<Vec<(f64, f64)>>>>,
}

/// Coastline and country-border polylines (lat, lon) from the zoom-2 tiles; None until all 16 are loaded.
fn coastlines(tiles: &MapTiles) -> Option<Arc<Vec<Vec<(f64, f64)>>>> {
    let z = 2u8;
    let n = 1u32 << z;
    let mut out = vec![];
    let mut missing = false;
    for x in 0..n {
        for y in 0..n {
            let Some(t) = tiles.get(z, x, y) else { missing = true; continue };
            for p in &t.paths {
                if !matches!(p.kind, Kind::Water | Kind::Boundary(2)) { continue; }
                let edge = |q: &[f32; 2]| q[0] <= 0.002 || q[0] >= 0.998 || q[1] <= 0.002 || q[1] >= 0.998;
                let ll = |q: &[f32; 2]| {
                    let lon = (x as f64 + q[0] as f64) / n as f64 * 360.0 - 180.0;
                    let m = std::f64::consts::PI * (1.0 - 2.0 * (y as f64 + q[1] as f64) / n as f64);
                    (m.sinh().atan().to_degrees(), lon)
                };
                // split where the outline runs along (or outside) the tile edge: that is the clip, not a coast
                let mut cur: Vec<(f64, f64)> = vec![];
                let mut pts = p.pts.clone();
                if p.closed && !pts.is_empty() { pts.push(pts[0]); }
                for w in pts.windows(2) {
                    if p.kind == Kind::Water && edge(&w[0]) && edge(&w[1]) {
                        if cur.len() > 1 { out.push(std::mem::take(&mut cur)); } else { cur.clear(); }
                        continue;
                    }
                    if cur.is_empty() { cur.push(ll(&w[0])); }
                    cur.push(ll(&w[1]));
                }
                if cur.len() > 1 { out.push(cur); }
            }
        }
    }
    if missing { None } else { Some(Arc::new(out)) }
}

fn project(lat: f64, lon: f64, r: f64, v: &View) -> (f64, f64, f64) {
    let (la, lo) = (lat.to_radians(), (lon - v.yaw).to_radians());
    let (x, y, z) = (r * la.cos() * lo.sin(), r * la.sin(), r * la.cos() * lo.cos());
    let (sp, cp) = v.pitch.to_radians().sin_cos();
    (x, y * cp - z * sp, y * sp + z * cp)
}

/// Returns the index of a satellite that was clicked.
pub fn globe(ui: &mut egui::Ui, side: f32, sats: &[GlobeSat], station: (f64, f64), tiles: Option<&MapTiles>) -> Option<usize> {
    let id = ui.scope_id().with("globe");
    let mut v: View = ui.data(|d| d.get_temp(id)).unwrap_or(View { yaw: station.1, pitch: station.0 * 0.7, spin: true, coast: None });
    let (resp, p) = ui.allocate_painter(Vec2::splat(side), Sense::click_and_drag());
    let rect = resp.rect;
    if resp.dragged() {
        let d = resp.drag_delta();
        v.yaw -= d.x as f64 * 0.4;
        v.pitch = (v.pitch + d.y as f64 * 0.4).clamp(-89.0, 89.0);
        v.spin = false;
    }
    if resp.double_clicked() { v.spin = true; }
    if v.spin {
        let dt = ui.input(|i| i.stable_dt).min(0.1) as f64;
        v.yaw = (v.yaw + dt * 4.0).rem_euclid(360.0);
        ui.ctx().request_repaint();
    }
    if v.coast.is_none() {
        if let Some(t) = tiles { v.coast = coastlines(t); }
    }
    let max_alt = sats.iter().flat_map(|s| s.track.iter().map(|t| t.2).chain([s.now.2])).fold(0.0, f64::max);
    let scale_r = (1.0 + max_alt / EARTH_KM).max(1.12);
    let c = rect.center();
    let rpx = (side as f64 / 2.0 - 14.0) / scale_r;
    let to = |x: f64, y: f64| Pos2::new(c.x + (x * rpx) as f32, c.y - (y * rpx) as f32);
    p.rect_filled(rect, 8.0, PANEL2);
    // the planet
    p.circle(c, rpx as f32, Color32::from_rgb(10, 24, 38), Stroke::new(1.0, GREEN_DARK));
    // grid every 30°
    let grid = Stroke::new(0.6, Color32::from_rgba_unmultiplied(GRID.r(), GRID.g(), GRID.b(), 200));
    let line = |pts: &[(f64, f64)], r: f64, st: Stroke, front_only: bool| {
        let mut seg: Vec<Pos2> = vec![];
        let flush = |seg: &mut Vec<Pos2>| { if seg.len() > 1 { p.add(Shape::line(std::mem::take(seg), st)); } else { seg.clear(); } };
        for &(la, lo) in pts {
            let (x, y, z) = project(la, lo, r, &v);
            let hidden = if front_only { z < 0.0 } else { z < 0.0 && (x * x + y * y).sqrt() < 1.0 };
            if hidden { flush(&mut seg); } else { seg.push(to(x, y)); }
        }
        flush(&mut seg);
    };
    for lat in [-60.0, -30.0, 0.0, 30.0, 60.0] {
        let pts: Vec<(f64, f64)> = (0..=72).map(|i| (lat, i as f64 * 5.0)).collect();
        line(&pts, 1.0, grid, true);
    }
    for lon in (0..12).map(|i| i as f64 * 30.0) {
        let pts: Vec<(f64, f64)> = (0..=36).map(|i| (-90.0 + i as f64 * 5.0, lon)).collect();
        line(&pts, 1.0, grid, true);
    }
    match &v.coast {
        Some(coast) => for pl in coast.iter() { line(pl, 1.0, Stroke::new(0.9, GREEN_DIM), true); },
        None => { p.text(rect.left_bottom() + Vec2::new(8.0, -6.0), Align2::LEFT_BOTTOM, if tiles.is_some() { "loading coastlines…" } else { "map off: grid only" }, FontId::proportional(10.5), GREEN_DIM); }
    }
    // station
    let (x, y, z) = project(station.0, station.1, 1.0, &v);
    if z > 0.0 {
        let q = to(x, y);
        p.circle(q, 3.5, AMBER, Stroke::new(1.0, PANEL2));
        p.text(q + Vec2::new(5.0, -5.0), Align2::LEFT_BOTTOM, "you", FontId::proportional(10.5), AMBER);
    }
    // orbits, then satellites on top
    let mut hits: Vec<(Pos2, usize)> = vec![];
    for s in sats {
        let st = Stroke::new(if s.selected { 1.8 } else { 1.0 }, s.color.gamma_multiply(if s.selected { 0.9 } else { 0.45 }));
        let pts: Vec<(f64, f64)> = s.track.iter().map(|t| (t.0, t.1)).collect();
        let r = 1.0 + s.track.first().map(|t| t.2).unwrap_or(s.now.2) / EARTH_KM;
        line(&pts, r, st, false);
    }
    let hover = resp.hover_pos();
    let mut tip = None;
    for (i, s) in sats.iter().enumerate() {
        let (x, y, z) = project(s.now.0, s.now.1, 1.0 + s.now.2 / EARTH_KM, &v);
        if z < 0.0 && (x * x + y * y).sqrt() < 1.0 { continue; }
        let q = to(x, y);
        let rad = if s.selected { 5.5 } else { 4.0 };
        p.circle(q, rad, s.color, Stroke::new(if s.visible { 2.0 } else { 1.0 }, if s.visible { GREEN } else { PANEL2 }));
        p.text(q + Vec2::new(7.0, 0.0), Align2::LEFT_CENTER, &s.name, FontId::proportional(if s.selected { 12.0 } else { 10.5 }), if s.selected { CYAN } else { s.color });
        hits.push((q, i));
        if hover.is_some_and(|h| h.distance(q) < 9.0) {
            tip = Some(format!("{}\n{:.1}°, {:.1}° · {:.0} km up{}", s.name, s.now.0, s.now.1, s.now.2, if s.visible { "\nabove your horizon now" } else { "" }));
        }
    }
    p.text(rect.right_bottom() + Vec2::new(-8.0, -6.0), Align2::RIGHT_BOTTOM, if v.spin { "drag to turn" } else { "double-click to spin" }, FontId::proportional(10.5), GREEN_DIM);
    let clicked = if resp.clicked() {
        resp.interact_pointer_pos().and_then(|pp| hits.iter().filter(|(q, _)| q.distance(pp) < 12.0).min_by(|a, b| a.0.distance(pp).partial_cmp(&b.0.distance(pp)).unwrap()).map(|h| h.1))
    } else { None };
    if let Some(t) = tip { resp.on_hover_text(t); }
    ui.data_mut(|d| d.insert_temp(id, v));
    clicked
}

/// Track of the next revolution for the globe: one point a minute.
pub fn track(sat: &crate::orbit::Sat, now: chrono::DateTime<chrono::Utc>) -> Vec<(f64, f64, f64)> {
    let n = sat.period_min().clamp(60.0, 400.0) as i64;
    (0..=n).filter_map(|m| sat.subpoint(&(now + chrono::Duration::minutes(m)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projection_faces_the_viewer() {
        let v = View { yaw: -3.7, pitch: 0.0, spin: false, coast: None };
        let (x, y, z) = project(0.0, -3.7, 1.0, &v);
        assert!(x.abs() < 1e-9 && y.abs() < 1e-9 && (z - 1.0).abs() < 1e-9);
        let (_, _, z) = project(0.0, 176.3, 1.0, &v);
        assert!(z < -0.99, "antipode is behind");
        let v = View { pitch: 40.0, ..v };
        let (_, y, z) = project(40.0, -3.7, 1.0, &v);
        assert!(y.abs() < 1e-9 && z > 0.99, "pitch brings Madrid to the centre");
    }
}

/// The "All satellites" panel of the Satellites page: the globe, and per satellite what it sends,
/// where it is, its next pass, and buttons to select it or arm a recording of its next pass.
pub fn satellites_panel(app: &mut crate::ui::app::App, ui: &mut egui::Ui) {
    use crate::orbit::{Observer, SATS};
    use egui::RichText;
    let now = chrono::Utc::now();
    let obs = Observer { lat: app.engine.cfg.station_lat, lon: app.engine.cfg.station_lon, alt_m: app.engine.cfg.station_alt_m };
    let (sats, passes) = { let o = app.engine.orbit.lock(); (o.sats.clone(), o.passes.clone()) };
    let palette = [CYAN, Color32::from_rgb(180, 156, 247), AMBER, Color32::from_rgb(61, 220, 151), Color32::from_rgb(255, 133, 137), Color32::from_rgb(120, 170, 255), Color32::from_rgb(240, 220, 120)];
    let color_of = |i: usize| palette[i % palette.len()];
    let sel_name = SATS.get(app.wx.sat).map(|s| s.name).unwrap_or("");
    let gs: Vec<GlobeSat> = sats.iter().filter_map(|s| {
        let i = SATS.iter().position(|x| x.norad == s.info.norad)?;
        Some(GlobeSat {
            name: s.info.name.replace("METEOR-", ""),
            color: color_of(i),
            now: s.subpoint(&now)?,
            track: track(s, now),
            selected: s.info.name == sel_name,
            visible: s.look(&obs, &now).is_some_and(|l| l.el > 0.0),
        })
    }).collect();
    arm_bar(app, ui);
    ui.add_space(4.0);
    let tiles = if app.engine.cfg.map_enabled { Some(&app.map_tiles) } else { None };
    ui.horizontal_top(|ui| {
        let side = (ui.available_width() * 0.42).clamp(260.0, 440.0);
        if let Some(k) = globe(ui, side, &gs, (obs.lat, obs.lon), tiles) {
            if let Some(i) = SATS.iter().position(|x| x.name.replace("METEOR-", "") == gs[k].name) { app.wx.sat = i; app.wx.freq_idx = 0; }
        }
        ui.vertical(|ui| {
            egui::Grid::new("allsats").striped(true).spacing(Vec2::new(10.0, 3.0)).show(ui, |ui| {
                for h in ["SATELLITE", "SENDS", "NOW", "NEXT PASS", ""] { ui.label(RichText::new(h).size(10.5).color(GREEN_DIM)); }
                ui.end_row();
                for (i, info) in SATS.iter().enumerate() {
                    let loaded = sats.iter().find(|s| s.info.norad == info.norad);
                    let selected = i == app.wx.sat;
                    if ui.selectable_label(selected, RichText::new(info.name.replace("METEOR-", "Meteor ")).color(color_of(i)).strong())
                        .on_hover_text(info.what).clicked() { app.wx.sat = i; app.wx.freq_idx = 0; }
                    ui.label(RichText::new(format!("{} · {:.3}", info.kind.name(), info.freqs_mhz[0])).size(11.5)).on_hover_text(info.what);
                    let now_txt = match loaded.and_then(|s| s.look(&obs, &now)) {
                        Some(l) if l.el > 0.0 => RichText::new(format!("{:.0}° up, {}", l.el, crate::orbit::compass(l.az))).color(GREEN).strong(),
                        Some(_) => RichText::new("below horizon").color(GREEN_DIM),
                        None => RichText::new("no orbit yet").color(GREEN_DIM),
                    };
                    ui.label(now_txt.size(11.5));
                    let next = passes.iter().find(|p| p.norad == info.norad && p.los > now && p.max_el >= 10.0);
                    match next {
                        Some(p) => { ui.label(RichText::new(format!("{} · {:.0}°", crate::ui::time::day_hm(&p.aos), p.max_el)).size(11.5)).on_hover_text(format!("rises in {}", crate::ui::time::until(&p.aos))); }
                        None => { ui.label(RichText::new("—").color(GREEN_DIM)); }
                    }
                    let is_armed = app.engine.arm.is_armed(info.name);
                    let txt = if is_armed { "● armed" } else { "arm" };
                    let b = ui.add_enabled(loaded.is_some() && !app.engine.arm.all, egui::Button::new(RichText::new(txt).size(11.5).color(if is_armed { PANEL2 } else { CYAN })).fill(if is_armed { CYAN } else { PANEL2 }).small())
                        .on_hover_text("record this satellite's passes automatically (Doppler-corrected) while the app is open. Arm as many as you like; when two passes overlap the higher one is recorded.");
                    if b.clicked() { app.engine.set_armed(info.name, !is_armed); }
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            if let Some(info) = SATS.get(app.wx.sat) {
                ui.label(RichText::new(format!("{}: {}", info.name, info.what)).size(11.5).color(GREEN_DIM));
            }
            ui.label(RichText::new("Meteor passes are decoded into images; the others are saved as a 48 kHz I/Q WAV (and audio for FM satellites) in ~/wave-scanner-data/satellites. Amateur satellites need a 2 m / 70 cm antenna outdoors; signals are weak and last 5–15 minutes.").size(11.0).color(GREEN_DIM));
        });
    });
}

/// Above the satellite table: arm all, how many passes, min elevation, what is next.
fn arm_bar(app: &mut crate::ui::app::App, ui: &mut egui::Ui) {
    use egui::RichText;
    ui.horizontal_wrapped(|ui| {
        let mut all = app.engine.arm.all;
        if ui.checkbox(&mut all, RichText::new("Arm all satellites").color(CYAN).strong())
            .on_hover_text("record every satellite's passes above the minimum elevation, overlaps going to the higher pass").changed() {
            app.engine.set_arm_all(all);
        }
        let mut changed = false;
        ui.label(RichText::new("stop after").size(11.5).color(GREEN_DIM));
        changed |= ui.add(egui::DragValue::new(&mut app.engine.arm.max_passes).range(0..=50).custom_formatter(|v, _| if v < 0.5 { "no limit".into() } else { format!("{v:.0} passes") }))
            .on_hover_text("disarm by itself after this many recorded passes (0 = no limit); applies to every armed satellite").changed();
        ui.label(RichText::new("min elevation").size(11.5).color(GREEN_DIM));
        changed |= ui.add(egui::DragValue::new(&mut app.engine.arm.min_el).range(0.0..=80.0).suffix("°").fixed_decimals(0))
            .on_hover_text("skip passes lower than this (low passes rarely give anything)").changed();
        if changed { app.engine.save_arm(); }
        if app.engine.arm.any() && ui.small_button("Disarm all").clicked() { app.engine.disarm_all(); }
    });
    let line = if app.engine.sched.is_some() {
        "auto-capture paused while the overnight scheduler runs".to_string()
    } else if !app.engine.arm.any() {
        "nothing armed".to_string()
    } else {
        let done = app.engine.arm_run.done;
        let max = app.engine.arm.max_passes;
        let count = if max > 0 { format!(" · {done} of {max} recorded") } else if done > 0 { format!(" · {done} recorded") } else { String::new() };
        match app.engine.arm_next() {
            Some(p) if p.aos <= chrono::Utc::now() => format!("recording {} now (max {:.0}°){count}", p.sat, p.max_el),
            Some(p) => format!("next: {} {} · max {:.0}°{count}", p.sat, crate::ui::time::day_hm(&p.aos), p.max_el),
            None => format!("armed, but no pass above {:.0}° in the next 36 h{count}", app.engine.arm.min_el),
        }
    };
    ui.label(RichText::new(line).size(11.5).color(if app.engine.arm.any() { GREEN } else { GREEN_DIM }));
}
