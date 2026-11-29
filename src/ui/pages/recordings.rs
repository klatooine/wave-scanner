use super::*;
use crate::recordings::{Filter, Kind, QUICK_TAGS};
use crate::sched;

fn primary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(ON_ACCENT).strong()).fill(CYAN).corner_radius(6.0))
}

pub fn recordings(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "", "Recordings", "every airband call, voice transmission, satellite pass and Meteor capture the app saved: play, tag, filter");
    overnight(app, ui);
    ui.add_space(8.0);
    app.recs.refresh(10);
    let now = chrono::Local::now();
    // filters
    ui.horizontal_wrapped(|ui| {
        ui.label(caps("Search"));
        ui.add(egui::TextEdit::singleline(&mut app.rec_filter.text).hint_text("freq, AM, SO-50, tag, note…").desired_width(200.0));
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing.x = 0.0;
        if seg(ui, app.rec_filter.kind.is_none(), "All").clicked() { app.rec_filter.kind = None; }
        for k in Kind::ALL {
            if seg(ui, app.rec_filter.kind == Some(k), k.name()).clicked() { app.rec_filter.kind = Some(k); }
        }
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(8.0);
        for (i, n) in ["Any time", "Today", "Last night", "7 days"].iter().enumerate() {
            if seg(ui, app.rec_filter.when == i as u8, n).clicked() { app.rec_filter.when = i as u8; }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(caps("Min length"));
        ui.add(egui::Slider::new(&mut app.rec_filter.min_secs, 0.0..=30.0).suffix(" s").fixed_decimals(0));
        ui.label(caps("Tag"));
        let cur = app.rec_filter.tag.clone().unwrap_or_else(|| "any".into());
        egui::ComboBox::from_id_salt("rec_tag").selected_text(cur).show_ui(ui, |ui| {
            if ui.selectable_label(app.rec_filter.tag.is_none(), "any").clicked() { app.rec_filter.tag = None; }
            for t in app.recs.all_tags() {
                if ui.selectable_label(app.rec_filter.tag.as_deref() == Some(&t), &t).clicked() { app.rec_filter.tag = Some(t.clone()); }
            }
        });
        ui.checkbox(&mut app.rec_filter.starred, "★ starred only");
        if ui.small_button("Rescan").clicked() { app.recs.rescan(); }
        if ui.small_button("Clear filters").clicked() { app.rec_filter = Filter::default(); }
    });
    let shown: Vec<usize> = app.recs.recs.iter().enumerate().filter(|(_, r)| app.rec_filter.matches(r, &app.recs.meta(r), now)).map(|(i, _)| i).collect();
    // delete everything shown (after a confirmation), e.g. all hiss tagged "noise"
    if !shown.is_empty() && app.rec_delete.is_none() {
        let filtered = shown.len() < app.recs.recs.len();
        let label = if filtered { format!("Delete the {} shown…", shown.len()) } else { format!("Delete all {}…", shown.len()) };
        if ui.small_button(RichText::new(label).color(RED)).on_hover_text("moves them to the trash; the filters above choose which").clicked() {
            app.rec_delete = Some(shown.iter().map(|i| app.recs.recs[*i].rel.clone()).collect());
        }
    }
    confirm_delete(app, ui);
    let total_secs: f32 = shown.iter().map(|i| app.recs.recs[*i].secs).sum();
    note(ui, &format!("{} of {} recordings · {} · in {}", shown.len(), app.recs.recs.len(), if total_secs < 120.0 { format!("{total_secs:.0} s") } else { format!("{:.0} min", total_secs / 60.0) }, app.engine.cfg.data_dir.display()));
    if let Some(e) = &app.player.error { ui.label(RichText::new(format!("⚠ {e}")).color(RED)); }
    // the selected recording
    if let Some(sel) = app.rec_sel.clone().filter(|_| app.rec_delete.is_none()) {
        if let Some(r) = app.recs.recs.iter().find(|r| r.rel == sel).cloned() {
            ui.add_space(4.0);
            details(app, ui, &r);
        }
    }
    ui.add_space(6.0);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut toggle_star = None;
        let mut play = None;
        egui::Grid::new("recs").striped(true).spacing(Vec2::new(12.0, 3.0)).show(ui, |ui| {
            for h in ["", "", "WHEN", "FREQUENCY", "WHAT", "LENGTH", "TAGS"] { ui.label(caps(h)); }
            ui.end_row();
            for i in shown.iter().take(app.rec_limit) {
                let r = &app.recs.recs[*i];
                let m = app.recs.meta(r);
                let playing = app.player.is_playing(&r.path);
                if r.audio {
                    if ui.small_button(if playing { "■" } else { "▶" }).on_hover_text(if playing { "stop" } else { "play" }).clicked() { play = Some(r.clone()); }
                } else {
                    ui.label(RichText::new("IQ").size(10.5).color(GREEN_DIM)).on_hover_text("raw IQ capture: open it with SatDump / GNU Radio / Inspect");
                }
                if ui.add(egui::Label::new(RichText::new(if m.star { "★" } else { "☆" }).color(if m.star { AMBER } else { GREEN_DARK })).sense(egui::Sense::click())).on_hover_text("star").clicked() {
                    toggle_star = Some(r.rel.clone());
                }
                let sel = app.rec_sel.as_deref() == Some(r.rel.as_str());
                if ui.selectable_label(sel, RichText::new(r.time.format("%a %d %b %H:%M:%S").to_string()).font(mono(12.0))).clicked() {
                    app.rec_sel = if sel { None } else { Some(r.rel.clone()) };
                }
                ui.label(RichText::new(r.freq_mhz.map(|f| format!("{f:.4} MHz")).unwrap_or_default()).font(mono(12.0)).color(WHITE));
                ui.label(RichText::new(format!("{} · {}", r.kind.name(), r.label)).color(TEXT));
                ui.label(RichText::new(if r.secs >= 60.0 { format!("{}:{:02}", r.secs as u32 / 60, r.secs as u32 % 60) } else { format!("{:.1} s", r.secs) }).font(mono(12.0)).color(GREEN_DIM));
                ui.horizontal(|ui| {
                    for t in &m.tags { ui.label(pill(t)); }
                    if !m.note.is_empty() { ui.label(RichText::new(truncate(&m.note, 40)).size(11.5).color(GREEN_DIM)); }
                });
                ui.end_row();
            }
        });
        if shown.len() > app.rec_limit && ui.button(format!("Show more ({} hidden)", shown.len() - app.rec_limit)).clicked() { app.rec_limit += 200; }
        if shown.is_empty() {
            note(ui, if app.recs.recs.is_empty() {
                "Nothing recorded yet. Turn on auto-record on the Radio page, arm a satellite, or start the overnight scheduler above."
            } else { "No recording matches these filters." });
        }
        if let Some(rel) = toggle_star {
            let m = app.recs.meta_mut(&rel);
            m.star = !m.star;
            app.recs.save_meta();
        }
        if let Some(r) = play {
            if app.player.is_playing(&r.path) { app.player.stop(); } else { app.player.play(&r.path, app.rec_volume); }
            app.rec_sel = Some(r.rel.clone());
        }
    });
    if app.player.playing.is_some() { ui.ctx().request_repaint_after(std::time::Duration::from_millis(100)); }
}

