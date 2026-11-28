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
