//! Custom painted widgets: spectrum, waterfall, radar, constellation, sky plot, meters.
use super::theme::*;
use crate::state::Aircraft;
use eframe::egui::{self, Align2, Color32, ColorImage, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};
use num_complex::Complex32;
use std::collections::VecDeque;

pub fn fmt_freq(hz: f64) -> String {
    if hz >= 1e9 { format!("{:.4} GHz", hz / 1e9) }
    else if hz >= 1e6 { format!("{:.4} MHz", hz / 1e6) }
    else { format!("{:.1} kHz", hz / 1e3) }
}

pub fn colormap(t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    // ink → deep blue → cyan → white
    let stops: [(f32, [f32; 3]); 5] = [
        (0.0, [8.0, 10.0, 16.0]),
        (0.3, [18.0, 30.0, 70.0]),
        (0.55, [30.0, 110.0, 190.0]),
        (0.78, [90.0, 220.0, 235.0]),
        (1.0, [250.0, 250.0, 255.0]),
    ];
    for w in stops.windows(2) {
        let (a, ca) = w[0];
        let (b, cb) = w[1];
        if t <= b {
            let f = (t - a) / (b - a);
            let c = |i: usize| (ca[i] + (cb[i] - ca[i]) * f) as u8;
            return Color32::from_rgb(c(0), c(1), c(2));
        }
    }
    Color32::WHITE
}

pub fn waterfall_image(rows: &VecDeque<Vec<f32>>, width: usize, db_min: f32, db_max: f32) -> ColorImage {
    let h = rows.len().max(1);
    let w = width.max(1);
    let mut px = vec![Color32::BLACK; w * h];
    for (y, r) in rows.iter().enumerate() {
        if r.is_empty() { continue; }
        for x in 0..w {
            let v = r[(x * r.len() / w).min(r.len() - 1)];
            px[y * w + x] = colormap((v - db_min) / (db_max - db_min));
        }
    }
    ColorImage::new([w, h], px)
}

fn frame_rect(p: &egui::Painter, r: Rect) {
    p.rect_filled(r, 4.0, PANEL);
    p.rect_stroke(r, 4.0, Stroke::new(1.0, GRID), StrokeKind::Inside);
}

/// Spectrum trace. Returns the frequency under a click, if any.
pub fn spectrum(ui: &mut egui::Ui, row: &[f32], center: f64, span: f64, db: (f32, f32), height: f32, markers: &[(f64, Color32)]) -> Option<f64> {
    let (resp, p) = ui.allocate_painter(Vec2::new(ui.available_width(), height), Sense::click());
    let r = resp.rect;
    frame_rect(&p, r);
    let small = FontId::monospace(10.0);
    // grid
    for i in 1..10 {
        let x = r.left() + r.width() * i as f32 / 10.0;
        p.line_segment([Pos2::new(x, r.top()), Pos2::new(x, r.bottom())], Stroke::new(1.0, GRID));
        if span > 0.0 && i % 2 == 0 {
            let f = center - span / 2.0 + span * i as f64 / 10.0;
            p.text(Pos2::new(x, r.bottom() - 2.0), Align2::CENTER_BOTTOM, format!("{:.3}", f / 1e6), small.clone(), GREEN_DIM);
        }
    }
    let steps = 6;
    for i in 1..steps {
        let y = r.top() + r.height() * i as f32 / steps as f32;
        p.line_segment([Pos2::new(r.left(), y), Pos2::new(r.right(), y)], Stroke::new(1.0, GRID));
        let dbv = db.1 - (db.1 - db.0) * i as f32 / steps as f32;
        p.text(Pos2::new(r.left() + 3.0, y - 1.0), Align2::LEFT_BOTTOM, format!("{dbv:.0}"), small.clone(), GREEN_DIM);
    }
    if row.len() > 1 {
        let n = row.len();
        let pts: Vec<Pos2> = row.iter().enumerate().map(|(i, v)| {
            let x = r.left() + r.width() * i as f32 / (n - 1) as f32;
            let t = ((v - db.0) / (db.1 - db.0)).clamp(0.0, 1.0);
            Pos2::new(x, r.bottom() - t * r.height())
        }).collect();
        // glow fill
        let mut fill = Vec::with_capacity(pts.len() * 2);
        for q in &pts {
            fill.push(Shape::line_segment([*q, Pos2::new(q.x, r.bottom())], Stroke::new(r.width() / n as f32 + 0.5, Color32::from_rgba_unmultiplied(79, 209, 232, 22))));
        }
        p.extend(fill);
        p.add(Shape::line(pts, Stroke::new(1.3, GREEN)));
    }
    for (f, c) in markers {
        let x = r.left() + ((f - (center - span / 2.0)) / span) as f32 * r.width();
        if x >= r.left() && x <= r.right() {
            p.line_segment([Pos2::new(x, r.top()), Pos2::new(x, r.bottom())], Stroke::new(1.0, *c));
        }
    }
    let mut out = None;
    if let Some(h) = resp.hover_pos() {
        let f = center - span / 2.0 + span * ((h.x - r.left()) / r.width()) as f64;
        p.line_segment([Pos2::new(h.x, r.top()), Pos2::new(h.x, r.bottom())], Stroke::new(1.0, CYAN));
        let i = (((h.x - r.left()) / r.width()) * row.len() as f32) as usize;
        let lvl = row.get(i).copied().unwrap_or(0.0);
        p.text(Pos2::new(h.x + 6.0, r.top() + 4.0), Align2::LEFT_TOP, format!("{} {:.1} dB", fmt_freq(f), lvl), FontId::monospace(11.0), CYAN);
        if resp.clicked() { out = Some(f); }
    }
    out
}

