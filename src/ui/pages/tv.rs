use super::*;

pub(crate) fn tv_time(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| time::hms(&d).chars().take(5).collect()).unwrap_or_default()
}

pub(crate) fn tv_event(e: &crate::tv::ts::Event) -> String {
    match e.start {
        Some(s) => format!("{}–{} {}", tv_time(s), tv_time(s + e.duration_s as i64), e.name),
        None => e.name.clone(),
    }
}

pub(crate) fn cnr_color(c: Option<f32>) -> Color32 {
    match c {
        Some(c) if c >= 20.0 => GREEN,
        Some(c) if c >= 16.0 => AMBER,
        Some(_) => RED,
        None => GREEN_DIM,
    }
}

pub fn tv(app: &mut App, ui: &mut egui::Ui) {
    use crate::modes::tv::{Action, Params};
    widgets::header(ui, "08", "DVB-T digital TV", "find the TV multiplexes you receive, list their channels and what's on now, and watch or record one");
    let running = app.engine.is_running(ModeKind::Tv);
    let other = other_active(app, ModeKind::Tv);
    let (scanning, muxes, probe, live, playing, recording, player, viewing, converting) = {
        let s = app.engine.shared.lock();
        let t = &s.tv;
        (t.scanning, t.muxes.clone(), t.probe.clone(), t.live.clone(), t.playing, t.recording.clone(), t.player.clone(), t.viewing, t.converting.clone())
    };
    let watching = running && scanning.is_none() && live.is_some();
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        note(ui, "Digital TV comes in multiplexes: one 8 MHz UHF channel carries 4–8 TV/radio channels. Scan finds the ones your antenna receives (≈1 min). \
Pick one to see its channels; Watch plays it here (↗ in mpv/ffplay/VLC), Rec saves a .ts file. Runs the dongle's own DVB-T demodulator from userspace — no kernel driver or root needed.");
        if player.is_none() && crate::modes::tv::find_player().is_none() {
            ui.label(RichText::new("no video player found: install mpv to watch (sudo pacman -S mpv). Scanning and recording work without it.").color(AMBER).size(11.0));
        }
    });
    ui.horizontal_wrapped(|ui| {
        let (from, to) = if app.tv.full { (21, 69) } else { (21, 48) };
        if running {
            if let Some(false) = widgets::start_stop(ui, true, None) { app.engine.stop(); }
        }
        let lbl = match other { Some(o) => format!("▶  Scan UHF {from}–{to}  (stops {})", widgets::sentence_case(o)), None => format!("▶  Scan UHF {from}–{to}") };
        let b = egui::Button::new(RichText::new(lbl).color(if other.is_some() { AMBER } else { ON_ACCENT }).font(bold(13.5)))
            .fill(if other.is_some() { PANEL2 } else { CYAN }).stroke(egui::Stroke::new(1.0, if other.is_some() { AMBER } else { CYAN })).corner_radius(6.0).min_size(Vec2::new(0.0, 32.0));
        if ui.add_enabled(scanning.is_none(), b).clicked() {
            app.start(StartParams::Tv(Params { action: Action::Scan { from, to } }));
        }
        ui.checkbox(&mut app.tv.full, "full UHF 21–69");
        hint(ui, "Spain uses UHF 21–48 since the 700 MHz band went to 5G (2020). Tick to scan the full band (other countries / old maps).");
        ui.separator();
        ui.label(caps("CHANNEL"));
        ui.add(egui::DragValue::new(&mut app.tv.ch).range(21..=69).prefix("UHF "));
        ui.label(RichText::new(format!("{:.0} MHz", crate::tv::rtl::uhf_hz(app.tv.ch) as f64 / 1e6)).color(GREEN_DIM));
        if ui.button("Tune").on_hover_text("stay on this channel and show live signal quality (good for aiming the antenna)").clicked() {
            app.tv.sel = Some(app.tv.ch);
            app.start(StartParams::Tv(Params { action: Action::Watch { ch: app.tv.ch, view: None, play: None, rec: None } }));
        }
        ui.separator();
        gain_row(app, ui);
    });
    if let Some((ch, done, total)) = scanning {
        ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).text(format!("scanning UHF {ch} ({:.0} MHz) — {done}/{total}", crate::tv::rtl::uhf_hz(ch) as f64 / 1e6)).fill(GREEN_DARK));
    }
    if !probe.is_empty() {
        // per-channel strip: dim = nothing, amber = carrier but no lock, green = locked
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (ch, (fsm, st)) in &probe {
                let (col, what) = if *fsm == 11 { (GREEN, "locked") } else if *fsm >= 10 { (AMBER, "signal, no lock") } else { (GREEN_DARK, "nothing") };
                ui.label(RichText::new(format!(" {ch} ")).color(BG).background_color(col).size(11.0)).on_hover_text(format!("UHF {ch} · {what} · AGC {:.0}%", st * 100.0));
            }
        });
    }
    // in-app picture
    if let (true, Some(sid)) = (watching, viewing) {
        let (frame, seq, fps) = { let s = app.engine.shared.lock(); (s.tv.frame.clone(), s.tv.frame_seq, s.tv.fps) };
        if let Some(f) = &frame {
            if seq != app.tv.seq {
                app.tv.seq = seq;
                let img = egui::ColorImage::from_rgba_unmultiplied([f.0, f.1], &f.2);
                match &mut app.tv.tex {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => app.tv.tex = Some(ui.ctx().load_texture("tv", img, egui::TextureOptions::LINEAR)),
                }
            }
        }
        let name = live.as_ref().and_then(|l| l.services.iter().find(|s| s.id == sid).map(|s| (s.label(), s.now.as_ref().map(|e| e.name.clone()).unwrap_or_default()))).unwrap_or_default();
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("▶ {}", name.0)).font(bold(15.0)));
                ui.label(RichText::new(&name.1).color(WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("■ Stop").color(RED)).fill(DANGER_BG).stroke(egui::Stroke::new(1.0, RED))).clicked() { app.engine.send(Cmd::TvView(None)); }
                    if ui.small_button("↗ external").on_hover_text("open in mpv instead").clicked() { app.engine.send(Cmd::TvView(None)); app.engine.send(Cmd::TvPlay(Some(sid))); }
                    if ui.small_button(if app.tv.big { "smaller" } else { "bigger" }).clicked() { app.tv.big = !app.tv.big; }
                    if ui.add(egui::Slider::new(&mut app.tv.volume, 0.0..=2.0).show_value(false)).on_hover_text("volume").changed() { app.engine.send(Cmd::Volume(app.tv.volume)); }
                    if fps > 0.5 { ui.label(RichText::new(format!("{fps:.0} fps")).color(GREEN_DIM).size(11.0)); }
                });
            });
            let big_w = ui.available_width().min(((ui.ctx().content_rect().height() - 340.0) * 16.0 / 9.0).max(480.0));
            let w = if app.tv.big { big_w } else { ui.available_width().min(480.0) };
            let is_radio = live.as_ref().and_then(|l| l.services.iter().find(|s| s.id == sid)).map(|s| !s.streams.iter().any(|st| matches!(st.stype, 0x01 | 0x02 | 0x10 | 0x1b | 0x24))).unwrap_or(false);
            if is_radio {
                audio_bars(app, ui, w, w * 9.0 / 32.0);
                note(ui, "radio channel: audio spectrum (32 bands, 40 Hz – 16 kHz) decoded by ffmpeg in the background");
            } else {
                match (&app.tv.tex, frame.is_some()) {
                    (Some(t), true) => { ui.add(egui::Image::new(t).fit_to_exact_size(Vec2::new(w, w * 9.0 / 16.0))); }
                    _ => {
                        let (r, p) = ui.allocate_painter(Vec2::new(w, w * 9.0 / 16.0), egui::Sense::hover());
                        p.rect_filled(r.rect, 0.0, BG);
                        p.text(r.rect.center(), egui::Align2::CENTER_CENTER, "starting decoder… (picture after the next keyframe, 1–3 s)", egui::FontId::monospace(12.0), GREEN_DIM);
                    }
                }
                note(ui, "decoded by ffmpeg in the background (GPU when available, deinterlaced, 25 fps)");
            }
        });
    }
    // live quality while tuned
    if let (true, Some(l)) = (watching, &live) {
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                section(ui, &format!("Live · UHF {} · {:.0} MHz", l.ch, crate::tv::rtl::uhf_hz(l.ch) as f64 / 1e6));
                let (txt, col) = if l.status.locked { ("● Locked", OK) } else if l.status.signal { ("◌ Signal, syncing", AMBER) } else { ("○ No signal", RED) };
                ui.label(RichText::new(txt).color(col).strong());
                if let Some(p) = &l.status.params { ui.label(RichText::new(p).color(CYAN)); }
            });
            ui.columns(2, |c| {
                let ui = &mut c[0];
                let cnr = l.status.cnr_db;
                widgets::meter(ui, "CNR", cnr.map(|c| c / 30.0).unwrap_or(0.0), &cnr.map(|c| format!("{c:.1} dB")).unwrap_or("—".into()), cnr_color(cnr));
                widgets::meter(ui, "AGC", l.status.strength, &format!("{:.0}%", l.status.strength * 100.0), GREEN);
                kv(ui, "bitrate", format!("{:.2} Mbit/s · {} packets", l.mbps, l.packets));
                kv(ui, "errors", format!("{} uncorrectable · {} continuity · BER {}", l.tei, l.cc_errors, l.status.ber.map(|b| b.to_string()).unwrap_or("—".into())));
                hint(ui, "CNR (carrier-to-noise): 64-QAM 2/3 needs ≈19 dB for a clean picture; under ~17 dB expect blocky video. Uncorrectable errors should stay at 0. AGC is how hard the demod is amplifying, inverted (higher = stronger signal).");
                if let Some(n) = &l.network { kv(ui, "network", n.clone()); }
                let ui = &mut c[1];
                let h: Vec<f32> = l.cnr_hist.iter().copied().collect();
                widgets::trace(ui, &h, 90.0, CYAN, "CNR history (2 min) — move the antenna and watch this", " dB");
            });
            ui.horizontal(|ui| {
                if ui.checkbox(&mut app.engine.cfg.tv_rec_h265, "convert recordings to H.265 when they finish").on_hover_text("re-encodes the .ts with ffmpeg (NVIDIA/VAAPI GPU if available, otherwise CPU): ~3–5× smaller .mkv; the .ts is deleted after a successful conversion").changed() {
                    app.cfg_edit.tv_rec_h265 = app.engine.cfg.tv_rec_h265;
                    let _ = app.engine.cfg.save();
                }
                if let Some(c) = &converting { ui.spinner(); ui.label(RichText::new(c).color(CYAN).size(11.0)); }
            });
            if let Some((sid, path, bytes)) = &recording {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("● REC service {sid} → {} ({:.1} MB)", path.display(), *bytes as f64 / 1e6)).color(RED));
                    if ui.small_button("stop recording").clicked() { app.engine.send(Cmd::TvRecord(None)); }
                });
            }
        });
    }
    ui.add_space(4.0);
    if app.tv.sel.is_none() { app.tv.sel = muxes.keys().next().copied(); }
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, &format!("Multiplexes ({})", muxes.len()));
            if muxes.is_empty() { note(ui, "None yet. Press Scan."); }
            egui::Grid::new("tvmux").striped(true).spacing(Vec2::new(10.0, 3.0)).show(ui, |ui| {
                for h in ["CH", "MHz", "CNR", "NETWORK", "CH#", "SEEN"] { ui.label(caps(h)); }
                ui.end_row();
                for m in muxes.values() {
                    let sel = app.tv.sel == Some(m.ch);
                    let col = if m.locked { WHITE } else { GREEN_DIM };
                    if ui.selectable_label(sel, RichText::new(format!("{}", m.ch)).color(CYAN)).clicked() { app.tv.sel = Some(m.ch); app.tv.ch = m.ch; }
                    ui.label(RichText::new(format!("{:.0}", m.freq_hz as f64 / 1e6)).color(col));
                    ui.label(RichText::new(m.cnr_db.map(|c| format!("{c:.1} dB")).unwrap_or("—".into())).color(if m.locked { cnr_color(m.cnr_db) } else { GREEN_DIM }))
                        .on_hover_text(format!("{}\nAGC {:.0}%", m.params.clone().unwrap_or_default(), m.strength * 100.0));
                    ui.label(RichText::new(truncate(m.network.as_deref().unwrap_or("?"), 18)).color(col));
                    let names: Vec<String> = m.services.iter().filter(|s| s.is_tv()).map(|s| s.label()).collect();
                    ui.label(RichText::new(m.services.len().to_string()).color(col)).on_hover_text(names.join("\n"));
                    let t = chrono::DateTime::from_timestamp(m.last_seen, 0).unwrap_or_default();
                    ui.label(RichText::new(if m.locked { time::ago(&t) } else { format!("{} (lost)", time::ago(&t)) }).color(GREEN_DIM).size(11.0)).on_hover_text(time::utc_tip(&t));
                    ui.end_row();
                }
            });
            if !muxes.is_empty() && !running && ui.small_button("forget all").clicked() {
                let mut s = app.engine.shared.lock();
                s.tv.muxes.clear();
                s.tv.probe.clear();
                s.tv.save(&app.engine.cfg.data_dir);
                app.tv.sel = None;
            }
        });
        let ui = &mut cols[1];
        let Some(ch) = app.tv.sel else { return };
        // services: live data if we're tuned there, else the scan result
        let svcs: Vec<crate::tv::ts::Service> = match (&live, watching) {
            (Some(l), true) if l.ch == ch && !l.services.is_empty() => l.services.clone(),
            _ => muxes.get(&ch).map(|m| m.services.clone()).unwrap_or_default(),
        };
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, &format!("Channels on UHF {ch} ({})", svcs.len()));
            if svcs.is_empty() { note(ui, "No channel list yet. Scan, or Tune to this multiplex."); }
            let max_chars = ((ui.available_width() - 470.0) / 7.3).max(10.0) as usize;
            egui::Grid::new("tvsvc").striped(true).spacing(Vec2::new(8.0, 3.0)).show(ui, |ui| {
                for h in ["#", "NAME", "TYPE", "NOW", ""] { ui.label(caps(h)); }
                ui.end_row();
                for s in &svcs {
                    ui.label(RichText::new(s.lcn.map(|l| l.to_string()).unwrap_or("·".into())).color(GREEN_DIM));
                    let mut tip = format!("service id {} · {}\n{}", s.id, s.provider, s.codecs());
                    for st in &s.streams { tip.push_str(&format!("\n  pid {:>4}  {}{}", st.pid, st.kind, if st.lang.is_empty() { String::new() } else { format!(" ({})", st.lang) })); }
                    ui.label(RichText::new(truncate(&s.label(), 18)).color(if s.is_tv() { WHITE } else { CYAN })).on_hover_text(tip);
                    ui.label(RichText::new(format!("{}{}", s.type_name(), if s.scrambled { " [paid]" } else { "" })).color(GREEN_DIM).size(11.0));
                    let now = s.now.as_ref().map(tv_event).unwrap_or_default();
                    let next = s.next.as_ref().map(|e| format!("\nnext: {}", tv_event(e))).unwrap_or_default();
                    let full = format!("{now}{next}{}", s.now.as_ref().map(|e| if e.text.is_empty() { String::new() } else { format!("\n\n{}", e.text) }).unwrap_or_default());
                    ui.label(RichText::new(truncate(&now, max_chars)).color(GREEN_DIM).size(11.0)).on_hover_text(if full.is_empty() { "no guide data (yet)".to_string() } else { full });
                    ui.horizontal(|ui| {
                        let tuned_here = watching && live.as_ref().map(|l| l.ch) == Some(ch);
                        let is_viewing = tuned_here && viewing == Some(s.id);
                        let is_playing = tuned_here && playing == Some(s.id);
                        let is_rec = tuned_here && recording.as_ref().map(|r| r.0) == Some(s.id);
                        if ui.small_button(if is_viewing { "■ Stop" } else { "▶ Watch" }).on_hover_text("watch inside the app").clicked() {
                            if tuned_here { app.engine.send(Cmd::TvView(if is_viewing { None } else { Some(s.id) })); }
                            else { app.start(StartParams::Tv(Params { action: Action::Watch { ch, view: Some(s.id), play: None, rec: None } })); }
                        }
                        if ui.small_button(if is_playing { "■ ext" } else { "↗" }).on_hover_text("open in an external player window (mpv / ffplay / VLC)").clicked() {
                            if tuned_here { app.engine.send(Cmd::TvPlay(if is_playing { None } else { Some(s.id) })); }
                            else { app.start(StartParams::Tv(Params { action: Action::Watch { ch, view: None, play: Some(s.id), rec: None } })); }
                        }
                        if ui.small_button(if is_rec { "■ Rec" } else { "● Rec" }).on_hover_text(format!("save to {}/tv/*.ts (plays in any player)", app.engine.cfg.data_dir.display())).clicked() {
                            if tuned_here { app.engine.send(Cmd::TvRecord(if is_rec { None } else { Some(s.id) })); }
                            else { app.start(StartParams::Tv(Params { action: Action::Watch { ch, view: None, play: None, rec: Some(s.id) } })); }
                        }
                    });
                    ui.end_row();
                }
            });
        });
    });
}

