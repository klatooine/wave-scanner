use super::*;

pub fn ism(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "06", "ISM sensors", "weather stations, tyre-pressure sensors, doorbells, remotes, meters — 200+ device types decoded by rtl_433");
    let have = crate::sdr::which(&app.engine.cfg.rtl_433_bin).is_some();
    if !have {
        egui::Frame::new().fill(PANEL2).stroke(egui::Stroke::new(1.0, AMBER)).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("rtl_433 is not installed. This page needs it; it's in the Arch repos:").color(AMBER));
            ui.horizontal(|ui| {
                ui.label(RichText::new("  sudo pacman -S rtl_433").color(WHITE).monospace().size(15.0));
                if ui.small_button("copy").clicked() { ui.ctx().copy_text("sudo pacman -S rtl_433".into()); }
                if ui.small_button("re-check").clicked() { app.tools = crate::ui::app::check_tools(&app.engine.cfg); }
            });
        });
        ui.add_space(6.0);
    }
    let running = app.engine.is_running(ModeKind::Ism);
    ui.horizontal_wrapped(|ui| {
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Ism)) {
            if go { app.start(StartParams::Ism(modes::ism::Params { freq_hz: app.ism.freq_mhz * 1e6 })); } else { app.engine.stop(); }
        }
        ui.label(caps("Band"));
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (f, tip) in [(433.92, "cheap weather stations, remotes, doorbells, car keys"), (868.3, "smart-home, alarms, utility meters (Europe)"), (868.95, "wireless M-Bus meters"), (315.0, "US / Asian devices, some TPMS")] {
                    if seg(ui, app.ism.freq_mhz == f, &format!("{f} MHz")).on_hover_text(tip).clicked() { app.ism.freq_mhz = f; }
                }
            });
            ui.add(egui::DragValue::new(&mut app.ism.freq_mhz).range(24.0..=1766.0).speed(0.01).fixed_decimals(3).suffix(" MHz"));
            widgets::tune_slider(ui, "ism", &mut app.ism.freq_mhz, 2.0, 0.005, 120.0);
        });
        if ui.small_button("clear").clicked() {
            let mut s = app.engine.shared.lock();
            s.ism.devices.clear();
            s.ism.events.clear();
        }
    });
    weather_stations(app, ui);
    let (devs, evs) = {
        let s = app.engine.shared.lock();
        (s.ism.devices.values().cloned().collect::<Vec<_>>(), s.ism.events.iter().take(200).cloned().collect::<Vec<_>>())
    };
    ui.add_space(6.0);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        section(ui, &format!("Devices heard ({})", devs.len()));
        egui::Grid::new("ism_dev").striped(true).spacing(Vec2::new(12.0, 3.0)).show(ui, |ui| {
            for h in ["MODEL", "ID", "PACKETS", "LAST", "READINGS"] { ui.label(caps(h)); }
            ui.end_row();
            for d in &devs {
                ui.label(RichText::new(&d.model).font(bold(13.0)));
                ui.label(RichText::new(&d.id).font(mono(12.5)).color(WHITE));
                ui.label(RichText::new(d.count.to_string()).color(WHITE));
                ui.label(RichText::new(&d.last).color(GREEN_DIM));
                let r: Vec<String> = d.fields.iter().filter(|(k, _)| !matches!(k.as_str(), "rssi" | "snr" | "noise" | "mod" | "freq" | "freq1" | "freq2")).map(|(k, v)| format!("{k}={v}")).collect();
                ui.label(RichText::new(truncate(&r.join("  "), 140)).color(WHITE).size(11.5));
                ui.end_row();
            }
        });
        if devs.is_empty() { note(ui, if running { "waiting for transmissions… most sensors send every 30–60 s" } else { "Press Start." }); }
    });
    ui.add_space(6.0);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        section(ui, "Raw events");
        for e in &evs {
            ui.label(RichText::new(format!("{} {:<22} #{:<10} {}", e.time, truncate(&e.model, 22), truncate(&e.id, 10), e.summary)).font(mono(11.5)).color(TEXT));
        }
    });
}