pub fn waterfall(ui: &mut egui::Ui, tex: &Option<egui::TextureHandle>, height: f32) {
    let (resp, p) = ui.allocate_painter(Vec2::new(ui.available_width(), height), Sense::hover());
    frame_rect(&p, resp.rect);
    if let Some(t) = tex {
        p.image(t.id(), resp.rect.shrink(1.0), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    } else {
        p.text(resp.rect.center(), Align2::CENTER_CENTER, "— NO SIGNAL DATA —", FontId::monospace(12.0), GREEN_DARK);
    }
}

pub fn sparkline(ui: &mut egui::Ui, row: &[f32], size: Vec2) -> egui::Response {
    let (resp, p) = ui.allocate_painter(size, Sense::click());
    let r = resp.rect;
    p.rect_filled(r, 0.0, BG);
    p.rect_stroke(r, 0.0, Stroke::new(1.0, if resp.hovered() { GREEN } else { GREEN_DARK }), StrokeKind::Inside);
    if row.len() > 2 {
        let row = crate::dsp::decimate_row(row, size.x as usize);
        let floor = crate::dsp::noise_floor(&row);
        let max = row.iter().cloned().fold(f32::MIN, f32::max).max(floor + 15.0);
        let n = row.len();
        let pts: Vec<Pos2> = row.iter().enumerate().map(|(i, v)| {
            let t = ((v - (floor - 3.0)) / (max - floor + 3.0)).clamp(0.0, 1.0);
            Pos2::new(r.left() + r.width() * i as f32 / (n - 1) as f32, r.bottom() - 1.0 - t * (r.height() - 2.0))
        }).collect();
        p.add(Shape::line(pts, Stroke::new(1.0, GREEN)));
    } else {
        p.text(r.center(), Align2::CENTER_CENTER, "· · · · ·", FontId::monospace(10.0), GREEN_DARK);
    }
    resp
}

/// Radar scope of aircraft around the station (north up).
pub struct RadarMap<'a> {
    pub tiles: &'a crate::map::MapTiles,
    pub cache: &'a mut crate::map::ShapeCache,
    pub opacity: f32,
    pub labels: bool,
}

/// User interaction with the radar.
#[derive(Default)]
pub struct RadarInput {
    pub clicked: Option<u32>,
    /// new view center after a drag (lat, lon)
    pub pan_to: Option<(f64, f64)>,
    /// multiply range by this (scroll zoom)
    pub zoom: Option<f32>,
    pub reset: bool,
}

