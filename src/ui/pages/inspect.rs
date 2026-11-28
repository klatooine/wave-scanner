use super::*;
use crate::state::AnalyzerState;
use std::time::{Duration, Instant};

/// Full view of one signal: fine-tune, listen with any demodulator, measurements, zoom,
/// envelope / frequency / IQ, try every decoder at once, and the raw bits as hex.
pub fn inspect(app: &mut App, ui: &mut egui::Ui) {
    let an = app.engine.shared.lock().analyzer.clone();
    let running = app.engine.is_running(ModeKind::Spectrum) && app.engine.shared.lock().discover.is_none();
    let Some(f) = an.freq.or(app.spec.cursor) else {
        widgets::header(ui, "", "Inspect", "pick a signal: click one on Spectrum, or ↗ on a row of the Signals list");
        if ui.button("← Go to Spectrum").clicked() { app.page = Page::Spectrum; }
        return;
    };
    if !running {
        widgets::header(ui, "", "Inspect", &format!("{:.4} MHz — the receiver is not on this signal", f / 1e6));
        ui.horizontal(|ui| {
            let other = other_active(app, ModeKind::Spectrum);
            if let Some(true) = widgets::start_stop(ui, false, other) { crate::ui::signals::open_inspect(app, f); }
            if ui.button("← Back").clicked() { app.page = app.insp.came_from; }
        });
        return;
    }
    auto_centre(app, &an);
    title_row(app, ui, f, &an);
    ui.add_space(8.0);
    tune_row(app, ui, f, &an);
    ui.add_space(10.0);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        measurements(ui, &an);
    });
    ui.add_space(8.0);
    if !an.zoom.is_empty() {
        ui.label(caps(&format!("Close-up · {:.0} kHz wide · click to move onto a spot", an.rate / 1e3)));
        let markers = [(f, CYAN)];
        if let Some(c) = widgets::spectrum(ui, &an.zoom, f, an.rate, (an.floor_db - 6.0, an.peak_db + 6.0), 150.0, &markers) {
            fine(app, (c / 10.0).round() * 10.0);
        }
    }
    ui.add_space(8.0);
    let wfm = (87.5e6..108e6).contains(&f) || (an.bw20_hz > 100e3 && an.snr_db > 10.0);
    let tabs: &[&str] = &["Signal", "Decode", "Bits & hex", "RDS"];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, t) in tabs.iter().enumerate() {
            let label = match *t {
                "Decode" if !an.decoder_hits.is_empty() => format!("Decode ({})", an.decoded.len()),
                _ => t.to_string(),
            };
            if seg(ui, app.insp.tab as usize == i, &label).clicked() { app.insp.tab = i as u8; }
        }
    });
    if app.insp.tab as usize >= tabs.len() { app.insp.tab = 0; }
    ui.add_space(6.0);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        match tabs[app.insp.tab as usize] {
            "Signal" => signal_tab(ui, &an),
            "RDS" => match &an.rds {
                Some(r) => rds_box(ui, r, an.stereo),
                None if wfm => note(ui, "No RDS yet. Broadcast stations send their name a few seconds after you tune in."),
                None => note(ui, "RDS is the data channel of broadcast FM stations (88–108 MHz); this signal isn't one."),
            },
            "Decode" => decode_tab(ui, &an, wfm),
            _ => bits_tab(app, ui, &an, wfm),
        }
    });
    ui.add_space(8.0);
    notes_row(app, ui, f);
}

fn title_row(app: &mut App, ui: &mut egui::Ui, f: f64, an: &AnalyzerState) {
    ui.horizontal(|ui| {
        if ui.button(format!("← {}", back_name(app.insp.came_from))).clicked() { app.page = app.insp.came_from; }
        ui.add_space(8.0);
        ui.label(RichText::new(format!("{:.5} MHz", f / 1e6)).font(mono(24.0)).color(WHITE));
        let name = an.rds.as_ref().and_then(|r| r.label()).unwrap_or_else(|| channel_info(f).unwrap_or_else(|| band_name(f).to_string()));
        ui.vertical(|ui| {
            ui.label(RichText::new(name).font(bold(15.0)));
            if !an.guess.is_empty() { ui.label(RichText::new(&an.guess).color(Color32::from_rgb(159, 221, 235))); }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let fav = finding(app, f).map(|(_, x)| x.favourite).unwrap_or(false);
            let star = RichText::new(if fav { "★ Favourite" } else { "☆ Add to favourites" }).color(if fav { AMBER } else { GREEN });
            if ui.button(star).on_hover_text("favourites stay in Signals across restarts").clicked() { set_fav(app, f, an, !fav); }
            if ui.button("Copy frequency").clicked() { ui.ctx().copy_text(format!("{:.5}", f / 1e6)); }
        });
    });
}