// ------------------------------------------------------------------ station location + offline data

/// Bar-graph audio spectrum with peak hold (for radio channels in the TV player).
pub(crate) fn audio_bars(app: &mut App, ui: &mut egui::Ui, w: f32, h: f32) {
    let bands = app.engine.shared.lock().tv.audio_bands.clone();
    let n = 32;
    if app.tv.bands.len() != n { app.tv.bands = vec![-90.0; n]; app.tv.peaks = vec![-90.0; n]; }
    for i in 0..n {
        let v = bands.get(i).copied().unwrap_or(-90.0);
        // fast attack, slow release, falling peaks
        let b = &mut app.tv.bands[i];
        *b = if v > *b { v } else { *b * 0.85 + v * 0.15 };
        let p = &mut app.tv.peaks[i];
        *p = if *b > *p { *b } else { *p - 0.6 };
    }
    let (resp, p) = ui.allocate_painter(Vec2::new(w, h), egui::Sense::hover());
    let r = resp.rect;
    p.rect_filled(r, 0.0, BG);
    let bw = r.width() / n as f32;
    // dB range: −20 … +50 relative to the FFT scale used in the audio thread
    let y = |db: f32| r.bottom() - ((db + 20.0) / 70.0).clamp(0.0, 1.0) * (r.height() - 4.0);
    for i in 0..n {
        let x0 = r.left() + i as f32 * bw + 1.5;
        let x1 = x0 + bw - 3.0;
        let top = y(app.tv.bands[i]);
        let segs = ((r.bottom() - top) / 6.0) as i32;
        for k in 0..segs {
            let yb = r.bottom() - k as f32 * 6.0;
            let frac = k as f32 * 6.0 / r.height();
            let col = if frac > 0.8 { RED } else if frac > 0.6 { AMBER } else { GREEN };
            p.rect_filled(egui::Rect::from_min_max(egui::Pos2::new(x0, yb - 4.5), egui::Pos2::new(x1, yb)), 0.0, col);
        }
        let py = y(app.tv.peaks[i]);
        p.line_segment([egui::Pos2::new(x0, py), egui::Pos2::new(x1, py)], egui::Stroke::new(2.0, CYAN));
    }
    for (f, label) in [(100.0f32, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
        let k = (f / 40.0).ln() / (16_000.0f32 / 40.0).ln() * n as f32;
        p.text(egui::Pos2::new(r.left() + k * bw, r.bottom() - 2.0), egui::Align2::CENTER_BOTTOM, label, egui::FontId::monospace(9.0), GREEN_DIM);
    }
}

// ------------------------------------------------------------------ DISCOVER + findings