/// Radar scope (north up) centered on `view` (lat, lon); range rings are measured from the station.
#[allow(clippy::too_many_arguments)]
pub fn radar(ui: &mut egui::Ui, planes: &[&Aircraft], station: (f64, f64), view: (f64, f64), range_km: f32, t: f64, selected: Option<u32>, map: Option<RadarMap>, side: f32, marks: &std::collections::HashSet<u32>) -> RadarInput {
    let (resp, p) = ui.allocate_painter(Vec2::splat(side), Sense::click_and_drag());
    let r = resp.rect;
    let c = r.center();
    let rad = side / 2.0 - 14.0;
    let (vlat, vlon) = view;
    let kmpp = range_km / rad;
    let proj = |lat: f64, lon: f64| -> Pos2 {
        let dx = (lon - vlon) * 111.32 * vlat.to_radians().cos();
        let dy = (lat - vlat) * 110.57;
        c + Vec2::new(dx as f32, -dy as f32) / kmpp
    };
    let mut input = RadarInput::default();
    // interactions
    if resp.dragged() {
        let d = resp.drag_delta();
        let dlon = -(d.x * kmpp) as f64 / (111.32 * vlat.to_radians().cos());
        let dlat = (d.y * kmpp) as f64 / 110.57;
        input.pan_to = Some((vlat + dlat, vlon + dlon));
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.5 {
            input.zoom = Some((-scroll * 0.002).exp());
        }
    }
    if resp.double_clicked() {
        input.reset = true;
    }
    p.rect_filled(r, 0.0, BG);
    p.circle_filled(c, rad, Color32::from_rgb(14, 17, 23));
    let mut map_status = None;
    if let Some(m) = map {
        let (shapes, labels) = crate::map::shapes(m.tiles, m.cache, r, rad, vlat, vlon, range_km, m.opacity, m.labels);
        let pc = p.with_clip_rect(r);
        pc.extend(shapes);
        crate::map::paint_labels(&pc, &labels);
        map_status = Some((m.cache.tiles_ready, m.cache.tiles_total));
    }
    let st = proj(station.0, station.1);
    // range rings around the station
    let pc = p.with_clip_rect(r);
    let ring_km = nice_step(range_km / 2.0);
    for i in 1..=8 {
        let km = ring_km * i as f32;
        let rr = km / kmpp;
        if rr > rad * 2.5 { break; }
        pc.circle_stroke(st, rr, Stroke::new(1.0, GRID));
        pc.text(Pos2::new(st.x + 3.0, st.y - rr + 2.0), Align2::LEFT_TOP, format!("{km:.0}km"), FontId::monospace(9.5), GREEN_DIM);
    }
    pc.line_segment([Pos2::new(st.x - rad * 3.0, st.y), Pos2::new(st.x + rad * 3.0, st.y)], Stroke::new(1.0, GRID));
    pc.line_segment([Pos2::new(st.x, st.y - rad * 3.0), Pos2::new(st.x, st.y + rad * 3.0)], Stroke::new(1.0, GRID));
    // rotating sweep from the station
    let sweep = (t * 1.2) % std::f64::consts::TAU;
    for k in 0..24 {
        let a = sweep as f32 - k as f32 * 0.025;
        let d = Vec2::new(a.sin(), -a.cos());
        let alpha = (120.0 * (1.0 - k as f32 / 24.0)) as u8;
        pc.line_segment([st, st + d * rad * 2.0], Stroke::new(2.0, Color32::from_rgba_unmultiplied(79, 209, 232, alpha / 3)));
    }
    pc.circle_filled(st, 3.5, AMBER);
    pc.text(st + Vec2::new(5.0, 5.0), Align2::LEFT_TOP, "YOU", FontId::monospace(9.0), AMBER);
    let click_pos = if resp.clicked() { resp.interact_pointer_pos() } else { None };
    for a in planes {
        let (Some(lat), Some(lon)) = (a.lat, a.lon) else { continue };
        let pos = proj(lat, lon);
        if (pos - c).length() > rad { continue; }
        let age = a.last_seen.map(|x| x.elapsed().as_secs_f32()).unwrap_or(999.0);
        let stale = age > 60.0;
        let col = if Some(a.icao) == selected { CYAN } else if matches!(a.squawk, Some(7500 | 7600 | 7700)) { RED } else if stale { GREEN_DARK.gamma_multiply(1.6) } else if age > 20.0 { GREEN_DIM } else { GREEN };
        if a.trail.len() > 1 {
            let pts: Vec<Pos2> = a.trail.iter().map(|(la, lo)| proj(*la, *lo)).collect();
            pc.add(Shape::line(pts, Stroke::new(1.0, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), if stale { 40 } else { 90 }))));
        }
        if stale {
            pc.circle_stroke(pos, 3.0, Stroke::new(1.0, col));
        } else {
            let trk = a.track.unwrap_or(0.0).to_radians();
            let fwd = Vec2::new(trk.sin(), -trk.cos());
            let side_v = Vec2::new(fwd.y, -fwd.x);
            let tri = vec![pos + fwd * 8.0, pos - fwd * 5.0 + side_v * 5.0, pos - fwd * 5.0 - side_v * 5.0];
            pc.add(Shape::convex_polygon(tri, Color32::TRANSPARENT, Stroke::new(1.5, col)));
            if let Some(gs) = a.gs_kt {
                pc.line_segment([pos, pos + fwd * (gs / 25.0).min(30.0) + fwd * 8.0], Stroke::new(1.0, col));
            }
        }
        let label = if a.callsign.is_empty() { format!("{:06X}", a.icao) } else { a.callsign.clone() };
        let alt = a.alt_ft.map(|x| format!("FL{:03}", x / 100)).unwrap_or_default();
        pc.text(pos + Vec2::new(9.0, -9.0), Align2::LEFT_BOTTOM, label, FontId::monospace(10.5), col);
        if marks.contains(&a.icao) {
            // has ACARS messages: small envelope-ish square left of the label
            let m = egui::Rect::from_center_size(pos + Vec2::new(-10.0, -10.0), Vec2::new(7.0, 5.0));
            pc.rect_filled(m, 1.0, MAGENTA);
        }
        if !stale { pc.text(pos + Vec2::new(9.0, -9.0), Align2::LEFT_TOP, alt, FontId::monospace(9.5), GREEN_DIM); }
        if let Some(cp) = click_pos {
            if (cp - pos).length() < 14.0 { input.clicked = Some(a.icao); }
        }
    }
    // mask outside the scope circle
    let outer = side * 0.75;
    let mut mesh = egui::Mesh::default();
    let n = 128u32;
    for i in 0..=n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        let d = Vec2::new(a.cos(), a.sin());
        mesh.colored_vertex(c + d * (rad + 0.5), BG);
        mesh.colored_vertex(c + d * outer, BG);
        if i < n {
            let k = i * 2;
            mesh.add_triangle(k, k + 1, k + 2);
            mesh.add_triangle(k + 1, k + 3, k + 2);
        }
    }
    pc.add(Shape::mesh(mesh));
    p.circle_stroke(c, rad, Stroke::new(1.0, GREEN_DIM));
    for deg in (0..360).step_by(30) {
        let a = (deg as f32).to_radians();
        let d = Vec2::new(a.sin(), -a.cos());
        p.line_segment([c + d * rad * 0.97, c + d * rad], Stroke::new(1.0, GREEN_DIM));
        if deg % 90 == 0 {
            let lbl = ["N", "E", "S", "W"][deg / 90];
            p.text(c + d * (rad + 8.0), Align2::CENTER_CENTER, lbl, FontId::monospace(11.0), GREEN);
        }
    }
    p.text(r.right_top() + Vec2::new(-4.0, 2.0), Align2::RIGHT_TOP, format!("radius {range_km:.0} km"), FontId::monospace(10.0), GREEN_DIM);
    p.text(r.left_top() + Vec2::new(4.0, 2.0), Align2::LEFT_TOP, "drag: move · scroll: zoom · double-click: re-center", FontId::monospace(9.5), GREEN_DARK.gamma_multiply(1.8));
    if let Some((ready, total)) = map_status {
        p.text(r.left_bottom() + Vec2::new(2.0, -2.0), Align2::LEFT_BOTTOM, crate::map::ATTRIBUTION, FontId::monospace(9.0), GREEN_DIM);
        if ready < total {
            p.text(r.right_bottom() + Vec2::new(-2.0, -2.0), Align2::RIGHT_BOTTOM, format!("map {ready}/{total} tiles…"), FontId::monospace(9.5), AMBER);
        }
    }
    input
}

