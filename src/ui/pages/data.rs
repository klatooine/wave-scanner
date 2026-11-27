use super::*;

pub fn data(app: &mut App, ui: &mut egui::Ui) {
    use crate::modes::data::Proto;
    widgets::header(ui, "07", "DIGITAL DATA DECODERS", "decode text & data that aircraft, ships, hams, pagers and digital radios transmit — all native, no external tools");
    let running = app.engine.is_running(ModeKind::Data);
    // protocol selector
    ui.horizontal_wrapped(|ui| {
        for p in Proto::ALL {
            let sel = app.data.proto == p;
            let b = egui::Button::new(RichText::new(format!(" {} ", p.name())).color(if sel { BG } else { GREEN }).size(14.0)).fill(if sel { GREEN } else { PANEL2 });
            if ui.add_enabled(!running || sel, b).on_hover_text(p.what()).clicked() { app.data.proto = p; }
        }
    });
    let p = app.data.proto;
    egui::Frame::new().fill(BG).stroke(egui::Stroke::new(1.0, GREEN_DARK)).inner_margin(6.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(format!("{} — {}", p.name(), p.what())).color(WHITE));
        note(ui, p.hint());
    });
    ui.horizontal_wrapped(|ui| {
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Data)) {
            if go {
                app.engine.shared.lock().data = Default::default();
                app.start(StartParams::Data(crate::modes::data::Params { proto: p, custom_hz: app.data.custom_mhz * 1e6, band: app.data.band }));
            } else { app.engine.stop(); }
        }
        ui.separator();
        if p == Proto::Hunt {
            ui.label(RichText::new("BAND").color(GREEN_DIM));
            egui::ComboBox::from_id_salt("huntband").selected_text(format!("{:.3}–{:.3} MHz", app.data.band.0 / 1e6, app.data.band.1 / 1e6)).show_ui(ui, |ui| {
                for (n, a, b) in crate::modes::data::HUNT_BANDS {
                    if ui.selectable_label(false, format!("{n}  ({a}–{b} MHz)")).clicked() { app.data.band = (a * 1e6, b * 1e6); }
                }
            });
            let (mut a, mut b) = (app.data.band.0 / 1e6, app.data.band.1 / 1e6);
            let ch = ui.add_enabled(!running, egui::DragValue::new(&mut a).range(24.0..=1766.0).speed(0.1).fixed_decimals(3).prefix("from ")).changed()
                | ui.add_enabled(!running, egui::DragValue::new(&mut b).range(24.0..=1766.0).speed(0.1).fixed_decimals(3).prefix("to ")).changed();
            if ch { app.data.band = (a * 1e6, b * 1e6); }
            hint(ui, "Hunting finds channels by energy, then listens ~3 s per MHz with the DMR and POCSAG decoders (longer where something decodes). Loops until you press STOP.");
        } else if matches!(p, Proto::Pocsag | Proto::Dmr) {
            ui.label(RichText::new("FREQUENCY").color(GREEN_DIM));
            ui.add_enabled(!running, egui::DragValue::new(&mut app.data.custom_mhz).range(24.0..=1766.0).speed(0.0125).fixed_decimals(5).suffix(" MHz"));
            ui.add_enabled_ui(!running, |ui| { widgets::tune_slider(ui, "data", &mut app.data.custom_mhz, 1.0, 0.00625, 140.0); });
            if let Some(c) = app.spec.cursor {
                if !running && ui.small_button(format!("use spectrum cursor {:.4}", c / 1e6)).clicked() { app.data.custom_mhz = c / 1e6; }
            }
        } else {
            ui.label(RichText::new(format!("channels: {}", p.channels(0.0).iter().map(|c| format!("{:.3}", c.0 / 1e6)).collect::<Vec<_>>().join(" · "))).color(GREEN_DIM));
            hint(ui, "Not a scan: it listens only on these fixed channels, all decoded at the same time from one 1.2 MHz capture. For POCSAG/DMR you give one frequency.");
        }
        ui.separator();
        gain_row(app, ui);
    });
    let (chans, msgs, ents, total) = {
        let s = app.engine.shared.lock();
        let ents: Vec<crate::state::DataEntity> = s.data.entities.values().cloned().collect();
        (s.data.channels.clone(), s.data.messages.iter().take(400).cloned().collect::<Vec<_>>(), ents, s.data.total)
    };
    if !chans.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for c in &chans {
                egui::Frame::new().fill(PANEL2).stroke(egui::Stroke::new(1.0, GREEN_DARK)).inner_margin(4.0).show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&c.label).color(CYAN).size(11.5));
                        widgets::meter(ui, "", ((c.level_db + 70.0) / 50.0).clamp(0.0, 1.0), &format!("{:.0} dB · {} msg", c.level_db, c.msgs), GREEN);
                    });
                });
            }
        });
    }
    ui.add_space(4.0);
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                section(ui, &format!("MESSAGES ({total})"));
                ui.add(egui::TextEdit::singleline(&mut app.data.filter).hint_text("filter…").desired_width(160.0));
                if ui.small_button("clear").clicked() { app.engine.shared.lock().data.messages.clear(); app.data.selected = None; }
            });
            let f = app.data.filter.to_lowercase();
            let max_chars = ((ui.available_width() - 270.0) / 7.3).max(20.0) as usize;
            egui::ScrollArea::vertical().id_salt("dmsgs").max_height(ui.available_height().max(260.0).min(520.0)).show(ui, |ui| {
                egui::Grid::new("dm").striped(true).spacing(Vec2::new(8.0, 2.0)).show(ui, |ui| {
                    for h in ["TIME", "PROTO", "FROM", "MESSAGE"] { ui.label(RichText::new(h).color(AMBER).size(11.0)); }
                    ui.end_row();
                    for (i, m) in msgs.iter().enumerate() {
                        if !f.is_empty() && !m.d.summary.to_lowercase().contains(&f) && !m.d.from.to_lowercase().contains(&f) { continue; }
                        let sel = app.data.selected == Some(i);
                        ui.label(RichText::new(time::hms(&m.time).split(' ').next().unwrap_or("").to_string()).color(GREEN_DIM).size(11.5)).on_hover_text(time::utc_tip(&m.time));
                        ui.label(RichText::new(m.d.proto).color(CYAN).size(11.5));
                        if ui.selectable_label(sel, RichText::new(truncate(&m.d.from, 14)).color(WHITE).size(11.5)).clicked() { app.data.selected = Some(i); }
                        ui.label(RichText::new(truncate(&m.d.summary, max_chars)).color(WHITE).size(11.5)).on_hover_text(&m.d.summary);
                        ui.end_row();
                    }
                });
                if msgs.is_empty() { note(ui, if running { "listening… messages appear here as they are decoded" } else { "pick a protocol and press START" }); }
            });
        });
        if let Some(m) = app.data.selected.and_then(|i| msgs.get(i)) {
            ui.add_space(6.0);
            widgets::panel_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    section(ui, &format!("{} from {}", m.d.proto, m.d.from));
                    if ui.small_button("copy").clicked() {
                        let mut t = format!("{} {} {:.4} MHz {}\n{}\n", time::hms(&m.time), m.d.proto, m.freq / 1e6, m.d.from, m.d.summary);
                        for (k, v) in &m.d.fields { t.push_str(&format!("{k}: {v}\n")); }
                        ui.ctx().copy_text(t);
                    }
                });
                ui.horizontal(|ui| {
                    note(ui, &time::hms(&m.time));
                    freq_link(app, ui, m.freq);
                });
                egui::Grid::new("dmd").spacing(Vec2::new(12.0, 1.0)).show(ui, |ui| {
                    for (k, v) in &m.d.fields { kvg(ui, k, v.clone()); ui.end_row(); }
                    if let Some((la, lo)) = m.d.pos {
                        let (dkm, brg) = crate::modes::adsb::dist_bearing(app.engine.cfg.station_lat, app.engine.cfg.station_lon, la, lo);
                        kvg(ui, "from you", format!("{dkm:.1} km at {brg:.0}° ({})", compass(brg))); ui.end_row();
                    }
                });
                if let Some((la, lo)) = m.d.pos {
                    ui.hyperlink_to("open position on OpenStreetMap", format!("https://www.openstreetmap.org/?mlat={la}&mlon={lo}#map=12/{la}/{lo}"));
                }
            });
        }
        let ui = &mut cols[1];
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if p == Proto::Hunt {
                hunt_panel(app, ui);
                return;
            }
            let kind = match p { Proto::Acars => "AIRCRAFT", Proto::Ais => "VESSELS", Proto::Aprs => "STATIONS", Proto::Pocsag => "PAGERS", Proto::Dmr => "TALKGROUPS / CALLS", Proto::Hunt => "CHANNELS FOUND" };
            section(ui, &format!("{kind} HEARD ({})", ents.len()));
            let max_chars = ((ui.available_width() - 400.0) / 7.3).max(12.0) as usize;
            egui::ScrollArea::vertical().id_salt("dents").max_height(520.0).show(ui, |ui| {
                egui::Grid::new("de").striped(true).spacing(Vec2::new(8.0, 2.0)).show(ui, |ui| {
                    for h in ["ID", "NAME", "MSGS", "DIST", "LAST", "LATEST"] { ui.label(RichText::new(h).color(AMBER).size(11.0)); }
                    ui.end_row();
                    let mut ents = ents.clone();
                    ents.sort_by(|a, b| b.last.cmp(&a.last));
                    for e in &ents {
                        let sel = app.data.sel_entity.as_deref() == Some(e.id.as_str());
                        if ui.selectable_label(sel, RichText::new(truncate(&e.id, 12)).color(CYAN).size(11.5)).on_hover_text("click for details").clicked() {
                            app.data.sel_entity = if sel { None } else { Some(e.id.clone()) };
                        }
                        ui.label(RichText::new(truncate(&e.name, 22)).color(WHITE).size(11.5));
                        ui.label(RichText::new(e.count.to_string()).color(WHITE).size(11.5));
                        ui.label(RichText::new(e.dist_km.map(|d| format!("{d:.0} km")).unwrap_or("·".into())).color(WHITE).size(11.5));
                        ui.label(RichText::new(time::ago(&e.last)).color(GREEN_DIM).size(11.5)).on_hover_text(format!("{}
first {}", time::hms(&e.last), time::hms(&e.first)));
                        ui.label(RichText::new(truncate(&e.last_summary, max_chars)).color(GREEN_DIM).size(11.5)).on_hover_text(&e.last_summary);
                        ui.end_row();
                    }
                });
            });
        });
        if let Some(e) = app.data.sel_entity.clone().and_then(|id| ents.iter().find(|e| e.id == id).cloned()) {
            ui.add_space(6.0);
            widgets::panel_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    section(ui, &format!("{} {}", e.proto, e.id));
                    if !e.name.is_empty() { ui.label(RichText::new(&e.name).color(WHITE)); }
                    if ui.small_button("close").clicked() { app.data.sel_entity = None; }
                });
                egui::Grid::new("ent").spacing(Vec2::new(12.0, 1.0)).show(ui, |ui| {
                    kvg(ui, "messages", e.count.to_string()); ui.end_row();
                    kvg(ui, "first heard", format!("{} ({})", time::hms(&e.first), time::ago(&e.first))); ui.end_row();
                    kvg(ui, "last heard", format!("{} ({})", time::hms(&e.last), time::ago(&e.last))); ui.end_row();
                    if let Some(d) = e.dist_km { kvg(ui, "distance", format!("{d:.1} km")); ui.end_row(); }
                });
                if let Some((la, lo)) = e.pos { ui.hyperlink_to("position on OpenStreetMap", format!("https://www.openstreetmap.org/?mlat={la}&mlon={lo}#map=12/{la}/{lo}")); }
                ui.label(RichText::new("ITS MESSAGES").color(GREEN_DIM).size(11.0));
                egui::ScrollArea::vertical().id_salt("entmsgs").max_height(220.0).show(ui, |ui| {
                    for m in msgs.iter().filter(|m| m.d.from == e.id).take(60) {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(time::hms(&m.time).split(' ').next().unwrap_or("").to_string()).color(GREEN_DIM).size(11.0));
                            freq_link(app, ui, m.freq);
                            ui.label(RichText::new(&m.d.summary).color(WHITE).size(11.5));
                        });
                    }
                });
            });
        }
    });
    if running {
        let (row, center, span) = { let s = app.engine.shared.lock(); (s.spectrum.row.clone(), s.spectrum.center_hz, s.spectrum.span_hz) };
        let marks: Vec<(f64, Color32)> = chans.iter().map(|c| (c.freq, AMBER)).collect();
        widgets::spectrum(ui, &row, center, span, (app.spec.db_min, app.spec.db_max), 130.0, &marks);
    }
}

