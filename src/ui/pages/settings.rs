use super::*;

pub fn settings(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "10", "Settings", format!("saved to {}", crate::config::Config::path().display()).as_str());
    let c = &mut app.cfg_edit;
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, "Source");
            ui.checkbox(&mut c.simulate, "Simulator (no hardware: a synthetic RF world)");
            ui.checkbox(&mut c.spawn_rtl_tcp, "spawn local rtl_tcp (uncheck to use a remote server)");
            ui.horizontal(|ui| { ui.label("rtl_tcp host"); ui.text_edit_singleline(&mut c.rtl_tcp_host); });
            ui.horizontal(|ui| { ui.label("port"); ui.add(egui::DragValue::new(&mut c.rtl_tcp_port)); ui.label("device #"); ui.add(egui::DragValue::new(&mut c.device_index).range(0..=8)); });
            ui.horizontal(|ui| { ui.label("ppm correction"); ui.add(egui::DragValue::new(&mut c.ppm).range(-200..=200)); });
            ui.checkbox(&mut c.bias_tee, "bias-tee (RTL-SDR Blog v3/v4: powers LNA / active antenna)");
        });
        ui.add_space(6.0);
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, "Station location");
            ui.horizontal(|ui| { ui.label("lat"); ui.add(egui::DragValue::new(&mut c.station_lat).range(-90.0..=90.0).speed(0.001).fixed_decimals(4)); ui.label("lon"); ui.add(egui::DragValue::new(&mut c.station_lon).range(-180.0..=180.0).speed(0.001).fixed_decimals(4)); });
            ui.horizontal(|ui| { ui.label("altitude m"); ui.add(egui::DragValue::new(&mut c.station_alt_m).range(-100.0..=5000.0)); });
            ui.label(RichText::new("used for ADS-B range/bearing, CPR decoding and satellite passes").color(GREEN_DIM).size(10.5));
        });
        ui.add_space(6.0);
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, "Map and storage");
            ui.horizontal(|ui| { ui.label("map source"); ui.text_edit_singleline(&mut c.map_tilejson); });
            ui.label(RichText::new("TileJSON URL or .../{z}/{x}/{y}.pbf template (OpenMapTiles schema). Restart to apply.").color(GREEN_DIM).size(10.5));
            ui.horizontal(|ui| {
                ui.label("data dir");
                let mut s = c.data_dir.display().to_string();
                if ui.text_edit_singleline(&mut s).changed() { c.data_dir = s.into(); }
            });
        });

        let ui = &mut cols[1];
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, "External tools");
            for (name, what, path, hint) in &app.tools {
                ui.horizontal(|ui| {
                    match path {
                        Some(_) => ui.label(RichText::new("● found  ").color(OK).size(12.0)),
                        None => ui.label(RichText::new("● missing").color(RED).size(12.0)),
                    };
                    ui.label(RichText::new(format!("{name:<10}")).font(mono(12.5)).color(WHITE));
                    ui.label(RichText::new(what).color(GREEN_DIM).size(11.0));
                });
                if path.is_none() { ui.label(RichText::new(format!("           → {hint}")).color(AMBER).size(11.0)); }
            }
            ui.horizontal(|ui| { ui.label("satdump bin"); ui.text_edit_singleline(&mut c.satdump_bin); });
            ui.horizontal(|ui| { ui.label("rtl_433 bin"); ui.text_edit_singleline(&mut c.rtl_433_bin); });
            if ui.button("re-check").clicked() { app.tools = crate::ui::app::check_tools(c); }
            ui.add_space(4.0);
            ui.label(RichText::new("If the dongle is busy: `sudo rmmod dvb_usb_rtl28xxu` (or blacklist it) — the DVB-T kernel driver grabs RTL2832U sticks.").color(GREEN_DIM).size(10.5));
        });
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.add(egui::Button::new(RichText::new("Save & apply").color(ON_ACCENT).strong()).fill(CYAN)).clicked() {
            let was_sim = app.engine.cfg.simulate;
            if was_sim != app.cfg_edit.simulate {
                // real and simulated signals live in separate folders: swap the lists
                let old_dir = app.engine.cfg.store_dir();
                let new_dir = app.cfg_edit.store_dir();
                let mut s = app.engine.shared.lock();
                s.discoveries.save(&old_dir);
                s.discoveries = Default::default();
                s.discoveries.load(&new_dir);
                s.stations.clear();
                s.load_stations(&new_dir);
            }
            app.engine.cfg = app.cfg_edit.clone();
            match app.cfg_edit.save() {
                Ok(_) => crate::okay!("config", "saved — applies to the next START"),
                Err(e) => crate::error!("config", "save failed: {e}"),
            }
            if was_sim != app.cfg_edit.simulate { crate::warn!("config", "source changed → restart the active mode"); }
            app.engine.reload_orbits(false);
        }
        if ui.button("revert").clicked() { app.cfg_edit = app.engine.cfg.clone(); }
    });
}

// ---------------------------------------------------------------------------------------
// DVB-T TV