fn nice_step(x: f32) -> f32 {
    let p = 10f32.powf(x.max(1.0).log10().floor());
    let m = x / p;
    (if m < 1.5 { 1.0 } else if m < 3.5 { 2.5 } else if m < 7.5 { 5.0 } else { 10.0 }) * p
}

/// Simple line trace with min/max labels.
pub fn trace(ui: &mut egui::Ui, data: &[f32], height: f32, col: Color32, label: &str, unit: &str) {
    let (resp, p) = ui.allocate_painter(Vec2::new(ui.available_width(), height), Sense::hover());
    let r = resp.rect;
    frame_rect(&p, r);
    p.text(r.left_top() + Vec2::new(4.0, 2.0), Align2::LEFT_TOP, label, FontId::monospace(9.5), GREEN_DIM);
    if data.len() < 2 { return; }
    let lo = data.iter().cloned().fold(f32::MAX, f32::min);
    let hi = data.iter().cloned().fold(f32::MIN, f32::max);
    let span = (hi - lo).max(1e-6);
    let n = data.len();
    let pts: Vec<Pos2> = data.iter().enumerate().map(|(i, v)| {
        Pos2::new(r.left() + r.width() * i as f32 / (n - 1) as f32, r.bottom() - 3.0 - (v - lo) / span * (r.height() - 16.0))
    }).collect();
    p.add(Shape::line(pts, Stroke::new(1.0, col)));
    p.text(r.right_top() + Vec2::new(-4.0, 2.0), Align2::RIGHT_TOP, format!("{hi:.1}{unit}"), FontId::monospace(9.0), GREEN_DIM);
    p.text(r.right_bottom() + Vec2::new(-4.0, -2.0), Align2::RIGHT_BOTTOM, format!("{lo:.1}{unit}"), FontId::monospace(9.0), GREEN_DIM);
}