// ------------------------------------------------------------------ ISM

pub(crate) fn hunt_panel(app: &mut App, ui: &mut egui::Ui) {
    let found: Vec<crate::state::HuntFinding> = app.engine.shared.lock().data.hunt.values().cloned().collect();
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            section(ui, &format!("CHANNELS FOUND ({})", found.len()));
            hint(ui, "Every narrow signal the hunt saw. TYPE is a blind analysis of the signal (levels, symbol rate). Click a row for details, raw bits and actions.");
            if ui.small_button("clear").clicked() { app.engine.shared.lock().data.hunt.clear(); app.data.sel_hunt = None; }
        });
        egui::ScrollArea::vertical().id_salt("hunt").max_height(300.0).show(ui, |ui| {
            egui::Grid::new("huntg").striped(true).spacing(Vec2::new(8.0, 2.0)).show(ui, |ui| {
                for h in ["FREQUENCY", "SNR", "WIDTH", "TYPE", "DECODED", "SEEN"] { ui.label(RichText::new(h).color(AMBER).size(11.0)); }
                ui.end_row();
                for f in &found {
                    let key = (f.freq / 100.0).round() as u64;
                    let sel = app.data.sel_hunt == Some(key);
                    let col = if !f.decoded.is_empty() { GREEN } else { WHITE };
                    if ui.selectable_label(sel, RichText::new(format!("{:.5}", f.freq / 1e6)).color(CYAN).size(11.5)).on_hover_text("click for details").clicked() {
                        app.data.sel_hunt = if sel { None } else { Some(key) };
                    }
                    ui.label(RichText::new(format!("{:.0} dB", f.snr_db)).color(col).size(11.5));
                    ui.label(RichText::new(format!("{:.1} kHz", f.bw_hz / 1e3)).color(col).size(11.5));
                    ui.label(RichText::new(truncate(&f.probe.kind, 24)).color(col).size(11.5));
                    ui.label(RichText::new(if f.decoded.is_empty() { "—".into() } else { f.decoded.iter().map(|(k, v)| format!("{k}×{v}")).collect::<Vec<_>>().join(" ") }).color(col).size(11.5));
                    ui.label(RichText::new(format!("{} · {}×", time::ago(&f.last), f.visits)).color(GREEN_DIM).size(11.0));
                    ui.end_row();
                }
            });
            if found.is_empty() { note(ui, "nothing yet — START a hunt; channels appear as they are found"); }
        });
    });
    let Some(f) = app.data.sel_hunt.and_then(|k| found.iter().find(|f| (f.freq / 100.0).round() as u64 == k)).cloned() else { return };
    ui.add_space(6.0);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            section(ui, "CHANNEL");
            freq_link(app, ui, f.freq);
            ui.label(RichText::new(band_name(f.freq)).color(GREEN_DIM).size(11.0));
            if ui.small_button("close").clicked() { app.data.sel_hunt = None; }
        });
        if let Some(ch) = channel_info(f.freq) { ui.label(RichText::new(ch).color(GREEN)); }
        ui.label(RichText::new(&f.probe.kind).color(AMBER).strong());
        ui.add(egui::Label::new(RichText::new(&f.probe.verdict).color(WHITE)).wrap());
        egui::Grid::new("hd").spacing(Vec2::new(12.0, 1.0)).show(ui, |ui| {
            kvg(ui, "signal", format!("{:.0} dB over noise · peak {:.0} dBFS · {:.1} kHz wide", f.snr_db, f.peak_db, f.bw_hz / 1e3)); ui.end_row();
            kvg(ui, "levels", match f.probe.levels { 0 => "—".into(), 1 => "continuous (analog)".into(), n => format!("{n} discrete frequency levels") }); ui.end_row();
            kvg(ui, "deviation", format!("±{:.2} kHz", f.probe.deviation_hz / 1e3)); ui.end_row();
            kvg(ui, "symbol rate", f.probe.baud.map(|b| format!("{b:.0} /s")).unwrap_or("—".into())); ui.end_row();
            kvg(ui, "analysed", format!("{:.1} s of signal", f.probe.active_s)); ui.end_row();
            kvg(ui, "seen", format!("{} times · first {} · last {}", f.visits, time::hms(&f.first), time::hms(&f.last))); ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("▶ listen").clicked() {
                app.radio.freq_mhz = f.freq / 1e6;
                app.radio.demod = Demod::Nfm;
                app.start(StartParams::Radio(modes::radio::Params { freq_hz: f.freq, demod: Demod::Nfm, squelch_db: app.radio.squelch, volume: app.radio.volume, scan: None }));
                app.page = Page::Radio;
            }
            for p in [modes::data::Proto::Dmr, modes::data::Proto::Pocsag] {
                if ui.button(format!("decode only this as {}", p.name())).on_hover_text("stop hunting and run the decoder continuously on this channel").clicked() {
                    app.data.proto = p;
                    app.data.custom_mhz = f.freq / 1e6;
                    app.start(StartParams::Data(modes::data::Params { proto: p, custom_hz: f.freq, band: app.data.band }));
                }
            }
        });
        if !f.samples.is_empty() {
            ui.label(RichText::new("DECODED HERE").color(GREEN_DIM).size(11.0));
            for l in f.samples.iter().rev().take(10) { ui.label(RichText::new(l).color(WHITE).size(11.5)); }
        }
        if !f.probe.bits.is_empty() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("RAW BITS ({} bytes, sliced at {:.0} sym/s)", f.probe.bits.len(), f.probe.baud.unwrap_or(0.0))).color(GREEN_DIM).size(11.0));
                if ui.small_button("copy hex").clicked() { ui.ctx().copy_text(f.probe.hex()); }
                hint(ui, "The demodulated bit stream as we sliced it, before any protocol decoding. Useful to look for repeating sync words or to feed other tools. 4-level signals use the DMR/P25 dibit mapping.");
            });
            egui::ScrollArea::vertical().id_salt("hex").max_height(160.0).show(ui, |ui| {
                ui.label(RichText::new(f.probe.hex()).monospace().color(GREEN).size(11.0));
            });
        }
    });
}