/// Cards for the weather stations heard (kept across restarts), with the last 24 h of temperature.
fn weather_stations(app: &mut App, ui: &mut egui::Ui) {
    let mut st: Vec<(String, crate::modes::ism::WxStation)> = app.engine.shared.lock().ism.stations.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    if st.is_empty() { return; }
    let now = chrono::Utc::now().timestamp();
    st.sort_by_key(|(_, s)| -s.last);
    ui.add_space(6.0);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        section(ui, &format!("Weather stations ({})", st.len()));
        note(ui, &format!("temperature, humidity, wind and rain from 433/868 MHz sensors nearby (yours or the neighbours'). Kept in {}/ism/ — one CSV per station.", app.engine.cfg.store_dir().display()));
        let mut forget = None;
        ui.horizontal_wrapped(|ui| {
            for (key, s) in &st {
                egui::Frame::new().fill(BG).stroke(egui::Stroke::new(1.0, GRID)).corner_radius(6.0).inner_margin(10.0).show(ui, |ui| ui.vertical(|ui| {
                    ui.set_width(260.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(s.temp_c.map(|t| format!("{t:.1} °C")).unwrap_or_else(|| "—".into())).font(bold(22.0)).color(WHITE));
                        if let Some(h) = s.humidity { ui.label(RichText::new(format!("{h:.0} %")).size(16.0).color(CYAN)); }
                    });
                    let rest: Vec<String> = s.summary().split(" · ").filter(|x| !x.ends_with("°C") && !x.ends_with(" %")).map(|x| x.to_string()).collect();
                    if !rest.is_empty() { ui.add(egui::Label::new(RichText::new(rest.join(" · ")).size(12.0).color(TEXT)).wrap()); }
                    temp_chart(ui, &s.history, now);
                    let age = now - s.last;
                    let ago = if age < 120 { format!("{age} s ago") } else if age < 7200 { format!("{} min ago", age / 60) } else { format!("{} h ago", age / 3600) };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{} #{}{} · {} · {} pkts{}", s.model, s.id, if s.channel.is_empty() { String::new() } else { format!(" ch {}", s.channel) }, ago, s.packets,
                            match s.battery_ok { Some(false) => " · battery low", _ => "" })).size(10.5).color(GREEN_DIM));
                    });
                    if ui.small_button("forget").on_hover_text("remove this station from the list").clicked() { forget = Some(key.clone()); }
                }));
            }
        });
        if let Some(k) = forget {
            let dir = app.engine.cfg.store_dir();
            let mut s = app.engine.shared.lock();
            s.ism.stations.remove(&k);
            s.ism.save_stations(&dir);
        }
    });
}

fn temp_chart(ui: &mut egui::Ui, h: &std::collections::VecDeque<(i64, f32, Option<f32>)>, now: i64) {
    let (resp, p) = ui.allocate_painter(Vec2::new(ui.available_width(), 46.0), egui::Sense::hover());
    let r = resp.rect;
    p.rect_filled(r, 3.0, PANEL2);
    if h.len() < 2 {
        p.text(r.center(), egui::Align2::CENTER_CENTER, "24 h chart fills in as readings arrive", egui::FontId::proportional(10.5), GREEN_DARK);
        return;
    }
    let (lo, hi) = h.iter().fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x.1), b.max(x.1)));
    let (lo, hi) = if hi - lo < 2.0 { ((lo + hi) / 2.0 - 1.0, (lo + hi) / 2.0 + 1.0) } else { (lo, hi) };
    let pts: Vec<egui::Pos2> = h.iter().map(|(t, v, _)| {
        let x = r.left() + r.width() * (1.0 - ((now - t) as f32 / 86_400.0).clamp(0.0, 1.0));
        let y = r.bottom() - 4.0 - (v - lo) / (hi - lo) * (r.height() - 8.0);
        egui::pos2(x, y)
    }).collect();
    p.add(egui::Shape::line(pts, egui::Stroke::new(1.5, AMBER)));
    p.text(r.left_top() + Vec2::new(4.0, 2.0), egui::Align2::LEFT_TOP, format!("{hi:.1}°"), egui::FontId::monospace(9.5), GREEN_DIM);
    p.text(r.left_bottom() + Vec2::new(4.0, -2.0), egui::Align2::LEFT_BOTTOM, format!("{lo:.1}° · 24 h"), egui::FontId::monospace(9.5), GREEN_DIM);
    if resp.hovered() {
        if let Some(pos) = resp.hover_pos() {
            let t = now - ((1.0 - (pos.x - r.left()) / r.width()) * 86_400.0) as i64;
            if let Some(x) = h.iter().min_by_key(|x| (x.0 - t).abs()) {
                let when = chrono::DateTime::from_timestamp(x.0, 0).map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
                resp.on_hover_text(format!("{when}: {:.1} °C{}", x.1, x.2.map(|h| format!(", {h:.0} %")).unwrap_or_default()));
            }
        }
    }
}