/// Small "(?)" marker with an explanation tooltip.
pub fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new("(?)").color(CYAN).size(10.5)).on_hover_text(text);
}

pub fn constellation(ui: &mut egui::Ui, pts: &[Complex32], side: f32, lock: f32) {
    let (resp, p) = ui.allocate_painter(Vec2::splat(side), Sense::hover());
    let r = resp.rect;
    frame_rect(&p, r);
    let c = r.center();
    p.line_segment([Pos2::new(r.left(), c.y), Pos2::new(r.right(), c.y)], Stroke::new(1.0, GRID));
    p.line_segment([Pos2::new(c.x, r.top()), Pos2::new(c.x, r.bottom())], Stroke::new(1.0, GRID));
    let s = side * 0.33;
    for q in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        p.circle_stroke(c + Vec2::new(q.0 * s * 0.707, q.1 * s * 0.707), 6.0, Stroke::new(1.0, GREEN_DARK));
    }
    let col = if lock > 0.6 { GREEN } else if lock > 0.35 { AMBER } else { RED };
    let n = pts.len();
    for (i, z) in pts.iter().enumerate() {
        let pos = c + Vec2::new(z.re.clamp(-1.4, 1.4) * s, -z.im.clamp(-1.4, 1.4) * s);
        let a = (40.0 + 200.0 * i as f32 / n.max(1) as f32) as u8;
        p.circle_filled(pos, 1.3, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), a));
    }
    p.text(r.left_top() + Vec2::new(4.0, 3.0), Align2::LEFT_TOP, "I/Q", FontId::monospace(10.0), GREEN_DIM);
}

/// Polar sky plot (zenith center, horizon edge) of satellites: (name, az, el, color).
pub fn skyplot(ui: &mut egui::Ui, sats: &[(String, f64, f64, Color32)], track: &[(f64, f64)], side: f32) {
    let (resp, p) = ui.allocate_painter(Vec2::splat(side), Sense::hover());
    let r = resp.rect;
    let c = r.center();
    let rad = side / 2.0 - 12.0;
    p.rect_filled(r, 0.0, BG);
    for el in [0.0, 30.0, 60.0] {
        p.circle_stroke(c, rad * (1.0 - el / 90.0), Stroke::new(1.0, GRID));
    }
    for (i, l) in ["N", "E", "S", "W"].iter().enumerate() {
        let a = (i as f32 * 90.0).to_radians();
        p.text(c + Vec2::new(a.sin(), -a.cos()) * (rad + 7.0), Align2::CENTER_CENTER, *l, FontId::monospace(10.0), GREEN_DIM);
    }
    let proj = |az: f64, el: f64| -> Pos2 {
        let rr = rad * (1.0 - (el.max(0.0) / 90.0) as f32);
        let a = (az as f32).to_radians();
        c + Vec2::new(a.sin(), -a.cos()) * rr
    };
    if track.len() > 1 {
        p.add(Shape::line(track.iter().filter(|t| t.1 >= 0.0).map(|(a, e)| proj(*a, *e)).collect(), Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 229, 255, 120))));
    }
    for (name, az, el, col) in sats {
        if *el < 0.0 { continue; }
        let pos = proj(*az, *el);
        p.circle_filled(pos, 4.0, *col);
        p.text(pos + Vec2::new(6.0, 0.0), Align2::LEFT_CENTER, name, FontId::monospace(10.0), *col);
    }
}