fn back_name(p: Page) -> &'static str {
    Page::NAV.iter().find(|n| n.0 == p).map(|n| n.1).unwrap_or("Back")
}

fn tune_row(app: &mut App, ui: &mut egui::Ui, f: f64, an: &AnalyzerState) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        ui.vertical(|ui| {
            ui.label(caps("Fine tune"));
            ui.horizontal(|ui| {
                let step = app.insp.step_hz;
                if ui.button(RichText::new("−").font(mono(15.0))).on_hover_text("step down").clicked() { fine(app, f - step); }
                let mut khz = f / 1e3;
                let r = ui.add(egui::DragValue::new(&mut khz).speed(step / 1e3 * 0.2).fixed_decimals(2).suffix(" kHz"));
                if r.changed() { fine(app, (khz * 1e3 / 10.0).round() * 10.0); }
                if ui.button(RichText::new("+").font(mono(15.0))).on_hover_text("step up").clicked() { fine(app, f + step); }
                ui.spacing_mut().item_spacing.x = 0.0;
                for (s, l) in [(10.0, "10 Hz"), (100.0, "100 Hz"), (1_000.0, "1 kHz"), (6_250.0, "6.25 kHz"), (12_500.0, "12.5 kHz")] {
                    if seg(ui, app.insp.step_hz == s, l).clicked() { app.insp.step_hz = s; }
                }
            });
        });
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        ui.vertical(|ui| {
            ui.label(caps("Centring"));
            ui.horizontal(|ui| {
                let off = an.offset_hz;
                if ui.button(format!("Centre on peak ({off:+.0} Hz)")).on_hover_text("move onto the strongest point of the signal").clicked() {
                    fine(app, ((f + off) / 10.0).round() * 10.0);
                }
                ui.checkbox(&mut app.insp.auto_centre, "Auto").on_hover_text("keep following the signal if it drifts (every second)");
            });
        });
        ui.vertical(|ui| {
            ui.label(caps("Listen as"));
            listen_selector(app, ui);
        });
    });
}

/// Move the analyzer to `hz` (fine-tune). Retunes the receiver only if it leaves the view.
fn fine(app: &mut App, hz: f64) {
    let center = app.engine.shared.lock().spectrum.center_hz;
    if (hz - center).abs() > app.spec.rate as f64 * 0.42 {
        crate::ui::signals::show_in_spectrum(app, hz);
    } else {
        app.spec.cursor = Some(hz);
        app.engine.send(Cmd::Inspect(Some(hz)));
    }
}

fn auto_centre(app: &mut App, an: &AnalyzerState) {
    if !app.insp.auto_centre { return; }
    let (Some(f), true) = (an.freq, an.snr_db > 8.0) else { return };
    let due = app.insp.last_centre.map(|t| t.elapsed() > Duration::from_secs(1)).unwrap_or(true);
    if due && an.offset_hz.abs() > 50.0 {
        app.insp.last_centre = Some(Instant::now());
        fine(app, ((f + an.offset_hz) / 10.0).round() * 10.0);
    }
}

fn measurements(ui: &mut egui::Ui, an: &AnalyzerState) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 26.0;
        let cell = |ui: &mut egui::Ui, k: &str, v: String, tip: &str| {
            ui.vertical(|ui| {
                ui.label(caps(k));
                ui.label(RichText::new(v).font(mono(15.0)).color(WHITE));
            }).response.on_hover_text(tip);
        };
        cell(ui, "SNR", format!("{:.1} dB", an.snr_db), "how far the signal stands above the noise");
        cell(ui, "Peak", format!("{:.1} dB", an.peak_db), "strongest point");
        cell(ui, "Noise", format!("{:.1} dB", an.floor_db), "noise floor around it");
        cell(ui, "Width −6 dB", fmt_bw(an.bw6_hz), "occupied bandwidth at half power");
        cell(ui, "Width −20 dB", fmt_bw(an.bw20_hz), "full width including skirts");
        cell(ui, "Off centre", format!("{:+.0} Hz", an.offset_hz), "peak position relative to where you are tuned");
        cell(ui, "Deviation", fmt_bw(an.dev_hz as f64), "how much the frequency swings (FM)");
        cell(ui, "Envelope var.", format!("{:.2}", an.env_cv), "how much the amplitude moves: ~0 = FM/FSK, high = AM/OOK/bursts");
        if let Some(l) = &an.listening {
            cell(ui, "Audio", format!("{l} {:.0}%", (an.audio_level * 100.0).min(100.0)), "what is feeding the speakers");
        }
    });
    if !an.detail.is_empty() { note(ui, &an.detail); }
}