fn details(app: &mut App, ui: &mut egui::Ui, r: &crate::recordings::Rec) {
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(r.freq_mhz.map(|f| format!("{f:.4} MHz")).unwrap_or_else(|| r.kind.name().into())).font(bold(16.0)).color(CYAN));
            ui.label(RichText::new(format!("{} · {} · {}", r.kind.name(), r.label, r.time.format("%A %d %B %Y, %H:%M:%S"))).color(WHITE));
        });
        ui.horizontal_wrapped(|ui| {
            if r.audio {
                let playing = app.player.is_playing(&r.path);
                if primary(ui, if playing { "■  Stop" } else { "▶  Play" }).clicked() {
                    if playing { app.player.stop(); } else { app.player.play(&r.path, app.rec_volume); }
                }
                ui.add(egui::Slider::new(&mut app.rec_volume, 0.0..=2.0).text("volume").fixed_decimals(1));
                if playing {
                    let (resp, p) = ui.allocate_painter(Vec2::new(160.0, 8.0), egui::Sense::hover());
                    p.rect_filled(resp.rect, 3.0, GREEN_DARK);
                    let mut f = resp.rect;
                    f.set_width(resp.rect.width() * app.player.progress().clamp(0.0, 1.0));
                    p.rect_filled(f, 3.0, CYAN);
                }
                if ui.small_button("Open in player").on_hover_text("mpv / ffplay / default app").clicked() { crate::recordings::external_play(&r.path); }
            }
            if ui.small_button("Open folder").clicked() { crate::recordings::open_folder(&r.path); }
            if ui.small_button("Copy path").clicked() { ui.ctx().copy_text(r.path.display().to_string()); }
            if ui.small_button(RichText::new("Delete…").color(RED)).on_hover_text("move this recording (and its IQ file) to the trash").clicked() {
                app.rec_delete = Some(vec![r.rel.clone()]);
            }
            if let (Some(f), Kind::Airband | Kind::Voice) = (r.freq_mhz, r.kind) {
                if ui.small_button("Listen live here").on_hover_text("tune the radio to this frequency now").clicked() {
                    let demod = if r.label.contains("NFM") { Demod::Nfm } else if r.label.contains("WFM") { Demod::Wfm } else { Demod::Am };
                    app.radio.freq_mhz = f;
                    app.radio.demod = demod;
                    app.radio.squelch = -90.0;
                    app.start(StartParams::Radio(modes::radio::Params { freq_hz: f * 1e6, demod, squelch_db: -90.0, volume: app.radio.volume, scan: None }));
                    app.page = Page::Radio;
                }
            }
        });
        note(ui, &format!("{}{}  ·  {:.1} MB", r.path.display(), r.iq.as_ref().filter(|q| **q != r.path).map(|q| format!("  + IQ {}", q.file_name().unwrap_or_default().to_string_lossy())).unwrap_or_default(), r.bytes as f64 / 1e6));
        ui.add_space(4.0);
        let mut changed = false;
        let mut m = app.recs.meta(r);
        ui.horizontal_wrapped(|ui| {
            ui.label(caps("Tags"));
            changed |= ui.checkbox(&mut m.star, "★").changed();
            let mut tags: Vec<String> = QUICK_TAGS.iter().map(|s| s.to_string()).collect();
            for t in &m.tags { if !tags.contains(t) { tags.push(t.clone()); } }
            for t in tags {
                let on = m.tags.contains(&t);
                if seg(ui, on, &t).clicked() {
                    if on { m.tags.remove(&t); } else { m.tags.insert(t.clone()); }
                    changed = true;
                }
            }
            let e = ui.add(egui::TextEdit::singleline(&mut app.rec_tag_input).hint_text("new tag").desired_width(90.0));
            if (e.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || ui.small_button("add").clicked() {
                let t = app.rec_tag_input.trim().to_string();
                if !t.is_empty() { m.tags.insert(t); changed = true; }
                app.rec_tag_input.clear();
            }
        });
        ui.horizontal(|ui| {
            ui.label(caps("Note"));
            let r = ui.add(egui::TextEdit::singleline(&mut m.note).hint_text("who, what was said…").desired_width(ui.available_width() - 10.0));
            changed |= r.changed();
        });
        if changed {
            *app.recs.meta_mut(&r.rel) = m;
            app.recs.save_meta();
        }
    });
}