/// ASCII-style bar meter.
pub fn meter(ui: &mut egui::Ui, label: &str, frac: f32, text: &str, col: Color32) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).color(GREEN_DIM).size(11.5));
        let (r, p) = ui.allocate_painter(Vec2::new(150.0, 8.0), Sense::hover());
        p.rect_filled(r.rect, 3.0, GRID);
        let mut f = r.rect;
        f.set_width(r.rect.width() * frac.clamp(0.0, 1.0));
        p.rect_filled(f, 3.0, col);
        ui.label(egui::RichText::new(text).color(WHITE));
    });
}

/// Page title with a one-line description. `code` is kept for call-site compatibility and not shown.
pub fn header(ui: &mut egui::Ui, _code: &str, title: &str, sub: &str) {
    ui.label(egui::RichText::new(sentence_case(title)).font(super::theme::bold(19.0)).color(GREEN));
    ui.label(egui::RichText::new(sub).color(GREEN_DIM).size(12.5));
    ui.add_space(6.0);
}

/// "SPECTRUM ANALYSER" → "Spectrum analyser" (keeps acronyms like ADS-B, DVB-T, ISM).
pub fn sentence_case(s: &str) -> String {
    let keep = ["ADS-B", "DVB-T", "ISM", "RX", "TV", "FM", "AM", "NFM", "WFM", "LRPT", "IQ", "RDS", "UHF", "VHF", "MHz", "kHz", "GHz", "CNR", "AGC", "SNR", "QTH", "ID", "CTCSS", "POCSAG", "DMR", "ACARS", "AIS", "APRS", "HUNT", "EPG", "PMR446", "SatDump", "RTL-SDR", "(RDS)", "(QTH)", "(MHz)"];
    let small = ["ON", "OF", "TO", "IN", "AT", "BY", "OR", "AN", "A", "IS", "IT", "AS"];
    // the first word that has letters gets the capital (titles often start with ▶ or ●)
    let mut first = true;
    s.split(' ').map(|w| {
        let letters = w.chars().any(|c| c.is_alphabetic());
        let core = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
        let out = if !letters || keep.contains(&w) || keep.contains(&core) || w.chars().any(|c| c.is_ascii_digit())
            // already mixed case (a name like "Antena", "laSexta"): leave it alone
            || w.chars().any(|c| c.is_lowercase())
            // short all-caps words are acronyms (HD, TP, ID…), except a few English ones
            || (core.chars().count() <= 2 && !small.contains(&core)) {
            w.to_string()
        } else {
            let l = w.to_lowercase();
            if first { let mut c = l.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() } else { l }
        };
        if letters { first = false; }
        out
    }).collect::<Vec<_>>().join(" ")
}

/// Big START / STOP control. Returns Some(true) to start, Some(false) to stop.
pub fn start_stop(ui: &mut egui::Ui, running: bool, other: Option<&'static str>) -> Option<bool> {
    let (txt, fill, fg, stroke) = if running {
        ("■  Stop".to_string(), Color32::from_rgb(42, 20, 22), RED, RED)
    } else if let Some(o) = other {
        (format!("▶  Start (stops {})", sentence_case(o)), AMBER, Color32::from_rgb(26, 20, 8), AMBER)
    } else {
        ("▶  Start".to_string(), CYAN, Color32::from_rgb(6, 34, 42), CYAN)
    };
    let b = egui::Button::new(egui::RichText::new(txt).color(fg).font(super::theme::bold(14.0))).fill(fill).stroke(Stroke::new(1.0, stroke)).corner_radius(6.0).min_size(Vec2::new(120.0, 32.0));
    if ui.add(b).clicked() { Some(!running) } else { None }
}

pub fn panel_frame() -> egui::Frame {
    egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0, GRID)).corner_radius(8.0).inner_margin(12.0)
}

pub fn kv(ui: &mut egui::Ui, k: &str, v: impl Into<String>) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("{k:<10}")).color(GREEN_DIM));
        ui.label(egui::RichText::new(v.into()).color(WHITE));
    });
}