fn signal_tab(ui: &mut egui::Ui, an: &AnalyzerState) {
    ui.columns(2, |c| {
        widgets::trace(&mut c[0], &an.envelope, 80.0, GREEN, "amplitude (envelope)", "");
        widgets::trace(&mut c[0], &an.instfreq.iter().map(|v| v / 1e3).collect::<Vec<_>>(), 80.0, CYAN, "frequency (deviation)", "k");
        widgets::constellation(&mut c[1], &an.iq, 170.0, if an.env_cv < 0.25 { 0.7 } else { 0.4 });
    });
    note(ui, "Analog voice: smooth curves. Digital: the frequency trace jumps between fixed steps (FSK) or the IQ dots form clusters (PSK/QAM). On/off bursts in the amplitude are OOK remotes and sensors.");
}

fn decode_tab(ui: &mut egui::Ui, an: &AnalyzerState, wfm: bool) {
    if wfm && an.decoded.is_empty() {
        note(ui, "Broadcast FM: its data is RDS (see the RDS tab). The digital decoders run on narrow signals only.");
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(caps("Trying all decoders"));
        for name in ["ACARS", "AIS", "APRS", "POCSAG", "DMR"] {
            let n = an.decoder_hits.iter().find(|h| h.0 == name).map(|h| h.1).unwrap_or(0);
            let (fg, bg) = if n > 0 { (BG, OK) } else { (GREEN_DIM, PANEL) };
            ui.label(RichText::new(format!(" {name} {} ", if n > 0 { n.to_string() } else { "·".into() })).font(mono(12.0)).color(fg).background_color(bg));
        }
        if !an.decoding { ui.label(RichText::new("starting…").color(GREEN_DIM)); }
    });
    if an.decoded.is_empty() {
        note(ui, "Nothing decoded yet. Each decoder listens to this signal all the time; leave it running a minute for bursty traffic (pagers, ACARS, APRS). If none ever match, the Bits & hex tab shows what the signal looks like raw.");
        return;
    }
    egui::ScrollArea::vertical().max_height(260.0).stick_to_bottom(true).show(ui, |ui| {
        egui::Grid::new("insp_dec").striped(true).num_columns(4).spacing([14.0, 4.0]).show(ui, |ui| {
            for m in &an.decoded {
                ui.label(RichText::new(&m.at).font(mono(11.5)).color(GREEN_DIM));
                ui.label(RichText::new(m.proto).color(OK));
                ui.label(RichText::new(&m.from).font(mono(12.0)).color(WHITE));
                ui.label(&m.summary).on_hover_text(if m.fields.is_empty() { "—" } else { &m.fields });
                ui.end_row();
            }
        });
    });
}

fn bits_tab(app: &mut App, ui: &mut egui::Ui, an: &AnalyzerState, wfm: bool) {
    if wfm {
        note(ui, "Broadcast FM is analog audio; there are no raw bits to show here.");
        return;
    }
    let Some(p) = &an.probe else {
        note(ui, "Collecting signal… the blind analysis needs a couple of seconds of the signal being on.");
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 26.0;
        for (k, v) in [
            ("Looks like", p.kind.clone()),
            ("Levels", if p.levels <= 1 { "none (analog)".into() } else { format!("{}-FSK", p.levels) }),
            ("Symbol rate", p.baud.map(|b| format!("{b:.0} Bd")).unwrap_or("—".into())),
            ("Deviation", fmt_bw(p.deviation_hz as f64)),
            ("Analysed", format!("{:.1} s on air", p.active_s)),
        ] {
            ui.vertical(|ui| {
                ui.label(caps(k));
                ui.label(RichText::new(v).font(mono(14.0)).color(WHITE));
            });
        }
    });
    note(ui, &p.verdict);
    ui.add_space(6.0);
    if p.bits.is_empty() {
        note(ui, "No symbol rate found, so there are no bits to slice. Analog signals are for listening.");
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, l) in ["Hex", "Bits", "Text"].iter().enumerate() {
            if seg(ui, app.insp.hex_mode == i as u8, l).clicked() { app.insp.hex_mode = i as u8; }
        }
        ui.add_space(12.0);
        let text = dump(&p.bits, app.insp.hex_mode);
        if ui.button("Copy").clicked() { ui.ctx().copy_text(text); }
    });
    let text = dump(&p.bits, app.insp.hex_mode);
    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
        ui.label(RichText::new(text).font(mono(12.0)).color(GREEN));
    });
    note(ui, &format!("{} bytes sliced at the measured symbol rate (4-FSK uses the DMR/P25 dibit mapping). Updates every second.", p.bits.len()));
}

