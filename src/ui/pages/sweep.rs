use super::*;

pub fn sweep(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "02", "BAND SWEEP", "hops the tuner across a wide range and stitches a panorama — find where the activity is");
    let running = app.engine.is_running(ModeKind::Sweep);
    ui.horizontal_wrapped(|ui| {
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Sweep)) {
            if go {
                app.start(StartParams::Sweep(modes::sweep::Params { start_hz: app.sweep.start_mhz * 1e6, end_hz: app.sweep.end_mhz * 1e6, bin_hz: app.sweep.bin_khz * 1e3, interval_s: app.sweep.interval }));
            } else { app.engine.stop(); }
        }
        ui.separator();
        ui.add_enabled_ui(!running, |ui| {
            ui.add(egui::DragValue::new(&mut app.sweep.start_mhz).range(24.0..=1760.0).speed(0.5).prefix("from ").suffix(" MHz"));
            widgets::tune_slider(ui, "sw0", &mut app.sweep.start_mhz, 20.0, 0.1, 90.0);
            ui.add(egui::DragValue::new(&mut app.sweep.end_mhz).range(25.0..=1766.0).speed(0.5).prefix("to ").suffix(" MHz"));
            widgets::tune_slider(ui, "sw1", &mut app.sweep.end_mhz, 20.0, 0.1, 90.0);
            ui.add(egui::DragValue::new(&mut app.sweep.bin_khz).range(1.0..=1000.0).prefix("resolution ").suffix(" kHz"));
            let groups = vec![
                ("COMMON", vec![("FM radio", 87.5, 108.0), ("Airband", 108.0, 137.0), ("VHF 136–174", 136.0, 174.0), ("UHF 400–470", 400.0, 470.0)]),
                ("WIDE", vec![("ISM 863–870", 863.0, 870.0), ("TV (TDT) 470–694", 470.0, 694.0), ("Everything 24–1700", 24.0, 1700.0)]),
            ];
            if let Some((a, b)) = preset_menu(ui, "sweep_presets", &groups) {
                app.sweep.start_mhz = a;
                app.sweep.end_mhz = b;
                app.sweep.bin_khz = ((b - a) * 1e3 / 2000.0).max(5.0).round();
            }
        });
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("REFRESH").color(GREEN_DIM));
        let r = ui.add(egui::Slider::new(&mut app.sweep.interval, 0.0..=30.0).step_by(0.5).custom_formatter(|v, _| if v == 0.0 { "continuous".into() } else { format!("every {v:.1} s") }));
        if r.changed() { app.engine.send(Cmd::Interval(app.sweep.interval)); }
        hint(ui, "Pause between sweeps. 'continuous' sweeps as fast as the dongle can retune (~70 ms per 1.9 MHz hop).");
        ui.separator();
        gain_row(app, ui);
    });
    let (bins, peak, s0, s1, n, ms) = {
        let s = app.engine.shared.lock();
        (s.sweep.bins.clone(), s.sweep.peak_hold.clone(), s.sweep.start_hz, s.sweep.end_hz, s.sweep.sweeps, s.sweep.last_sweep_ms)
    };
    let floor = crate::dsp::noise_floor(&bins);
    let db = (floor - 8.0, floor + 45.0);
    let center = (s0 + s1) / 2.0;
    let span = s1 - s0;
    let row = crate::dsp::decimate_row(&bins, 2048);
    let pk = crate::dsp::decimate_row(&peak, 2048);
    note(ui, &format!("sweeps: {n}   one sweep takes {:.1} s   noise floor {floor:.1} dB   lower trace = peak hold (strongest level ever seen)", ms as f64 / 1e3));
    let h = (ui.available_height() * 0.30).clamp(160.0, 340.0);
    widgets::spectrum(ui, &row, center, span, db, h, &[]);
    if !pk.is_empty() && pk.iter().any(|v| *v > -119.0) {
        widgets::spectrum(ui, &pk, center, span, db, h * 0.45, &[]);
    }
    widgets::waterfall(ui, &app.sweep_tex, h);
    let peaks = crate::dsp::find_peaks(&bins, 10.0, bins.len() / 80 + 1, 20);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        section(ui, "STRONGEST ACTIVITY — click to open it in SPECTRUM");
        ui.horizontal_wrapped(|ui| {
            for (i, v) in peaks {
                let f = s0 + span * i as f64 / bins.len() as f64;
                let name = app.engine.shared.lock().station_name(f).cloned();
                let txt = format!("{:.3} MHz +{:.0}dB{}", f / 1e6, v - floor, name.map(|n| format!(" {n}")).unwrap_or_default());
                if ui.button(RichText::new(txt).color(WHITE)).on_hover_text(band_name(f)).clicked() {
                    app.spec.center_mhz = f / 1e6;
                    app.page = Page::Spectrum;
                }
            }
        });
    });
}

// ------------------------------------------------------------------ ADS-B