/// "Move N recordings to the trash?" with Yes / Cancel, while `app.rec_delete` is set.
fn confirm_delete(app: &mut App, ui: &mut egui::Ui) {
    let Some(rels) = app.rec_delete.clone() else { return };
    let mut close = false;
    egui::Frame::new().fill(DANGER_BG).stroke(egui::Stroke::new(1.0, RED)).corner_radius(6.0).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let (bytes, files): (u64, usize) = app.recs.recs.iter().filter(|r| rels.contains(&r.rel)).fold((0, 0), |(b, n), r| (b + r.bytes + r.iq.as_ref().filter(|q| **q != r.path).and_then(|q| std::fs::metadata(q).ok()).map(|m| m.len()).unwrap_or(0), n + r.files().len()));
        let what = if rels.len() == 1 { "this recording".to_string() } else { format!("{} recordings", rels.len()) };
        ui.label(RichText::new(format!("Move {what} to the trash? {files} file(s), {:.1} MB. Tags and notes go with them.", bytes as f64 / 1e6)).color(WHITE));
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(RichText::new("Move to trash").color(RED).strong()).fill(PANEL2).stroke(egui::Stroke::new(1.0, RED))).clicked() {
                for r in app.recs.recs.iter().filter(|r| rels.contains(&r.rel)) {
                    if app.player.is_playing(&r.path) { app.player.stop(); }
                }
                app.recs.delete(&rels);
                if app.rec_sel.as_ref().is_some_and(|s| rels.contains(s)) { app.rec_sel = None; }
                close = true;
            }
            if ui.button("Cancel").clicked() { close = true; }
            note(ui, "you can restore them from the file manager's trash");
        });
    });
    if close { app.rec_delete = None; }
}