/// Scanner overview: one bar per channel (level when last visited), current position marked.
/// Returns the frequency of a clicked bar.
pub fn scan_strip(ui: &mut egui::Ui, levels: &[f32], start: f64, step: f64, cur: f64, squelch: f32) -> Option<f64> {
    let (resp, p) = ui.allocate_painter(Vec2::new(ui.available_width(), 46.0), Sense::click());
    let r = resp.rect;
    frame_rect(&p, r);
    let n = levels.len().max(1);
    let w = r.width() / n as f32;
    let y_of = |db: f32| r.bottom() - 2.0 - ((db + 90.0) / 80.0).clamp(0.0, 1.0) * (r.height() - 4.0);
    for (i, v) in levels.iter().enumerate() {
        if !v.is_finite() { continue; }
        let x = r.left() + i as f32 * w;
        let col = if *v > squelch { AMBER } else { GREEN_DIM };
        p.rect_filled(egui::Rect::from_min_max(Pos2::new(x, y_of(*v)), Pos2::new(x + w.max(1.0), r.bottom() - 1.0)), 0.0, col);
    }
    let sy = y_of(squelch);
    p.line_segment([Pos2::new(r.left(), sy), Pos2::new(r.right(), sy)], Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 60, 60, 120)));
    let ci = ((cur - start) / step).round() as f32;
    let cx = r.left() + (ci + 0.5) * w;
    p.line_segment([Pos2::new(cx, r.top()), Pos2::new(cx, r.bottom())], Stroke::new(2.0, CYAN));
    if let Some(pos) = resp.hover_pos() {
        let i = ((pos.x - r.left()) / w).floor().clamp(0.0, (n - 1) as f32);
        let f = start + i as f64 * step;
        let lv = levels.get(i as usize).copied().filter(|v| v.is_finite()).map(|v| format!("{v:.1} dB")).unwrap_or("not visited".into());
        resp.clone().on_hover_text(format!("{:.4} MHz · {lv}", f / 1e6));
    }
    if resp.clicked() {
        let pos = resp.interact_pointer_pos()?;
        let i = ((pos.x - r.left()) / w).floor().clamp(0.0, (n - 1) as f32);
        return Some(start + i as f64 * step);
    }
    None
}

/// Tuning knob: a slider spanning ±`span` MHz around the current frequency, so you can sweep
/// quickly by dragging. Recentres on the new frequency when released.
/// Returns true only when the user moved it (never by itself: egui's step rounding is not used,
/// because it re-snapped the value every frame and made the frequency creep).
pub fn tune_slider(ui: &mut egui::Ui, id_salt: &str, mhz: &mut f64, span: f64, step: f64, width: f32) -> bool {
    let id = egui::Id::unique(("tune", id_salt));
    let anchor: f64 = ui.data(|d| d.get_temp(id)).unwrap_or(*mhz);
    let lo = (anchor - span).max(24.0);
    let hi = (anchor + span).min(1766.0);
    let mut v = *mhz;
    let old = ui.spacing().slider_width;
    ui.spacing_mut().slider_width = width;
    let r = ui.add(egui::Slider::new(&mut v, lo..=hi).show_value(false).trailing_fill(false).handle_shape(egui::style::HandleShape::Rect { aspect_ratio: 0.5 }))
        .on_hover_text(format!("drag to tune ±{} — recentres when released", if span >= 1.0 { format!("{span:.0} MHz") } else { format!("{:.0} kHz", span * 1e3) }));
    ui.spacing_mut().slider_width = old;
    let active = r.dragged() || r.clicked();
    if r.dragged() { ui.data_mut(|d| d.insert_temp(id, anchor)); } else { ui.data_mut(|d| d.remove::<f64>(id)); }
    if active {
        let q = (v / step).round() * step;
        if (q - *mhz).abs() > step * 0.01 {
            *mhz = q;
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::sentence_case;

    #[test]
    fn sentence_case_keeps_names_and_acronyms() {
        assert_eq!(sentence_case("BAND SWEEP"), "Band sweep");
        assert_eq!(sentence_case("LIVE · UHF 30 · 546 MHz"), "Live · UHF 30 · 546 MHz");
        assert_eq!(sentence_case("▶ Antena 3 HD"), "▶ Antena 3 HD");
        assert_eq!(sentence_case("CHANNELS ON UHF 30 (4)"), "Channels on UHF 30 (4)");
        assert_eq!(sentence_case("STATION INFO (RDS)"), "Station info (RDS)");
        assert_eq!(sentence_case("ADS-B SKY SCANNER"), "ADS-B sky scanner");
    }
}