/// `mode`: 0 hex dump, 1 bit string, 2 printable text.
fn dump(bytes: &[u8], mode: u8) -> String {
    match mode {
        1 => bytes.chunks(8).map(|c| c.iter().map(|b| format!("{b:08b}")).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n"),
        2 => bytes.chunks(64).map(|c| c.iter().map(|b| if (0x20..0x7f).contains(b) { *b as char } else { '·' }).collect::<String>()).collect::<Vec<_>>().join("\n"),
        _ => bytes.chunks(16).enumerate().map(|(i, c)| {
            let hex = c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
            let asc: String = c.iter().map(|b| if (0x20..0x7f).contains(b) { *b as char } else { '.' }).collect();
            format!("{:04x}  {hex:<47}  {asc}", i * 16)
        }).collect::<Vec<_>>().join("\n"),
    }
}

fn notes_row(app: &mut App, ui: &mut egui::Ui, f: f64) {
    let current = finding(app, f).map(|(_, x)| x.note.clone()).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(caps("Note"));
        if app.disc.sel != Some(f) {
            app.disc.sel = Some(f);
            app.disc.note_edit = current.clone();
        }
        let r = ui.add(egui::TextEdit::singleline(&mut app.disc.note_edit).hint_text("what is it? (shows as its name in Signals)").desired_width((ui.available_width() - 80.0).max(100.0)));
        let save = ui.add_enabled(app.disc.note_edit != current, egui::Button::new("Save")).clicked()
            || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        if save {
            let an = app.engine.shared.lock().analyzer.clone();
            let mut s = app.engine.shared.lock();
            let i = ensure(&mut s, f, &an);
            s.discoveries.items[i].note = app.disc.note_edit.trim().to_string();
            s.discoveries.dirty = true;
            s.discoveries.rev += 1;
        }
    });
}

/// The saved signal at (or very near) `hz`.
fn finding(app: &App, hz: f64) -> Option<(usize, crate::state::Finding)> {
    let s = app.engine.shared.lock();
    nearest(&s, hz).map(|i| (i, s.discoveries.items[i].clone()))
}

fn nearest(s: &crate::state::Shared, hz: f64) -> Option<usize> {
    let tol = if (87.5e6..108e6).contains(&hz) { 40e3 } else { 6e3 };
    s.discoveries.items.iter().enumerate()
        .filter(|(_, x)| (x.freq - hz).abs() <= tol)
        .min_by(|a, b| (a.1.freq - hz).abs().partial_cmp(&(b.1.freq - hz).abs()).unwrap())
        .map(|(i, _)| i)
}

fn ensure(s: &mut crate::state::Shared, hz: f64, an: &AnalyzerState) -> usize {
    if let Some(i) = nearest(s, hz) { return i; }
    let kind = if an.guess.is_empty() { band_name(hz).to_string() } else { an.guess.clone() };
    s.discoveries.record(hz, an.bw20_hz.max(1e3), an.peak_db, an.snr_db, "manual", &kind);
    nearest(s, hz).unwrap_or_else(|| {
        // merged into a wider entry: take the closest one
        s.discoveries.items.iter().enumerate()
            .min_by(|a, b| (a.1.freq - hz).abs().partial_cmp(&(b.1.freq - hz).abs()).unwrap())
            .map(|(i, _)| i).unwrap_or(0)
    })
}

fn set_fav(app: &mut App, hz: f64, an: &AnalyzerState, on: bool) {
    let mut s = app.engine.shared.lock();
    let i = ensure(&mut s, hz, an);
    s.discoveries.items[i].favourite = on;
    s.discoveries.dirty = true;
    s.discoveries.rev += 1;
}

#[cfg(test)]
mod tests {
    use super::dump;

    #[test]
    fn dump_modes() {
        let b = [0x41u8, 0x00, 0xff];
        assert_eq!(dump(&b, 0), format!("0000  {:<47}  A..", "41 00 ff"));
        assert_eq!(dump(&b, 1), "01000001 00000000 11111111");
        assert_eq!(dump(&b, 2), "A··");
    }
}