/// Overnight scheduler: start/stop, settings and the plan for the next hours.
fn overnight(app: &mut App, ui: &mut egui::Ui) {
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let running = app.engine.sched.is_some();
        ui.horizontal(|ui| {
            section(ui, "Overnight scheduler");
            if running { ui.label(RichText::new(" ● running ").color(OK)); }
        });
        note(ui, "records every good satellite pass by itself and, in between, scans the airband and saves every call. One dongle: it does one thing at a time. To run it without the app, use the command below.");
        if let Some(s) = &app.engine.sched {
            let st = s.status.clone();
            let info = format!("started {} · {} · {} pass(es) recorded", s.started.with_timezone(&chrono::Local).format("%a %H:%M"),
                s.until.map(|u| format!("ends {}", u.with_timezone(&chrono::Local).format("%a %H:%M"))).unwrap_or_else(|| "no end time".into()), s.passes_recorded);
            ui.label(RichText::new(st).color(WHITE).size(13.5));
            note(ui, &info);
            if ui.add(egui::Button::new(RichText::new("■  Stop scheduler").color(RED).strong()).fill(DANGER_BG).stroke(egui::Stroke::new(1.0, RED)).corner_radius(6.0)).clicked() {
                app.engine.stop_schedule();
            }
        } else {
            let sc = &mut app.cfg_edit.schedule;
            let mut dirty = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(caps("Satellites"));
                for s in SATS {
                    let mut on = sc.sats.iter().any(|x| x == s.name);
                    if ui.checkbox(&mut on, s.name).on_hover_text(s.what).changed() {
                        if on { sc.sats.push(s.name.to_string()); } else { sc.sats.retain(|x| x != s.name); }
                        dirty = true;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(caps("Min elevation"));
                dirty |= ui.add(egui::Slider::new(&mut sc.min_el, 5.0..=80.0).suffix("°").fixed_decimals(0)).changed();
                dirty |= ui.checkbox(&mut sc.airband, "airband between passes").changed();
                ui.add_enabled_ui(sc.airband, |ui| {
                    dirty |= ui.add(egui::DragValue::new(&mut sc.airband_start_mhz).range(108.0..=400.0).speed(0.1).fixed_decimals(1).suffix(" MHz")).changed();
                    ui.label("–");
                    dirty |= ui.add(egui::DragValue::new(&mut sc.airband_end_mhz).range(108.0..=400.0).speed(0.1).fixed_decimals(1).suffix(" MHz")).changed();
                    dirty |= ui.add(egui::Slider::new(&mut sc.volume, 0.0..=1.0).text("volume").fixed_decimals(1)).on_hover_text("0 = silent; calls are recorded either way").changed();
                });
                ui.label(caps("Gain"));
                dirty |= ui.add(egui::DragValue::new(&mut sc.gain_db).range(0.0..=49.6).speed(0.1).fixed_decimals(1).suffix(" dB")).on_hover_text("fixed gain while it runs; 38–40 dB works well here").changed();
            });
            if dirty { app.engine.cfg.schedule = sc.clone(); let _ = app.cfg_edit.save(); }
            ui.horizontal_wrapped(|ui| {
                ui.label(caps("Until"));
                ui.add(egui::TextEdit::singleline(&mut app.sched_until).hint_text("07:00 or 8h, empty = no end").desired_width(150.0));
                let until = sched::parse_until(&app.sched_until, chrono::Local::now());
                let bad = !app.sched_until.trim().is_empty() && until.is_none();
                if bad { ui.label(RichText::new("use 07:00 or 8h").color(AMBER)); }
                if ui.add_enabled(!bad, egui::Button::new(RichText::new("▶  Start scheduler").color(ON_ACCENT).strong()).fill(CYAN).corner_radius(6.0)).on_hover_text("stops whatever runs now").clicked() {
                    app.engine.start_schedule(app.cfg_edit.schedule.clone(), until);
                }
            });
            let cmd = format!("wave-scanner schedule --until {}", if app.sched_until.trim().is_empty() { "07:00" } else { app.sched_until.trim() });
            ui.horizontal(|ui| {
                ui.label(RichText::new(&cmd).font(mono(12.0)).color(WHITE));
                if ui.small_button("copy").clicked() { ui.ctx().copy_text(cmd.clone()); }
            });
        }
        // plan for the next 12 h
        let now = chrono::Utc::now();
        let sc = app.engine.sched.as_ref().map(|s| s.cfg.clone()).unwrap_or_else(|| app.cfg_edit.schedule.clone());
        let end = app.engine.sched.as_ref().and_then(|s| s.until)
            .or_else(|| sched::parse_until(&app.sched_until, chrono::Local::now()))
            .unwrap_or(now + chrono::Duration::hours(12)).min(now + chrono::Duration::hours(36));
        let tl = sched::timeline(now, end, &app.engine.orbit.lock().passes, &sc);
        egui::CollapsingHeader::new(RichText::new(format!("Plan until {} ({} pass(es))", end.with_timezone(&chrono::Local).format("%a %H:%M"), tl.iter().filter(|s| matches!(s.task, sched::Task::Pass(_))).count())).color(CYAN))
            .id_salt("sched_plan").default_open(running).show(ui, |ui| {
                for st in &tl {
                    let col = if matches!(st.task, sched::Task::Pass(_)) { CYAN } else { GREEN_DIM };
                    ui.label(RichText::new(st.describe()).font(mono(12.0)).color(col));
                }
                if app.engine.orbit.lock().passes.is_empty() { note(ui, "no pass predictions yet (they need the satellites' orbits; downloaded when online)"); }
            });
    });
}
