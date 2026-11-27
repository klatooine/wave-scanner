//! Per-mode pages. Navigating here never changes the active mode — only START/STOP does.
use super::app::{level_color, truncate, App, Page};
use super::theme::*;
use super::time;
use super::widgets::{self, hint, kv};
use crate::modes::{self, adsb_info, Cmd, Demod, ScanCfg, StartParams};
use crate::orbit::{compass, Observer, SATS};
use crate::state::ModeKind;
use eframe::egui::{self, Color32, RichText, Vec2};

fn other_active(app: &App, me: ModeKind) -> Option<&'static str> {
    app.engine.active_kind().filter(|k| *k != me).map(|k| k.name())
}

fn note(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).color(GREEN_DIM).size(10.5));
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).color(AMBER).strong());
}

fn gain_row(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("GAIN").color(GREEN_DIM));
        let mut ch = ui.checkbox(&mut app.gain_auto, "auto").changed();
        ui.add_enabled_ui(!app.gain_auto, |ui| {
            ch |= ui.add(egui::Slider::new(&mut app.gain_val, 0.0..=49.6).suffix(" dB").step_by(0.1)).changed();
        });
        hint(ui, "Receiver amplification. Too low: weak signals vanish. Too high: overload, fake signals everywhere. Start ~30 dB; ADS-B likes 40–49 dB.");
        if ch {
            let g = if app.gain_auto { None } else { Some(app.gain_val) };
            app.engine.cfg.gain_db = g;
            app.cfg_edit.gain_db = g;
            app.engine.send(Cmd::Gain(g));
        }
    });
}

/// Grouped preset dropdown. Returns the chosen (label, MHz, extra) entry.
fn preset_menu<T: Clone>(ui: &mut egui::Ui, id: &str, groups: &[(&str, Vec<(&str, f64, T)>)]) -> Option<(f64, T)> {
    let mut out = None;
    egui::ComboBox::from_id_salt(id).selected_text("PRESETS").width(130.0).show_ui(ui, |ui| {
        for (g, items) in groups {
            ui.label(RichText::new(*g).color(AMBER).size(11.0));
            for (name, f, extra) in items {
                if ui.selectable_label(false, format!("  {name:<22} {f:.4}")).clicked() {
                    out = Some((*f, extra.clone()));
                }
            }
        }
    });
    out
}

pub fn band_name(hz: f64) -> &'static str {
    let m = hz / 1e6;
    match m {
        x if (87.5..108.0).contains(&x) => "FM broadcast radio",
        x if (108.0..118.0).contains(&x) => "aircraft navigation (VOR/ILS)",
        x if (118.0..137.0).contains(&x) => "airband voice (AM)",
        x if (137.0..138.0).contains(&x) => "weather satellites",
        x if (144.0..146.0).contains(&x) => "2 m amateur radio",
        x if (146.0..156.0).contains(&x) => "professional mobile radio (VHF)",
        x if (156.0..162.1).contains(&x) => "marine VHF",
        x if (162.1..174.0).contains(&x) => "professional mobile radio (VHF)",
        x if (174.0..230.0).contains(&x) => "DAB digital radio",
        x if (380.0..400.0).contains(&x) => "TETRA emergency services (encrypted)",
        x if (430.0..433.05).contains(&x) => "70 cm amateur radio",
        x if (433.05..434.79).contains(&x) => "ISM 433 (remotes, sensors)",
        x if (434.79..440.0).contains(&x) => "70 cm amateur radio",
        x if (446.0..446.2).contains(&x) => "PMR446 walkie-talkies",
        x if (470.0..694.0).contains(&x) => "digital TV (TDT / DVB-T)",
        x if (791.0..862.0).contains(&x) => "mobile phones (LTE 800)",
        x if (863.0..870.0).contains(&x) => "ISM 868 (smart home, LoRa, meters)",
        x if (925.0..960.0).contains(&x) => "mobile phones (GSM/LTE 900)",
        x if (1089.0..1091.0).contains(&x) => "aircraft transponders (ADS-B)",
        x if (1164.0..1300.0).contains(&x) => "satellite navigation (GPS/Galileo)",
        x if (1525.0..1660.0).contains(&x) => "satellite communications (Inmarsat)",
        _ => "—",
    }
}

/// Channel name for well-known channelized services.
pub fn channel_info(hz: f64) -> Option<String> {
    let m = hz / 1e6;
    if (446.0..446.2).contains(&m) {
        let ch = ((m - 446.00625) / 0.0125).round() as i32 + 1;
        if (1..=16).contains(&ch) && (m - (446.00625 + 0.0125 * (ch - 1) as f64)).abs() < 0.002 {
            return Some(format!("PMR446 channel {ch}"));
        }
    }
    if (156.0..162.1).contains(&m) {
        for (base, off, range) in [(156.000, 0.0, 1..=28), (156.025, 0.0, 60..=88), (160.600, 0.0, 1..=28), (160.625, 0.0, 60..=88)] {
            for ch in range {
                let f: f64 = if ch < 60 { base + 0.05 * ch as f64 } else { base + 0.05 * (ch - 60) as f64 } + off;
                if (m - f).abs() < 0.002 {
                    let coast = base > 160.0;
                    let extra = match ch { 16 => " — distress & calling", 70 => " — DSC digital calling", 6 => " — ship-to-ship safety", _ => "" };
                    return Some(format!("marine channel {ch}{}{extra}", if coast { " (coast station)" } else { "" }));
                }
            }
        }
    }
    if (121.49..121.51).contains(&m) { return Some("121.500 aviation emergency (guard)".into()); }
    if (118.0..137.0).contains(&m) { return Some("airband: AM voice, 8.33/25 kHz channels (ATC, pilots)".into()); }
    if (145.49..145.51).contains(&m) { return Some("2 m FM simplex calling channel".into()); }
    if (145.79..145.81).contains(&m) { return Some("ISS voice / APRS downlink".into()); }
    if (433.9..433.95).contains(&m) { return Some("433.92 — most common ISM frequency (sensors, remotes)".into()); }
    if (868.2..868.4).contains(&m) { return Some("868.3 — smart-home / LoRa / meters".into()); }
    None
}

// ------------------------------------------------------------------ SPECTRUM

pub fn spectrum(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "01", "SPECTRUM ANALYSER", "see every signal in a 1–2.5 MHz slice; click one (or INSPECT) to analyse and identify it");
    let discovering = app.engine.shared.lock().discover.is_some();
    let n_found = app.engine.shared.lock().discoveries.items.len();
    ui.horizontal(|ui| {
        for (i, t) in [(0u8, "LIVE".to_string()), (1, format!("DISCOVER · {n_found} found"))] {
            let sel = app.disc.tab == i;
            if ui.add(egui::Button::new(RichText::new(&t).color(if sel { BG } else { GREEN }).strong()).fill(if sel { GREEN } else { BG })).clicked() { app.disc.tab = i; }
        }
        if discovering && app.disc.tab == 0 { ui.label(RichText::new("● discover running").color(AMBER)); }
    });
    ui.add_space(4.0);
    if app.disc.tab == 1 {
        discover_page(app, ui);
        return;
    }
    let running = app.engine.is_running(ModeKind::Spectrum) && !discovering;
    ui.horizontal_wrapped(|ui| {
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Spectrum)) {
            if go {
                app.start(StartParams::Spectrum(modes::spectrum::Params { center_hz: app.spec.center_mhz * 1e6, rate: app.spec.rate, fft: app.spec.fft, inspect: app.spec.cursor, auto_id: app.auto_id, listen: app.spec.listen, volume: app.spec.volume }));
            } else {
                app.engine.stop();
            }
        }
        ui.separator();
        ui.label(RichText::new("CENTER").color(GREEN_DIM));
        let r = ui.add(egui::DragValue::new(&mut app.spec.center_mhz).range(24.0..=1766.0).speed(0.05).fixed_decimals(4).suffix(" MHz"));
        let k = widgets::tune_slider(ui, "spec", &mut app.spec.center_mhz, (app.spec.rate as f64 / 1e6).max(1.0), 0.01, 160.0);
        if (r.changed() || k) && running { app.engine.send(Cmd::Tune(app.spec.center_mhz * 1e6)); }
        let groups = vec![
            ("BROADCAST", vec![("FM radio", 98.0, ()), ("FM radio (upper)", 104.0, ()), ("DAB digital radio", 195.9, ())]),
            ("AVIATION", vec![("Airband voice", 127.0, ()), ("ADS-B transponders", 1090.0, ())]),
            ("SATELLITE", vec![("Weather sats (Meteor)", 137.5, ()), ("2 m / ISS", 145.8, ())]),
            ("UTILITY", vec![("Marine VHF", 156.8, ()), ("PMR446 walkie-talkies", 446.1, ()), ("ISM 433", 433.92, ()), ("ISM 868", 868.3, ())]),
        ];
        if let Some((f, _)) = preset_menu(ui, "spec_presets", &groups) {
            app.spec.center_mhz = f;
            if running { app.engine.send(Cmd::Tune(f * 1e6)); }
        }
        ui.label(RichText::new(band_name(app.spec.center_mhz * 1e6)).color(GREEN_DIM).size(11.0));
        ui.separator();
        listen_selector(app, ui);
    });
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!running, |ui| {
            ui.label(RichText::new("SPAN").color(GREEN_DIM));
            egui::ComboBox::from_id_salt("rate").selected_text(format!("{:.2} MHz", app.spec.rate as f64 / 1e6)).show_ui(ui, |ui| {
                for r in [1_024_000, 1_536_000, 2_048_000, 2_400_000, 2_560_000] {
                    ui.selectable_value(&mut app.spec.rate, r, format!("{:.2} MHz", r as f64 / 1e6));
                }
            });
            ui.label(RichText::new("DETAIL").color(GREEN_DIM));
            egui::ComboBox::from_id_salt("fft").selected_text(format!("FFT {}", app.spec.fft)).show_ui(ui, |ui| {
                for n in [512, 1024, 2048, 4096, 8192] { ui.selectable_value(&mut app.spec.fft, n, format!("FFT {n}")); }
            });
        });
        hint(ui, "SPAN = how much spectrum you see at once. FFT = frequency resolution (bigger = finer, slower). Set both before START.");
        ui.label(RichText::new("dB").color(GREEN_DIM));
        ui.add(egui::DragValue::new(&mut app.spec.db_min).range(-140.0..=0.0).prefix("min "));
        ui.add(egui::DragValue::new(&mut app.spec.db_max).range(-120.0..=20.0).prefix("max "));
        if ui.small_button("auto").on_hover_text("fit colours/scale to the current signals").clicked() {
            let s = app.engine.shared.lock();
            let f = crate::dsp::noise_floor(&s.spectrum.row);
            let m = s.spectrum.row.iter().cloned().fold(f32::MIN, f32::max);
            drop(s);
            if f.is_finite() && m.is_finite() && m > f { app.spec.db_min = f - 8.0; app.spec.db_max = m + 5.0; app.wf_rev = 0; }
        }
        ui.separator();
        gain_row(app, ui);
    });
    let (row, center, span, mine) = {
        let s = app.engine.shared.lock();
        (s.spectrum.row.clone(), s.spectrum.center_hz, s.spectrum.span_hz, s.active.as_ref().map(|a| a.kind) == Some(ModeKind::Spectrum))
    };
    if !mine && !row.is_empty() {
        note(ui, &format!("showing the live spectrum of the active mode ({})", app.engine.active_kind().map(|k| k.name()).unwrap_or("-")));
    }
    let (carriers, an) = {
        let s = app.engine.shared.lock();
        (s.carriers.clone(), s.analyzer.clone())
    };
    let mut markers: Vec<(f64, Color32)> = carriers.iter()
        .filter(|c| c.last_seen_i.elapsed().as_secs() < 3)
        .map(|c| (c.freq, Color32::from_rgba_unmultiplied(255, 176, 0, 60))).collect();
    if let Some(f) = an.freq.or(app.spec.cursor) { markers.push((f, MAGENTA)); }
    let h = (ui.available_height() * 0.28).clamp(160.0, 320.0);
    if let Some(f) = widgets::spectrum(ui, &row, center, span, (app.spec.db_min, app.spec.db_max), h, &markers) {
        // inspect exactly where clicked; only snap onto a narrow signal a few kHz away
        let radius = (span / 400.0).min(6_000.0);
        let snap = carriers.iter().filter(|c| c.bw_hz < 50e3 && (c.freq - f).abs() < radius).min_by(|a, b| (a.freq - f).abs().partial_cmp(&(b.freq - f).abs()).unwrap()).map(|c| c.freq)
            .unwrap_or((f / 100.0).round() * 100.0);
        app.spec.cursor = Some(snap);
        app.engine.send(Cmd::Inspect(Some(snap)));
    }
    widgets::waterfall(ui, &app.wf_tex, (h * 0.9).max(140.0));
    ui.add_space(6.0);
    ui.columns(2, |cols| {
        carrier_table(app, &mut cols[0], &carriers, running);
        analyzer_panel(app, &mut cols[1], &an, running);
    });
}

fn carrier_table(app: &mut App, ui: &mut egui::Ui, carriers: &[crate::state::Carrier], running: bool) {
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            section(ui, &format!("SIGNALS SEEN ({})", carriers.len()));
            hint(ui, "Every carrier >12 dB above the noise is logged and kept after it disappears. ● = on air now. Names come from RDS (FM stations) or the analyzer's guess (~).");
            for (i, l) in ["all", "on air", "gone"].iter().enumerate() {
                ui.selectable_value(&mut app.carrier_filter, i, *l);
            }
            if ui.small_button("clear").clicked() { app.engine.shared.lock().carriers.clear(); }
        });
        let autoid = ui.checkbox(&mut app.auto_id, "auto-identify FM stations (RDS)").on_hover_text("cycles the analyzer over FM broadcast carriers in view and reads their station names");
        if autoid.changed() { app.engine.send(Cmd::AutoId(app.auto_id)); }
        egui::ScrollArea::vertical().id_salt("carriers").max_height(360.0).show(ui, |ui| {
            egui::Grid::new("carr").striped(true).spacing(Vec2::new(8.0, 2.0)).show(ui, |ui| {
                for (h, tip) in [("", ""), ("FREQUENCY", ""), ("IDENTITY", "RDS name or analyzer guess"), ("WIDTH", "bandwidth at -20 dB"), ("SNR", "dB above the noise floor"), ("LAST SEEN", "local time — hover for UTC"), ("", "")] {
                    let r = ui.label(RichText::new(h).color(AMBER).size(11.0));
                    if !tip.is_empty() { r.on_hover_text(tip); }
                }
                ui.end_row();
                for c in carriers {
                    let live = c.last_seen_i.elapsed().as_secs() < 3;
                    if (app.carrier_filter == 1 && !live) || (app.carrier_filter == 2 && live) { continue; }
                    let col = if live { WHITE } else { GREEN_DIM };
                    ui.label(RichText::new(if live { "●" } else { "○" }).color(if live { GREEN } else { GREEN_DARK.gamma_multiply(1.8) }));
                    freq_link(app, ui, c.freq);
                    let id = c.label.clone().map(|l| l.trim_start_matches('~').to_string()).unwrap_or_else(|| band_name(c.freq).to_string());
                    let is_guess = c.label.as_deref().map(|l| l.starts_with('~')).unwrap_or(true);
                    ui.label(RichText::new(truncate(&id, 30)).color(if is_guess { col } else { CYAN }).size(12.0)).on_hover_text(format!("{id}\nband: {}{}", band_name(c.freq), channel_info(c.freq).map(|s| format!("\n{s}")).unwrap_or_default()));
                    ui.label(RichText::new(if c.bw_hz >= 1e3 { format!("{:.0} kHz", c.bw_hz / 1e3) } else { format!("{:.0} Hz", c.bw_hz) }).color(col).size(12.0));
                    ui.label(RichText::new(format!("{:.0} dB", c.snr_db)).color(col).size(12.0));
                    ui.label(RichText::new(if live { "now".into() } else { format!("{} · {}", time::hms(&c.last_seen).split(' ').next().unwrap_or(""), time::ago(&c.last_seen)) }).color(col).size(11.5))
                        .on_hover_text(format!("first seen {} ({})\nlast seen {}\nseen in {} frames", time::hms(&c.first_seen), time::utc_tip(&c.first_seen), time::utc_tip(&c.last_seen), c.hits));
                    ui.horizontal(|ui| {
                        if ui.small_button("INSPECT").on_hover_text("open in the analyzer (Spectrum must be running and the signal in view)").clicked() {
                            app.spec.cursor = Some(c.freq);
                            if running { app.engine.send(Cmd::Inspect(Some(c.freq))); }
                        }
                        if ui.small_button("RADIO").on_hover_text("prefill RADIO RX with this frequency (does not start it)").clicked() {
                            app.radio.freq_mhz = (c.freq / 1e6 * 1e4).round() / 1e4;
                            app.radio.demod = if c.bw_hz > 100e3 { Demod::Wfm } else if (118e6..137e6).contains(&c.freq) { Demod::Am } else { Demod::Nfm };
                            app.page = Page::Radio;
                        }
                    });
                    ui.end_row();
                }
            });
            if carriers.is_empty() { note(ui, if running { "nothing above the noise yet…" } else { "press START" }); }
        });
    });
}

fn analyzer_panel(app: &mut App, ui: &mut egui::Ui, an: &crate::state::AnalyzerState, running: bool) {
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            section(ui, "SIGNAL ANALYZER");
            hint(ui, "Zooms into one signal: measures its width, strength and modulation, shows its envelope / frequency over time and IQ points, and decodes RDS on FM stations. Click a signal on the spectrum or press INSPECT.");
            if an.freq.is_some() && ui.small_button("close (stops audio)").clicked() {
                app.spec.cursor = None;
                app.engine.send(Cmd::Inspect(None));
            }
        });
        let Some(f) = an.freq else {
            note(ui, if running { "click a signal on the spectrum or press INSPECT in the list" } else { "START the spectrum, then click a signal" });
            if an.auto_id { note(ui, "auto-identify is cycling FM stations…"); }
            return;
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{:.4} MHz", f / 1e6)).color(CYAN).size(18.0).strong());
            if an.auto_id && app.spec.cursor.is_none() { ui.label(RichText::new("(auto-ID)").color(GREEN_DIM)); }
            ui.label(RichText::new(band_name(f)).color(GREEN_DIM));
        });
        match &an.listening {
            Some(d) => {
                ui.horizontal(|ui| {
                    widgets::meter(ui, "AUDIO", (an.audio_level * 2.5).clamp(0.0, 1.0), &format!("playing ({d})"), AMBER);
                    if ui.add(egui::Button::new(RichText::new("■ STOP AUDIO").color(BG).strong()).fill(RED)).clicked() {
                        app.spec.listen = crate::modes::Listen::Off;
                        app.engine.send(Cmd::Listen(crate::modes::Listen::Off));
                    }
                });
            }
            None => note(ui, "LISTEN is OFF — switch it to AUTO (top bar) to hear the signal you click"),
        }
        if let Some(ch) = channel_info(f) { ui.label(RichText::new(ch).color(GREEN)); }
        ui.label(RichText::new(format!("≈ {}", an.guess)).color(AMBER).strong());
        note(ui, &an.detail);
        egui::Grid::new("anm").spacing(Vec2::new(14.0, 1.0)).show(ui, |ui| {
            kvg(ui, "width -20dB", fmt_bw(an.bw20_hz)); kvg(ui, "width -6dB", fmt_bw(an.bw6_hz)); ui.end_row();
            kvg(ui, "SNR", format!("{:.1} dB", an.snr_db)); kvg(ui, "peak", format!("{:.1} dBFS", an.peak_db)); ui.end_row();
            kvg(ui, "offset", format!("{:+.1} kHz", an.offset_hz / 1e3)); kvg(ui, "AM depth", format!("{:.0}%", an.env_cv * 100.0)); ui.end_row();
        });
        if let Some(r) = &an.rds {
            rds_box(ui, r, an.stereo);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("DECODE AS").color(GREEN_DIM).size(11.0));
            use crate::modes::data::Proto;
            for p in [Proto::Dmr, Proto::Pocsag] {
                if ui.small_button(p.name()).on_hover_text(format!("open DIGITAL DATA preset to {} on {:.4} MHz", p.name(), f / 1e6)).clicked() {
                    app.data.proto = p;
                    app.data.custom_mhz = (f / 1e6 * 1e5).round() / 1e5;
                    app.page = Page::Data;
                }
            }
            hint(ui, "If this looks like a digital signal, try decoding it. DMR: 12.5 kHz wide, constant envelope, bursts. POCSAG: short regular bursts.");
        });
        let zr = an.rate;
        widgets::spectrum(ui, &an.zoom, f, zr, (an.floor_db - 6.0, an.peak_db + 6.0), 110.0, &[]);
        ui.columns(2, |c| {
            widgets::trace(&mut c[0], &an.envelope, 60.0, GREEN, "amplitude (envelope)", "");
            widgets::trace(&mut c[0], &an.instfreq.iter().map(|v| v / 1e3).collect::<Vec<_>>(), 60.0, CYAN, "frequency deviation", "k");
            widgets::constellation(&mut c[1], &an.iq, 124.0, if an.env_cv < 0.25 { 0.7 } else { 0.4 });
        });
        note(ui, "Analog signals show a smooth envelope/frequency; digital ones show steps or dots clustering in the IQ plot.");
    });
}

fn listen_selector(app: &mut App, ui: &mut egui::Ui) {
    use crate::modes::Listen;
    ui.label(RichText::new("LISTEN").color(GREEN_DIM));
    for (l, name, tip) in [
        (Listen::Off, "OFF", "silent — analyse only"),
        (Listen::Auto, "AUTO", "click a signal to hear it; WFM/AM/NFM picked from the band and width"),
        (Listen::Fixed(Demod::Wfm), "WFM", "broadcast FM"),
        (Listen::Fixed(Demod::Nfm), "NFM", "narrow FM: walkie-talkies, marine, ham"),
        (Listen::Fixed(Demod::Am), "AM", "airband voice"),
    ] {
        let sel = app.spec.listen == l;
        let b = egui::Button::new(RichText::new(name).color(if sel { BG } else { GREEN }).size(12.0)).fill(if sel { if l == Listen::Off { GREEN_DIM } else { AMBER } } else { PANEL2 });
        if ui.add(b).on_hover_text(tip).clicked() {
            app.spec.listen = l;
            app.engine.send(Cmd::Listen(l));
        }
    }
    let r = ui.add(egui::Slider::new(&mut app.spec.volume, 0.0..=2.0).show_value(false)).on_hover_text("volume");
    if r.changed() { app.engine.send(Cmd::Volume(app.spec.volume)); }
}

fn kvg(ui: &mut egui::Ui, k: &str, v: String) {
    ui.label(RichText::new(k).color(GREEN_DIM).size(11.5));
    ui.label(RichText::new(v).color(WHITE).size(11.5));
}

fn fmt_bw(hz: f64) -> String {
    if hz >= 1e3 { format!("{:.1} kHz", hz / 1e3) } else { format!("{hz:.0} Hz") }
}

fn rds_box(ui: &mut egui::Ui, r: &crate::dsp::rds::RdsInfo, stereo: bool) {
    egui::Frame::new().fill(BG).stroke(egui::Stroke::new(1.0, CYAN)).inner_margin(6.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("RDS").color(BG).background_color(CYAN).strong());
            let name = r.ps.clone().unwrap_or_else(|| if r.ps_partial.trim().is_empty() { "receiving…".into() } else { format!("{}…", r.ps_partial) });
            ui.label(RichText::new(name).color(CYAN).size(20.0).strong());
            if stereo { ui.label(RichText::new(" STEREO ").color(BG).background_color(GREEN)); }
            if r.tp { ui.label(RichText::new(" TP ").color(BG).background_color(AMBER)).on_hover_text("station carries traffic announcements"); }
        });
        if let Some(rt) = &r.radiotext { ui.label(RichText::new(rt).color(WHITE)); }
        ui.label(RichText::new(format!(
            "type: {}   PI: {}   groups: {}{}",
            r.pty_name(),
            r.pi.map(|p| format!("{p:04X}")).unwrap_or("—".into()),
            r.groups,
            r.clock.as_ref().map(|c| format!("   station clock: {c}")).unwrap_or_default()
        )).color(GREEN_DIM).size(11.0)).on_hover_text("PI = unique station code · type = programme type the station declares");
    });
}

// ------------------------------------------------------------------ SWEEP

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

pub fn adsb(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "03", "ADS-B SKY SCANNER", "aircraft broadcast their identity, position, altitude and speed on 1090 MHz — decoded live");
    let running = app.engine.is_running(ModeKind::Adsb);
    ui.horizontal_wrapped(|ui| {
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Adsb)) {
            if go { app.start(StartParams::Adsb); } else { app.engine.stop(); }
        }
        ui.separator();
        ui.label(RichText::new("RANGE").color(GREEN_DIM));
        let mut persist = false;
        let r = ui.add(egui::Slider::new(&mut app.engine.cfg.adsb_max_range_km, 5.0..=450.0).logarithmic(true).fixed_decimals(0).suffix(" km"));
        persist |= r.drag_stopped() || (r.changed() && !r.dragged());
        if ui.small_button("center on me").clicked() { app.radar_view = None; }
        if let Some(sel) = app.selected_plane {
            if ui.small_button("center on selected").clicked() {
                let s = app.engine.shared.lock();
                if let Some((Some(la), Some(lo))) = s.adsb.aircraft.get(&sel).map(|a| (a.lat, a.lon)) { app.radar_view = Some((la, lo)); }
            }
        }
        ui.separator();
        persist |= ui.checkbox(&mut app.engine.cfg.map_enabled, "MAP").on_hover_text("vector basemap from OpenFreeMap (cached in ~/wave-scanner-data/tiles)").changed();
        ui.add_enabled_ui(app.engine.cfg.map_enabled, |ui| {
            let r = ui.add(egui::Slider::new(&mut app.engine.cfg.map_opacity, 0.05..=1.0).text("opacity").fixed_decimals(2));
            persist |= r.drag_stopped() || (r.changed() && !r.dragged());
            persist |= ui.checkbox(&mut app.engine.cfg.map_labels, "labels").changed();
        });
        if persist {
            let c = &app.engine.cfg;
            app.cfg_edit.adsb_max_range_km = c.adsb_max_range_km;
            app.cfg_edit.map_enabled = c.map_enabled;
            app.cfg_edit.map_opacity = c.map_opacity;
            app.cfg_edit.map_labels = c.map_labels;
            let _ = c.save();
        }
    });
    ui.horizontal_wrapped(|ui| {
        gain_row(app, ui);
        ui.separator();
        location_row(app, ui);
    });
    egui::CollapsingHeader::new(RichText::new("OFFLINE DATA (map + aircraft database)").color(CYAN)).id_salt("offline").show(ui, |ui| offline_panel(app, ui));
    let (planes_owned, stats) = {
        let s = app.engine.shared.lock();
        let st = &s.adsb;
        let mut v: Vec<crate::state::Aircraft> = st.aircraft.values().cloned().collect();
        v.sort_by(|a, b| {
            let la = a.last_seen.map(|t| t.elapsed().as_secs() > 60).unwrap_or(true);
            let lb = b.last_seen.map(|t| t.elapsed().as_secs() > 60).unwrap_or(true);
            la.cmp(&lb).then(a.dist_km.unwrap_or(9e9).partial_cmp(&b.dist_km.unwrap_or(9e9)).unwrap())
        });
        let live = v.iter().filter(|a| a.last_seen.map(|t| t.elapsed().as_secs() < 60).unwrap_or(false)).count();
        (v, format!("{live} aircraft live · {} remembered (10 min) · {:.0} msg/s · {} frames · max range {:.0} km", st.aircraft.len(), st.rate_msgs, st.frames, st.max_range_seen_km))
    };
    note(ui, &stats);
    let planes: Vec<&crate::state::Aircraft> = planes_owned.iter().collect();
    let t = app.t0.elapsed().as_secs_f64();
    let station = (app.engine.cfg.station_lat, app.engine.cfg.station_lon);
    let view = app.radar_view.unwrap_or(station);
    let range = app.engine.cfg.adsb_max_range_km;
    let avail = ui.available_size();
    let side = (avail.x * 0.5).min(avail.y - 10.0).clamp(320.0, 1000.0);
    ui.horizontal_top(|ui| {
        let map = app.engine.cfg.map_enabled.then(|| widgets::RadarMap {
            tiles: &app.map_tiles,
            cache: &mut app.map_cache,
            opacity: app.engine.cfg.map_opacity,
            labels: app.engine.cfg.map_labels,
        });
        let inp = widgets::radar(ui, &planes, station, view, range, t, app.selected_plane, map, side);
        if let Some(icao) = inp.clicked { app.selected_plane = Some(icao); }
        if let Some(v) = inp.pan_to { app.radar_view = Some(v); }
        if inp.reset { app.radar_view = None; }
        if let Some(z) = inp.zoom {
            app.engine.cfg.adsb_max_range_km = (app.engine.cfg.adsb_max_range_km * z).clamp(5.0, 450.0);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            aircraft_table(app, ui, &planes, running);
            if let Some(a) = app.selected_plane.and_then(|i| planes.iter().find(|p| p.icao == i)) {
                ui.add_space(6.0);
                aircraft_details(app, ui, a);
            }
            ui.add_space(6.0);
            egui::CollapsingHeader::new(RichText::new("What do these mean?").color(CYAN)).show(ui, |ui| {
                for (k, v) in [
                    ("ICAO", "unique 24-bit transponder address of the airframe (like a MAC address); the first digits reveal the country of registration"),
                    ("CALLSIGN", "flight identity: 3-letter airline code + flight number (IBE3456 = Iberia 3456), or the registration for private aircraft (ECODU = EC-ODU, Spain)"),
                    ("ALT", "barometric altitude in feet (FL350 = 35,000 ft)"),
                    ("GS / TRK", "ground speed in knots (1 kt = 1.85 km/h) and track over ground in degrees (0 = north, 90 = east)"),
                    ("V/S", "vertical speed in feet/minute: + climbing, − descending"),
                    ("SQUAWK", "4-digit code assigned by air traffic control. 7700 emergency, 7600 radio failure, 7500 hijack, 7000 VFR"),
                    ("MSG", "messages received from that aircraft — more = stronger/closer signal"),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{k:<9}")).color(AMBER));
                        ui.label(RichText::new(v).color(WHITE).size(11.5));
                    });
                }
            });
        });
    });
}

fn aircraft_table(app: &mut App, ui: &mut egui::Ui, planes: &[&crate::state::Aircraft], running: bool) {
    egui::ScrollArea::vertical().id_salt("planes").max_height(ui.available_height().min(420.0).max(200.0)).show(ui, |ui| {
        egui::Grid::new("planes").striped(true).spacing(Vec2::new(10.0, 3.0)).show(ui, |ui| {
            for (h, tip) in [
                ("ICAO", "transponder address"), ("CALLSIGN", "flight id — hover for meaning"), ("OPERATOR", "decoded from the callsign"),
                ("ALT ft", "altitude"), ("GS kt", "ground speed"), ("TRK", "track °"), ("V/S", "ft/min"), ("SQWK", "ATC code"),
                ("DIST", "from you"), ("LAST SEEN", "local time — hover for UTC; kept 10 min"),
            ] {
                ui.label(RichText::new(h).color(AMBER).size(11.0)).on_hover_text(tip);
            }
            ui.end_row();
            for a in planes {
                let sel = app.selected_plane == Some(a.icao);
                let age = a.last_seen.map(|x| x.elapsed().as_secs()).unwrap_or(0);
                let col = if sel { CYAN } else if age > 60 { GREEN_DIM } else { WHITE };
                let c = |s: String| RichText::new(s).color(col).size(12.0);
                if ui.selectable_label(sel, c(format!("{:06X}", a.icao))).clicked() { app.selected_plane = Some(a.icao); }
                let cs = if a.callsign.is_empty() { "·".to_string() } else { a.callsign.clone() };
                let r = ui.label(c(cs));
                if !a.callsign.is_empty() { r.on_hover_text(adsb_info::explain_callsign(&a.callsign)); }
                let op = if a.callsign.len() >= 4 { adsb_info::airline(&a.callsign[..3]).map(|s| s.to_string()) } else { None }
                    .or_else(|| (!a.callsign.is_empty() && adsb_info::explain_callsign(&a.callsign).starts_with("registration")).then(|| "private / GA".to_string()))
                    .unwrap_or_else(|| "·".into());
                ui.label(c(truncate(&op, 18)));
                ui.label(c(a.alt_ft.map(|v| v.to_string()).unwrap_or("·".into())));
                ui.label(c(a.gs_kt.map(|v| format!("{v:.0}")).unwrap_or("·".into())));
                ui.label(c(a.track.map(|v| format!("{v:03.0}")).unwrap_or("·".into())));
                ui.label(c(a.vrate.map(|v| format!("{v:+}")).unwrap_or("·".into())));
                let sq = a.squawk.map(|v| format!("{v:04}")).unwrap_or("·".into());
                let r = ui.label(RichText::new(sq).color(if matches!(a.squawk, Some(7500 | 7600 | 7700)) { RED } else { col }).size(12.0));
                if let Some(m) = a.squawk.and_then(adsb_info::squawk_meaning) { r.on_hover_text(m); }
                ui.label(c(a.dist_km.map(|v| format!("{v:.0} km")).unwrap_or("·".into())));
                match &a.last_seen_utc {
                    Some(t) => { ui.label(RichText::new(if age < 3 { "now".into() } else { time::ago(t) }).color(col).size(11.5)).on_hover_text(format!("{}\n{}", time::hms(t), time::utc_tip(t))); }
                    None => { ui.label("·"); }
                }
                ui.end_row();
            }
        });
        if planes.is_empty() {
            note(ui, if running { "listening… aircraft appear within a minute if the antenna sees the sky (outdoors / high helps a lot)" } else { "press START to listen on 1090 MHz" });
        }
    });
}

fn aircraft_details(app: &mut App, ui: &mut egui::Ui, a: &crate::state::Aircraft) {
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{:06X}", a.icao)).color(CYAN).size(18.0).strong());
            ui.label(RichText::new(&a.callsign).color(WHITE).size(18.0));
            if !a.callsign.is_empty() { ui.label(RichText::new(adsb_info::explain_callsign(&a.callsign)).color(GREEN)); }
        });
        let info = if app.engine.cfg.online_lookups { app.lookups.get(a.icao, &a.callsign) } else { adsb_info::Lookup::Unknown };
        let offline = app.acdb.get(a.icao);
        let mut photo = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                egui::Grid::new("acd").spacing(Vec2::new(12.0, 1.0)).show(ui, |ui| {
                    if let Some(e) = &offline {
                        if !e.registration.is_empty() { kvg(ui, "registration", e.registration.clone()); ui.end_row(); }
                        if !e.model.is_empty() { kvg(ui, "aircraft", format!("{}{}{}", e.model, if e.icao_type.is_empty() { String::new() } else { format!(" ({})", e.icao_type) }, if e.military { " · MILITARY" } else { "" })); ui.end_row(); }
                    }
                    match &info {
                        adsb_info::Lookup::Done(i) if offline.is_some() => {
                            // the offline DB already gave registration/type: add operator, route, photo
                            if let Some(o) = &i.owner { kvg(ui, "operator", format!("{o}{}", i.owner_country.as_ref().map(|c| format!(", {c}")).unwrap_or_default())); ui.end_row(); }
                            if let (Some(o), Some(d)) = (&i.origin, &i.destination) {
                                kvg(ui, "route", format!("{} → {}", o.short(), d.short())); ui.end_row();
                                kvg(ui, "", format!("{} → {}", o.name, d.name)); ui.end_row();
                            }
                            photo = i.photo_url.clone();
                        }
                        adsb_info::Lookup::Done(i) => {
                            if let Some(r) = &i.registration { kvg(ui, "registration", r.clone()); ui.end_row(); }
                            let model = [i.manufacturer.clone(), i.model.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
                            if !model.is_empty() { kvg(ui, "aircraft", format!("{model}{}", i.icao_type.as_ref().map(|t| format!(" ({t})")).unwrap_or_default())); ui.end_row(); }
                            if let Some(o) = &i.owner { kvg(ui, "operator", format!("{o}{}", i.owner_country.as_ref().map(|c| format!(", {c}")).unwrap_or_default())); ui.end_row(); }
                            if let (Some(o), Some(d)) = (&i.origin, &i.destination) {
                                kvg(ui, "route", format!("{} → {}", o.short(), d.short())); ui.end_row();
                                kvg(ui, "", format!("{} → {}", o.name, d.name)); ui.end_row();
                            }
                            photo = i.photo_url.clone();
                        }
                        adsb_info::Lookup::Pending => { kvg(ui, "lookup", "asking adsbdb.com…".into()); ui.end_row(); }
                        adsb_info::Lookup::Unknown if !app.engine.cfg.online_lookups => {}
                        adsb_info::Lookup::Unknown => { if offline.is_none() { kvg(ui, "lookup", "not in the public database".into()); ui.end_row(); } }
                        adsb_info::Lookup::Failed(e, _) => { kvg(ui, "lookup", format!("offline? {}", truncate(e, 50))); ui.end_row(); }
                    }
                    if let Some((tc, cat)) = a.category { kvg(ui, "category", adsb_info::category_name(tc, cat).to_string()); ui.end_row(); }
                    kvg(ui, "ICAO block", icao_country(a.icao).to_string()); ui.end_row();
                    if let (Some(la), Some(lo)) = (a.lat, a.lon) { kvg(ui, "position", format!("{la:.4}, {lo:.4}")); ui.end_row(); }
                    if let (Some(d), Some(b)) = (a.dist_km, a.bearing) { kvg(ui, "from you", format!("{d:.1} km at {b:.0}° ({})", compass(b))); ui.end_row(); }
                    if let Some(alt) = a.alt_ft { kvg(ui, "altitude", format!("{alt} ft = {:.0} m", alt as f64 * 0.3048)); ui.end_row(); }
                    if let Some(gs) = a.gs_kt { kvg(ui, "speed", format!("{gs:.0} kt = {:.0} km/h", gs * 1.852)); ui.end_row(); }
                    if let Some(sq) = a.squawk { kvg(ui, "squawk", format!("{sq:04} {}", adsb_info::squawk_meaning(sq).unwrap_or(""))); ui.end_row(); }
                    if let Some(t) = &a.first_seen_utc { kvg(ui, "first heard", time::hms(t)); ui.end_row(); }
                    kvg(ui, "messages", format!("{}  ({:.1} dBFS)", a.msgs, 20.0 * a.signal.max(1e-6).log10())); ui.end_row();
                });
                ui.horizontal(|ui| {
                    ui.hyperlink_to("globe.adsbexchange.com", format!("https://globe.adsbexchange.com/?icao={:06x}", a.icao));
                    if !a.callsign.is_empty() { ui.hyperlink_to("flightradar24", format!("https://www.flightradar24.com/{}", a.callsign)); }
                });
                note(ui, "registration/type from the offline database (if downloaded); operator, route and photo from adsbdb.com when online lookups are on");
            });
            if let Some(url) = photo {
                if !app.photo_tex.contains_key(&url) {
                    if let Some(img) = app.lookups.photo(&url) {
                        let t = ui.ctx().load_texture(url.clone(), img, egui::TextureOptions::LINEAR);
                        app.photo_tex.insert(url.clone(), t);
                    }
                }
                if let Some(t) = app.photo_tex.get(&url) {
                    let sz = t.size_vec2();
                    let w = 240f32.min(ui.available_width());
                    ui.add(egui::Image::new(t).fit_to_exact_size(Vec2::new(w, w * sz.y / sz.x.max(1.0))));
                }
            }
        });
    });
}

fn icao_country(icao: u32) -> &'static str {
    match icao {
        0x340000..=0x37FFFF => "Spain",
        0x380000..=0x3BFFFF => "France",
        0x3C0000..=0x3FFFFF => "Germany",
        0x400000..=0x43FFFF => "United Kingdom",
        0x440000..=0x447FFF => "Austria",
        0x448000..=0x44FFFF => "Belgium",
        0x480000..=0x487FFF => "Netherlands",
        0x490000..=0x497FFF => "Portugal",
        0x4A8000..=0x4AFFFF => "Sweden",
        0x4B0000..=0x4B7FFF => "Switzerland",
        0x4B8000..=0x4BFFFF => "Turkey",
        0x4CA000..=0x4CAFFF => "Ireland",
        0x300000..=0x33FFFF => "Italy",
        0x020000..=0x027FFF => "Morocco",
        0xA00000..=0xAFFFFF => "United States",
        0xC00000..=0xC3FFFF => "Canada",
        0x896000..=0x896FFF => "UAE",
        0x06A000..=0x06AFFF => "Qatar",
        _ => "other",
    }
}

// ------------------------------------------------------------------ WEATHER

pub fn weather(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "04", "METEOR-M WEATHER SATELLITES", "Russian polar satellites send live Earth images (LRPT) on 137 MHz as they pass overhead, ~4–6 times a day");
    let running = app.engine.is_running(ModeKind::Weather);
    let armed = app.engine.armed.is_some();
    let sat_info = &SATS[app.wx.sat];
    let params = |app: &App| modes::weather::Params {
        sat_index: app.wx.sat,
        freq_hz: SATS[app.wx.sat].freqs_mhz[app.wx.freq_idx.min(SATS[app.wx.sat].freqs_mhz.len() - 1)] * 1e6,
        baud: if app.wx.baud80 { 80_000 } else { 72_000 },
        oqpsk: app.wx.oqpsk,
        record: app.wx.record,
        auto_decode: app.wx.auto_decode,
        until: None,
    };
    let obs = Observer { lat: app.engine.cfg.station_lat, lon: app.engine.cfg.station_lon, alt_m: app.engine.cfg.station_alt_m };
    let now = chrono::Utc::now();
    let (sats, passes, loading) = {
        let o = app.engine.orbit.lock();
        (o.sats.clone(), o.passes.clone(), o.loading)
    };
    // ---- next image banner
    let mine: Vec<crate::orbit::Pass> = passes.iter().filter(|p| p.sat == sat_info.name).cloned().collect();
    egui::Frame::new().fill(BG).stroke(egui::Stroke::new(1.0, CYAN)).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        match crate::orbit::next_image(&mine, &obs, now) {
            Some((p, day)) => {
                let live = p.aos <= now;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(if live { "IMAGE PASS IN PROGRESS" } else { "NEXT IMAGE" }).color(BG).background_color(CYAN).strong());
                    ui.label(RichText::new(if live { format!("ends {}", time::until(&p.los)) } else { time::until(&p.aos) }).color(CYAN).size(22.0).strong());
                    ui.label(RichText::new(format!("{} · {} → {} · max {:.0}° ({})", p.sat.replace("METEOR-", ""), time::day_hm(&p.aos), time::hms(&p.los), p.max_el, crate::orbit::pass_quality(p.max_el).0)).color(WHITE))
                        .on_hover_text(format!("AOS {}\nLOS {}", time::utc_tip(&p.aos), time::utc_tip(&p.los)));
                });
                ui.label(RichText::new(if day {
                    "DAYLIGHT pass → full colour visible image expected (plus infrared)"
                } else {
                    "NIGHT pass → infrared channels only (clouds, no colour)"
                }).color(if day { AMBER } else { GREEN_DIM }));
                let sd = crate::sdr::which(&app.engine.cfg.satdump_bin).is_some();
                note(ui, &format!(
                    "image ready ~1–3 min after the pass ends{}. Arm AUTO-CAPTURE and leave the app open, or press START when the countdown hits zero.",
                    if sd { " (SatDump decodes it automatically)" } else { " — install SatDump (AUR) to turn recordings into images" }
                ));
            }
            None => { ui.label(RichText::new(if loading { "computing passes…" } else { "no usable pass (≥18°) in the next 36 h" }).color(GREEN_DIM)); }
        }
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Weather)) {
            if go {
                let mut p = params(app);
                p.until = passes.iter().find(|x| x.sat == sat_info.name && x.aos <= now && x.los > now).map(|x| x.los);
                app.start(StartParams::Weather(p));
            } else {
                app.engine.armed = None;
                app.engine.stop();
            }
        }
        let arm_txt = if armed { "◉ ARMED — waits for the satellite (click to disarm)" } else { "◎ AUTO-CAPTURE NEXT PASS" };
        let b = egui::Button::new(RichText::new(arm_txt).color(if armed { BG } else { CYAN })).fill(if armed { CYAN } else { PANEL2 });
        if ui.add(b).on_hover_text("starts recording when the satellite rises, stops when it sets, then decodes. Keep the app open.").clicked() {
            app.engine.armed = if armed { None } else { Some(params(app)) };
            if !armed { crate::okay!("meteor", "auto-capture armed for {}", sat_info.name); }
        }
        ui.separator();
        ui.add_enabled_ui(!running, |ui| {
            ui.label(RichText::new("SATELLITE").color(GREEN_DIM));
            egui::ComboBox::from_id_salt("sat").selected_text(sat_info.name).show_ui(ui, |ui| {
                for (i, s) in SATS.iter().enumerate() { ui.selectable_value(&mut app.wx.sat, i, s.name); }
            });
            egui::ComboBox::from_id_salt("wxf").selected_text(format!("{:.3} MHz", sat_info.freqs_mhz[app.wx.freq_idx.min(sat_info.freqs_mhz.len() - 1)])).show_ui(ui, |ui| {
                for (i, f) in sat_info.freqs_mhz.iter().enumerate() { ui.selectable_value(&mut app.wx.freq_idx, i, format!("{f:.3} MHz")); }
            });
            ui.checkbox(&mut app.wx.baud80, "80k");
            ui.checkbox(&mut app.wx.oqpsk, "OQPSK");
            hint(ui, "Transmission mode. Default 137.900 MHz / 72k / OQPSK. Operators change these occasionally — if the constellation never locks during a good pass, try 137.100 or 80k.");
            ui.checkbox(&mut app.wx.record, "record");
            ui.checkbox(&mut app.wx.auto_decode, "decode after pass");
        });
    });
    gain_row(app, ui);
    note(ui, "Antenna: a V-dipole (two 53 cm arms at 120°, flat, pointing N–S) or a QFH, outdoors with open sky. The stock whip will mostly hear noise.");
    ui.add_space(6.0);

    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                section(ui, "UPCOMING PASSES");
                if loading { ui.spinner(); }
                if ui.small_button("refresh orbits").clicked() { app.engine.reload_orbits(true); }
                hint(ui, "AOS = satellite rises, LOS = sets. Higher max elevation = stronger signal & bigger image. day = colour image, night = infrared only.");
            });
            if let Some(s) = sats.first() { note(ui, &format!("orbit data: {} · times in {}", s.tle_source, time::tz())); }
            egui::Grid::new("passes").striped(true).spacing(Vec2::new(10.0, 2.0)).show(ui, |ui| {
                for h in ["SAT", "RISES", "SETS", "MAX", "QUALITY", "LIGHT", "DIR", "STARTS"] { ui.label(RichText::new(h).color(AMBER).size(11.0)); }
                ui.end_row();
                for p in passes.iter().filter(|p| p.los > now).take(14) {
                    let live = p.aos <= now;
                    let (ql, q) = crate::orbit::pass_quality(p.max_el);
                    let day = crate::orbit::sun_elevation(obs.lat, obs.lon, &p.tca) > 5.0;
                    let col = if live { CYAN } else if q >= 3 { GREEN } else if q == 2 { WHITE } else { GREEN_DIM };
                    let c = |s: String| RichText::new(s).color(col).size(11.5);
                    let key = (p.sat.clone(), p.aos.timestamp());
                    let sel = app.wx.sel_pass.as_ref() == Some(&key);
                    if ui.selectable_label(sel, c(p.sat.replace("METEOR-", ""))).on_hover_text("click for details").clicked() {
                        app.wx.sel_pass = if sel { None } else { Some(key) };
                    }
                    ui.label(c(time::day_hm(&p.aos))).on_hover_text(time::utc_tip(&p.aos));
                    ui.label(c(p.los.with_timezone(&time::tz()).format("%H:%M").to_string())).on_hover_text(time::utc_tip(&p.los));
                    ui.label(c(format!("{:.0}°", p.max_el)));
                    ui.label(c(ql.to_string()));
                    ui.label(RichText::new(if day { "day" } else { "night" }).color(if day { AMBER } else { GREEN_DIM }).size(11.5)).on_hover_text(if day { "daylight: colour image" } else { "night: infrared only" });
                    ui.label(c(format!("{}→{}", compass(p.aos_az), compass(p.los_az))));
                    ui.label(c(if live { "NOW".into() } else { time::until(&p.aos) }));
                    ui.end_row();
                }
            });
            note(ui, "click a satellite name for the pass details");
        });
        let selected = app.wx.sel_pass.as_ref().and_then(|(n, a)| passes.iter().find(|p| &p.sat == n && p.aos.timestamp() == *a)).cloned();
        if let Some(p) = &selected {
            ui.add_space(6.0);
            pass_details(app, ui, p, &sats, &obs);
        }
        ui.add_space(6.0);
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, "SKY VIEW");
            let cols = [CYAN, MAGENTA, AMBER];
            let mut pts = vec![];
            let mut track = vec![];
            for (i, s) in sats.iter().enumerate() {
                if let Some(l) = s.look(&obs, &now) {
                    pts.push((s.info.name.replace("METEOR-", ""), l.az, l.el, cols[i % 3]));
                }
            }
            if let Some(p) = selected.as_ref().or_else(|| passes.iter().find(|p| p.los > now)) {
                if let Some(s) = sats.iter().find(|s| s.info.name == p.sat) {
                    let mut t = p.aos;
                    while t <= p.los {
                        if let Some(l) = s.look(&obs, &t) { track.push((l.az, l.el)); }
                        t += chrono::Duration::seconds(20);
                    }
                }
            }
            ui.horizontal(|ui| {
                widgets::skyplot(ui, &pts, &track, 220.0);
                ui.vertical(|ui| {
                    for (n, az, el, c) in &pts {
                        ui.label(RichText::new(n.to_string()).color(*c));
                        ui.label(RichText::new(if *el > 0.0 { format!("  above you: az {az:.0}° el {el:.0}°") } else { format!("  below horizon ({el:.0}°)") }).color(if *el > 0.0 { WHITE } else { GREEN_DIM }).size(11.0));
                    }
                    note(ui, "center = straight up, edge = horizon. Cyan line = selected (or next) pass.");
                });
            });
        });

        let ui = &mut cols[1];
        let s = app.engine.shared.lock();
        let w = &s.weather;
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                section(ui, "RECEIVER");
                hint(ui, "The IQ plot shows the satellite's digital signal. 4 tight dots = locked and decodable. A fuzzy ring = noise (satellite not overhead, weak antenna or wrong mode).");
            });
            ui.horizontal(|ui| {
                widgets::constellation(ui, &w.constellation, 190.0, w.lock);
                ui.vertical(|ui| {
                    let lc = if w.lock > 0.6 { GREEN } else if w.lock > 0.35 { AMBER } else { RED };
                    widgets::meter(ui, "LOCK", w.lock, &format!("{:.0}%", w.lock * 100.0), lc);
                    widgets::meter(ui, "SIGNAL", ((w.signal_db + 60.0) / 50.0).clamp(0.0, 1.0), &format!("{:.1} dB", w.signal_db), GREEN);
                    kv(ui, "doppler", format!("{:+.0} Hz", w.doppler_hz));
                    kv(ui, "carrier", format!("{:+.0} Hz", w.carrier_hz));
                    if let (Some(az), Some(el)) = (w.az, w.el) { kv(ui, "satellite", format!("az {az:.0}° el {el:.0}°")); }
                    if let Some(r) = &w.recording {
                        kv(ui, "recording", format!("{:.1} MB", w.recorded_bytes as f64 / 1e6));
                        ui.label(RichText::new(truncate(&r.file_name().unwrap_or_default().to_string_lossy(), 48)).color(GREEN_DIM).size(10.0));
                    }
                    if w.decoding { ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("SatDump decoding…").color(CYAN)); }); }
                });
            });
        });
        let images = w.images.clone();
        drop(s);
        ui.add_space(6.0);
        recordings_panel(app, ui);
        ui.add_space(6.0);
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            section(ui, "TOOLS");
            ui.horizontal_wrapped(|ui| {
                ui.label("decode a recording (.cs16):");
                let mut recs: Vec<std::path::PathBuf> = std::fs::read_dir(app.engine.cfg.data_dir.join("meteor")).map(|d| d.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().map(|x| x == "cs16").unwrap_or(false)).collect()).unwrap_or_default();
                recs.sort();
                recs.reverse();
                egui::ComboBox::from_id_salt("recs").selected_text(format!("RECORDINGS ({})", recs.len())).show_ui(ui, |ui| {
                    for r in &recs {
                        let mb = std::fs::metadata(r).map(|m| m.len() as f64 / 1e6).unwrap_or(0.0);
                        if ui.selectable_label(false, format!("{}  ({mb:.0} MB)", r.file_name().unwrap_or_default().to_string_lossy())).clicked() {
                            app.wx.satdump_in = r.display().to_string();
                        }
                    }
                });
                ui.add(egui::TextEdit::singleline(&mut app.wx.satdump_in).hint_text("…or paste a path").desired_width(300.0));
                if ui.button("decode").clicked() {
                    // be forgiving: "~/…", quotes, or a folder prefix pasted in front of a full path
                    let mut t = app.wx.satdump_in.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
                    if let Some(i) = t.rfind("//") { t = t[i + 1..].to_string(); }
                    if let Some(rest) = t.strip_prefix("~/") { t = dirs::home_dir().unwrap_or_default().join(rest).display().to_string(); }
                    let mut p = std::path::PathBuf::from(&t);
                    if p.is_relative() { p = app.engine.cfg.data_dir.join("meteor").join(&p); }
                    app.wx.satdump_in = p.display().to_string();
                    if p.exists() { modes::weather::spawn_satdump(&app.engine.cfg, &app.engine.shared, &p, if app.wx.baud80 { 80_000 } else { 72_000 }); }
                    else { crate::error!("satdump", "file not found: {}", p.display()); }
                }
            });
            ui.horizontal(|ui| {
                ui.label("old NOAA APT .wav → png:");
                ui.add(egui::TextEdit::singleline(&mut app.wx.apt_in).hint_text("path").desired_width(240.0));
                if ui.button("decode").clicked() {
                    let p = std::path::PathBuf::from(app.wx.apt_in.trim());
                    let out = app.engine.cfg.subdir("apt").join(format!("{}.png", p.file_stem().unwrap_or_default().to_string_lossy()));
                    match modes::apt::decode_wav(&p, &out) {
                        Ok((w, h)) => {
                            crate::okay!("apt", "decoded {w}×{h} → {}", out.display());
                            app.engine.shared.lock().weather.images.push(out);
                        }
                        Err(e) => crate::error!("apt", "{e:#}"),
                    }
                }
            });
        });
        ui.add_space(6.0);
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                section(ui, &format!("IMAGES ({})", images.len()));
                if ui.small_button("rescan").clicked() {
                    let imgs = modes::weather::find_pngs(&app.engine.cfg.data_dir);
                    app.engine.shared.lock().weather.images = imgs;
                }
                if ui.small_button("open folder").clicked() {
                    let _ = std::process::Command::new("xdg-open").arg(app.engine.cfg.subdir("meteor")).spawn();
                }
            });
            if images.is_empty() { note(ui, "no images yet — capture a good pass"); }
            egui::ScrollArea::horizontal().id_salt("thumbs").show(ui, |ui| {
                ui.horizontal(|ui| {
                    for p in images.iter().rev().take(40) {
                        if let Some(t) = texture_for(app, ui.ctx(), p) {
                            let sz = t.size_vec2();
                            let h = 90.0;
                            let img = egui::Image::new(&t).fit_to_exact_size(Vec2::new(h * sz.x / sz.y.max(1.0), h)).sense(egui::Sense::click());
                            if ui.add(img).on_hover_text(p.display().to_string()).clicked() {
                                app.wx.selected_img = Some(p.clone());
                            }
                        }
                    }
                });
            });
            if let Some(p) = app.wx.selected_img.clone() {
                if let Some(t) = texture_for(app, ui.ctx(), &p) {
                    let sz = t.size_vec2();
                    let w = ui.available_width();
                    ui.add(egui::Image::new(&t).fit_to_exact_size(Vec2::new(w, w * sz.y / sz.x.max(1.0))));
                    note(ui, &p.display().to_string());
                }
            }
        });
    });
}

// ------------------------------------------------------------------ RADIO

pub fn radio(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "05", "RADIO RECEIVER", "listen: FM broadcast (with station name), airband AM, walkie-talkies, marine and ham radio — plus a channel scanner");
    let running = app.engine.is_running(ModeKind::Radio);
    let params = |app: &App, scan: bool| modes::radio::Params {
        freq_hz: app.radio.freq_mhz * 1e6,
        demod: app.radio.demod,
        squelch_db: app.radio.squelch,
        volume: app.radio.volume,
        scan: scan.then(|| ScanCfg { start_hz: app.radio.scan_start * 1e6, end_hz: app.radio.scan_end * 1e6, step_hz: app.radio.scan_step_khz * 1e3, voice_only: app.radio.voice_only }),
    };
    ui.horizontal_wrapped(|ui| {
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Radio)) {
            if go { app.start(StartParams::Radio(params(app, false))); } else { app.engine.stop(); }
        }
        ui.separator();
        ui.label(RichText::new("MODE").color(GREEN_DIM));
        for (d, tip) in [(Demod::Wfm, "wide FM: broadcast radio (87.5–108 MHz)"), (Demod::Nfm, "narrow FM: walkie-talkies, marine, ham, taxis"), (Demod::Am, "AM: aircraft voice (118–137 MHz)")] {
            let sel = app.radio.demod == d;
            let b = egui::Button::new(RichText::new(format!(" {} ", d.name())).color(if sel { BG } else { GREEN }).size(14.0)).fill(if sel { GREEN } else { PANEL2 });
            if ui.add(b).on_hover_text(tip).clicked() {
                app.radio.demod = d;
                app.engine.send(Cmd::Demod(d));
            }
        }
        ui.separator();
        let groups = vec![
            ("FM BROADCAST", vec![("FM 98.0", 98.0, Demod::Wfm), ("FM 104.5", 104.5, Demod::Wfm)]),
            ("AVIATION (AM)", vec![("Emergency guard", 121.5, Demod::Am), ("Airband 119.35", 119.35, Demod::Am)]),
            ("WALKIE-TALKIE", vec![("PMR446 ch1", 446.00625, Demod::Nfm), ("PMR446 ch8", 446.09375, Demod::Nfm)]),
            ("MARINE / HAM", vec![("Marine ch16 distress", 156.8, Demod::Nfm), ("2 m calling", 145.5, Demod::Nfm), ("ISS downlink", 145.8, Demod::Nfm)]),
        ];
        if let Some((f, d)) = preset_menu(ui, "radio_presets", &groups) {
            app.radio.freq_mhz = f;
            if app.radio.demod != d { app.radio.demod = d; app.engine.send(Cmd::Demod(d)); }
            if running { app.engine.send(Cmd::Tune(f * 1e6)); }
        }
        // learned stations
        let stations: Vec<(u64, String)> = app.engine.shared.lock().stations.iter().map(|(k, v)| (*k, v.clone())).collect();
        if !stations.is_empty() {
            egui::ComboBox::from_id_salt("stations").selected_text(format!("STATIONS ({})", stations.len())).show_ui(ui, |ui| {
                note(ui, "learned from RDS");
                for (k, n) in &stations {
                    if ui.selectable_label(false, format!("{:>7.2}  {n}", *k as f64 / 1e3)).clicked() {
                        app.radio.freq_mhz = *k as f64 / 1e3;
                        if app.radio.demod != Demod::Wfm { app.radio.demod = Demod::Wfm; app.engine.send(Cmd::Demod(Demod::Wfm)); }
                        if running { app.engine.send(Cmd::Tune(app.radio.freq_mhz * 1e6)); }
                    }
                }
            });
        }
    });
    let (rs, row, center, span, rds, stereo) = {
        let s = app.engine.shared.lock();
        (
            (s.radio.freq_hz, s.radio.signal_db, s.radio.squelch_open, s.radio.audio_level, s.radio.scanning, s.radio.audio_ok, s.radio.hits.clone()),
            s.spectrum.row.clone(), s.spectrum.center_hz, s.spectrum.span_hz, s.radio.rds.clone(), s.radio.stereo,
        )
    };
    let (rf, sig, open, lvl, scanning, audio_ok, hits) = rs;
    let (ctcss, digital, digital_recent, scan_range, scan_levels) = {
        let s = app.engine.shared.lock();
        (s.radio.ctcss, s.radio.digital.clone(), s.radio.digital_at.map(|t| t.elapsed().as_secs() < 3).unwrap_or(false), s.radio.scan_range, s.radio.scan_levels.clone())
    };
    if running && scanning { app.radio.freq_mhz = rf / 1e6; }
    let known = app.engine.shared.lock().station_name(app.radio.freq_mhz * 1e6).cloned();
    ui.add_space(4.0);
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let mut changed = false;
                for (lbl, d) in [("◀◀", -10.0), ("◀", -1.0)] {
                    if ui.button(lbl).clicked() { app.radio.freq_mhz += d * app.radio.step_khz / 1e3; changed = true; }
                }
                changed |= ui.add(egui::DragValue::new(&mut app.radio.freq_mhz).range(24.0..=1766.0).speed(app.radio.step_khz / 1e3 / 4.0).fixed_decimals(4)).changed();
                ui.label(RichText::new("MHz").color(GREEN_DIM));
                for (lbl, d) in [("▶", 1.0), ("▶▶", 10.0)] {
                    if ui.button(lbl).clicked() { app.radio.freq_mhz += d * app.radio.step_khz / 1e3; changed = true; }
                }
                egui::ComboBox::from_id_salt("step").selected_text(format!("step {} kHz", app.radio.step_khz)).show_ui(ui, |ui| {
                    for s in [5.0, 6.25, 8.33, 12.5, 25.0, 100.0, 200.0, 1000.0] { ui.selectable_value(&mut app.radio.step_khz, s, format!("{s} kHz")); }
                });
                if changed && running { app.engine.send(Cmd::Tune(app.radio.freq_mhz * 1e6)); }
            });
            // tuning knob: span scales with the step (±50 steps), snaps to the step
            let st = app.radio.step_khz / 1e3;
            let before = app.radio.freq_mhz;
            let span = (st * 50.0).clamp(0.1, 10.0);
            let k = ui.horizontal(|ui| {
                ui.label(RichText::new("TUNE").color(GREEN_DIM));
                ui.label(RichText::new(format!("-{}", if span >= 1.0 { format!("{span:.0}M") } else { format!("{:.0}k", span * 1e3) })).color(GREEN_DARK).size(10.5));
                let k = widgets::tune_slider(ui, "radio", &mut app.radio.freq_mhz, span, st, (ui.available_width() - 60.0).clamp(120.0, 460.0));
                ui.label(RichText::new(format!("+{}", if span >= 1.0 { format!("{span:.0}M") } else { format!("{:.0}k", span * 1e3) })).color(GREEN_DARK).size(10.5));
                k
            }).inner;
            if k && (app.radio.freq_mhz - before).abs() > 1e-7 && running {
                app.engine.send(Cmd::Tune(app.radio.freq_mhz * 1e6)); // pauses a running scan
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{:.4}", app.radio.freq_mhz)).size(42.0).color(if open && running { AMBER } else { GREEN }).strong());
                ui.vertical(|ui| {
                    if let Some(n) = rds.as_ref().and_then(|r| r.ps.clone()).or(known.clone()) {
                        ui.label(RichText::new(n).color(CYAN).size(22.0).strong());
                    }
                    ui.label(RichText::new(band_name(app.radio.freq_mhz * 1e6)).color(GREEN_DIM));
                    if let Some(ch) = channel_info(app.radio.freq_mhz * 1e6) { ui.label(RichText::new(ch).color(GREEN)); }
                });
            });
            widgets::meter(ui, "SIGNAL", ((sig + 80.0) / 70.0).clamp(0.0, 1.0), &format!("{sig:.1} dBFS"), if open { AMBER } else { GREEN });
            widgets::meter(ui, "AUDIO", (lvl * 2.0).clamp(0.0, 1.0), if open { "squelch open" } else { "muted (below squelch)" }, if open { AMBER } else { GREEN_DIM });
            let rec = app.engine.shared.lock().radio.recording.clone();
            ui.horizontal(|ui| {
                match &rec {
                    Some((p, secs)) => {
                        if ui.add(egui::Button::new(RichText::new("■ STOP REC").color(BG).strong()).fill(RED)).clicked() { app.engine.send(Cmd::Record(false)); }
                        ui.label(RichText::new(format!("● {:02}:{:02}  {}", (*secs as u32) / 60, (*secs as u32) % 60, p.file_name().unwrap_or_default().to_string_lossy())).color(RED).size(11.5));
                    }
                    None => {
                        if ui.add_enabled(running, egui::Button::new(RichText::new("● REC").color(RED))).on_hover_text(format!("record what you hear to a WAV file in {}/radio", app.engine.cfg.data_dir.display())).clicked() {
                            app.engine.send(Cmd::Record(true));
                        }
                    }
                }
            });
            if running && !audio_ok { ui.label(RichText::new("[!] no audio device — meter only").color(RED)); }
            ui.horizontal(|ui| {
                ui.label(RichText::new("SQUELCH").color(GREEN_DIM));
                if ui.add(egui::Slider::new(&mut app.radio.squelch, -90.0..=0.0).suffix(" dB")).changed() { app.engine.send(Cmd::Squelch(app.radio.squelch)); }
                hint(ui, "Mutes audio unless the signal is stronger than this. Set it just above the noise so you only hear real transmissions.");
                if ui.small_button("just above noise").clicked() { app.radio.squelch = sig + 3.0; app.engine.send(Cmd::Squelch(app.radio.squelch)); }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("VOLUME ").color(GREEN_DIM));
                if ui.add(egui::Slider::new(&mut app.radio.volume, 0.0..=2.0)).changed() { app.engine.send(Cmd::Volume(app.radio.volume)); }
            });
            gain_row(app, ui);
        });
        let ui = &mut cols[1];
        if app.radio.demod == Demod::Wfm {
            match &rds {
                Some(r) => rds_box(ui, r, stereo),
                None => {
                    widgets::panel_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        section(ui, "STATION INFO (RDS)");
                        note(ui, if running { "listening for RDS data… (needs a reasonably strong station; takes 2–10 s)" } else { "FM stations broadcast their name and now-playing text. START to read it." });
                    });
                }
            }
            ui.add_space(6.0);
        }
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                section(ui, "SCANNER");
                hint(ui, "Steps through a range of channels and stops wherever someone transmits (squelch opens). Set the squelch first!");
            });
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::DragValue::new(&mut app.radio.scan_start).range(24.0..=1766.0).speed(0.1).prefix("from ").suffix(" MHz"));
                ui.add(egui::DragValue::new(&mut app.radio.scan_end).range(24.0..=1766.0).speed(0.1).prefix("to ").suffix(" MHz"));
                ui.add(egui::DragValue::new(&mut app.radio.scan_step_khz).range(1.0..=1000.0).prefix("step ").suffix(" kHz"));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("ranges:").color(GREEN_DIM));
                for (n, a, b, s, d, tip) in [
                    ("airband", 118.0, 137.0, 25.0, Demod::Am, "aircraft and control towers (AM)"),
                    ("PMR446", 446.00625, 446.19375, 12.5, Demod::Nfm, "licence-free walkie-talkies, 16 channels"),
                    ("marine", 156.0, 162.025, 25.0, Demod::Nfm, "ships and ports (rare inland)"),
                    ("2 m ham voice", 144.5, 146.0, 12.5, Demod::Nfm, "amateur radio 2 m FM: simplex 145.200–145.5875, calling 145.500, repeaters 145.600–145.7875"),
                    ("2 m repeaters", 145.5875, 145.8, 12.5, Demod::Nfm, "amateur repeater outputs (R0–R7) — the busiest place for ham voice"),
                    ("70 cm ham voice", 430.0, 440.0, 12.5, Demod::Nfm, "amateur radio 70 cm: simplex 433.400–433.575, repeaters ~438.6–439.4 (also DMR)"),
                    ("70 cm repeaters", 438.6, 439.45, 12.5, Demod::Nfm, "70 cm repeater outputs (analog FM and DMR) — tick 'voice only' to skip DMR"),
                ] {
                    if ui.small_button(n).on_hover_text(tip).clicked() {
                        app.radio.scan_start = a; app.radio.scan_end = b; app.radio.scan_step_khz = s; app.radio.demod = d; app.engine.send(Cmd::Demod(d));
                        if n.contains("ham") || n.contains("repeaters") { app.radio.voice_only = true; }
                    }
                }
                ui.checkbox(&mut app.radio.voice_only, "voice only").on_hover_text("stop only on analog voice: channels that analyse as digital (DMR, dPMR, data bursts) are skipped automatically. Applies when the scan starts.");
                let txt = if running && scanning { "■ STOP SCAN" } else { "» SCAN" };
                if ui.button(RichText::new(txt).color(CYAN)).clicked() {
                    if running && scanning { app.engine.send(Cmd::Scan(None)); }
                    else if running { app.engine.send(Cmd::Scan(params(app, true).scan)); }
                    else { app.start(StartParams::Radio(params(app, true))); }
                }
            });
            if !(running && scanning) {
                note(ui, "How it works: pick a range (or type from/to/step), press » SCAN. It tunes channel after channel (~5 per second) \
and STOPS by itself on any channel where someone transmits, so you hear them. When they stop talking it waits 1.5 s for a reply, then continues. \
It loops until you press STOP SCAN. Everything it found is listed under ACTIVITY FOUND.");
            }
            if let (true, Some((a, b, st))) = (running && scanning, scan_range) {
                let (status, thr, locked, paused) = { let s = app.engine.shared.lock(); (s.radio.scan_status.clone(), s.radio.scan_threshold, s.radio.lockouts.len(), s.radio.scan_paused) };
                let stopped = status.starts_with("STOPPED") || status.starts_with("waiting") || paused.is_some();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if status.is_empty() { "starting…".to_string() } else { status }).color(if stopped { AMBER } else { CYAN }).strong());
                    if let Some(p) = paused {
                        if ui.add(egui::Button::new(RichText::new("▶ RESUME").color(BG).strong()).fill(GREEN)).on_hover_text(format!("continue scanning from {:.4} MHz", p / 1e6)).clicked() {
                            app.engine.send(Cmd::ScanResume);
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("now {:.4} MHz · range {:.4} → {:.4} · {} channels", rf / 1e6, a / 1e6, b / 1e6, scan_levels.len())).color(WHITE).size(11.5));
                    ui.label(RichText::new(format!("· stops above {thr:.0} dB")).color(GREEN_DIM).size(11.5))
                        .on_hover_text("the squelch actually used: your SQUELCH setting, but never less than 8 dB above the noise the scanner measures — so plain noise can't stop it");
                    if ui.small_button("skip ▶").on_hover_text("leave this channel now").clicked() { app.engine.send(Cmd::ScanSkip { lockout: false }); }
                    if ui.small_button("lock out x").on_hover_text("skip this channel for the rest of the session (stuck carriers, interference)").clicked() { app.engine.send(Cmd::ScanSkip { lockout: true }); }
                    if locked > 0 { ui.label(RichText::new(format!("{locked} locked out")).color(GREEN_DIM).size(11.0)); }
                });
                if let Some(f) = widgets::scan_strip(ui, &scan_levels, a, st, rf, app.radio.squelch) {
                    app.radio.freq_mhz = f / 1e6;
                    app.engine.send(Cmd::Tune(f));
                }
                note(ui, "bars = signal level on each channel as the scanner passed it (amber = above squelch). Click a bar to tune there.");
            }
            if !hits.is_empty() {
                ui.label(RichText::new("ACTIVITY FOUND").color(GREEN_DIM).size(11.0));
                egui::ScrollArea::vertical().id_salt("hits").max_height(110.0).show(ui, |ui| {
                    for (t, f, db) in hits.iter().take(40) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(t).color(GREEN_DIM).size(11.5));
                            freq_link(app, ui, *f);
                            ui.label(RichText::new(format!("{db:.1} dB  {}", channel_info(*f).unwrap_or_default())).color(WHITE).size(11.5));
                            if ui.small_button("tune").clicked() {
                                app.radio.freq_mhz = f / 1e6;
                                app.engine.send(Cmd::Tune(*f));
                            }
                        });
                    }
                });
            }
        });
    });
    if app.radio.demod == Demod::Nfm && running {
        ui.add_space(6.0);
        widgets::panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                section(ui, "TRANSMISSION");
                hint(ui, "Analog walkie-talkies (PMR446, hunting/business radios) send plain FM voice: you hear it directly. Many add a sub-audible CTCSS tone (\"privacy code\") — shown here. Digital radios (DMR, dPMR) sound like a buzz: their IDs are decoded below; the voice itself (AMBE codec) can't be decoded.");
            });
            let f = app.radio.freq_mhz * 1e6;
            let sk = app.engine.shared.lock().radio.signal_kind.clone();
            let digital_recent = digital_recent || sk.as_deref().map(|k| k.contains("FSK") || k.contains("pager")).unwrap_or(false);
            let kind = if digital_recent { ("DIGITAL", "data/voice bursts — see decoded below", MAGENTA) }
                else if open { ("ANALOG FM VOICE", "you should hear it", GREEN) }
                else { ("—", "waiting for a transmission (squelch closed)", GREEN_DIM) };
            ui.horizontal(|ui| {
                ui.label(RichText::new(kind.0).color(kind.2).strong().size(16.0));
                ui.label(RichText::new(kind.1).color(GREEN_DIM));
            });
            if let Some(k) = &sk { ui.label(RichText::new(format!("analysis: {k}")).color(CYAN).size(11.5)); }
            ui.horizontal(|ui| {
                ui.label(RichText::new("CTCSS").color(GREEN_DIM));
                match ctcss {
                    Some(t) => {
                        let code = crate::dsp::ctcss::pmr_code(t).map(|c| format!("  =  walkie privacy code {c}")).unwrap_or_default();
                        ui.label(RichText::new(format!("{t:.1} Hz{code}")).color(CYAN).strong());
                    }
                    None => { ui.label(RichText::new(if open { "none detected (open channel, or listening…)" } else { "—" }).color(GREEN_DIM)); }
                }
                if let Some(ch) = channel_info(f) { ui.label(RichText::new(format!("· {ch}")).color(GREEN)); }
            });
            if !digital.is_empty() {
                egui::ScrollArea::vertical().id_salt("rdig").max_height(120.0).show(ui, |ui| {
                    for (t, p, m) in &digital {
                        ui.label(RichText::new(format!("{t}  {p:<6} {m}")).color(WHITE).size(11.5));
                    }
                });
            }
        });
    }
    if running {
        if let Some(f) = widgets::spectrum(ui, &row, center, span, (app.spec.db_min, app.spec.db_max), 150.0, &[(center, AMBER)]) {
            // tune exactly where clicked (100 Hz resolution)
            let f = (f / 100.0).round() * 100.0;
            app.radio.freq_mhz = f / 1e6;
            app.engine.send(Cmd::Tune(f)); // pauses a running scan; RESUME continues it
        }
        note(ui, if scanning { "click the spectrum to tune exactly there — the scan pauses, RESUME continues where it was" } else { "click the spectrum to tune exactly there" });
        widgets::waterfall(ui, &app.wf_tex, 120.0);
    }
}

// ------------------------------------------------------------------ DIGITAL DATA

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

pub fn ism(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "06", "ISM SENSORS", "weather stations, tyre-pressure sensors, doorbells, remotes, meters — 200+ device types decoded by rtl_433");
    let have = crate::sdr::which(&app.engine.cfg.rtl_433_bin).is_some();
    if !have {
        egui::Frame::new().fill(BG).stroke(egui::Stroke::new(1.0, AMBER)).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("rtl_433 is not installed — this page needs it. It's in the Arch repos:").color(AMBER));
            ui.horizontal(|ui| {
                ui.label(RichText::new("  sudo pacman -S rtl_433").color(WHITE).monospace().size(15.0));
                if ui.small_button("copy").clicked() { ui.ctx().copy_text("sudo pacman -S rtl_433".into()); }
                if ui.small_button("re-check").clicked() { app.tools = super::app::check_tools(&app.engine.cfg); }
            });
        });
        ui.add_space(6.0);
    }
    let running = app.engine.is_running(ModeKind::Ism);
    ui.horizontal_wrapped(|ui| {
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Ism)) {
            if go { app.start(StartParams::Ism(modes::ism::Params { freq_hz: app.ism.freq_mhz * 1e6 })); } else { app.engine.stop(); }
        }
        ui.label(RichText::new("BAND").color(GREEN_DIM));
        ui.add_enabled_ui(!running, |ui| {
            for (f, tip) in [(433.92, "cheap weather stations, remotes, doorbells, car keys"), (868.3, "smart-home, alarms, utility meters (Europe)"), (868.95, "wireless M-Bus meters"), (315.0, "US / Asian devices, some TPMS")] {
                ui.selectable_value(&mut app.ism.freq_mhz, f, format!("{f} MHz")).on_hover_text(tip);
            }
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
        section(ui, &format!("DEVICES HEARD ({})", devs.len()));
        egui::Grid::new("ism_dev").striped(true).spacing(Vec2::new(12.0, 3.0)).show(ui, |ui| {
            for h in ["MODEL", "ID", "PACKETS", "LAST", "READINGS"] { ui.label(RichText::new(h).color(AMBER).size(11.0)); }
            ui.end_row();
            for d in &devs {
                ui.label(RichText::new(&d.model).color(CYAN));
                ui.label(RichText::new(&d.id).color(WHITE));
                ui.label(RichText::new(d.count.to_string()).color(WHITE));
                ui.label(RichText::new(&d.last).color(GREEN_DIM));
                let r: Vec<String> = d.fields.iter().filter(|(k, _)| !matches!(k.as_str(), "rssi" | "snr" | "noise" | "mod" | "freq" | "freq1" | "freq2")).map(|(k, v)| format!("{k}={v}")).collect();
                ui.label(RichText::new(truncate(&r.join("  "), 140)).color(WHITE).size(11.5));
                ui.end_row();
            }
        });
        if devs.is_empty() { note(ui, if running { "waiting for transmissions… most sensors send every 30–60 s" } else { "press START" }); }
    });
    ui.add_space(6.0);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        section(ui, "RAW EVENTS");
        for e in &evs {
            ui.label(RichText::new(format!("{} {:<22} #{:<10} {}", e.time, truncate(&e.model, 22), truncate(&e.id, 10), e.summary)).color(WHITE).size(11.5));
        }
    });
}

fn texture_for(app: &mut App, ctx: &egui::Context, p: &std::path::Path) -> Option<egui::TextureHandle> {
    if let Some(t) = app.img_tex.get(p) { return Some(t.clone()); }
    let img = image::open(p).ok()?;
    let img = if img.width() > 1600 { img.resize(1600, 1600 * img.height() / img.width().max(1), image::imageops::FilterType::Triangle) } else { img };
    let rgba = img.to_rgba8();
    let ci = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
    let t = ctx.load_texture(p.display().to_string(), ci, egui::TextureOptions::LINEAR);
    app.img_tex.insert(p.to_path_buf(), t.clone());
    Some(t)
}

// ------------------------------------------------------------------ LOGS

pub fn logs(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "09", "EVENT CONSOLE", "everything the receivers, decoders and external tools report");
    ui.horizontal(|ui| {
        ui.label(RichText::new("FILTER").color(GREEN_DIM));
        ui.add(egui::TextEdit::singleline(&mut app.logs.filter).hint_text("grep…").desired_width(220.0));
        let levels = ["ALL", "INFO+", "WARN+", "DATA only"];
        egui::ComboBox::from_id_salt("lvl").selected_text(levels[app.logs.min_level]).show_ui(ui, |ui| {
            for (i, l) in levels.iter().enumerate() { ui.selectable_value(&mut app.logs.min_level, i, *l); }
        });
        ui.checkbox(&mut app.logs.autoscroll, "follow");
        if ui.button("clear").clicked() { crate::log::clear(); }
        if ui.button("copy all").on_hover_text("copy the whole log to the clipboard").clicked() {
            let txt: String = crate::log::snapshot().iter().map(|e| format!("{} {} {:<8} {}\n", e.time, e.level.tag(), e.source, e.msg)).collect();
            ui.ctx().copy_text(txt);
            crate::okay!("logs", "log copied to clipboard");
        }
        if ui.button("export").clicked() {
            let p = app.engine.cfg.subdir("logs").join(format!("log_{}.txt", chrono::Local::now().format("%Y%m%d_%H%M%S")));
            let txt: String = crate::log::snapshot().iter().map(|e| format!("{} {} {:<8} {}\n", e.time, e.level.tag(), e.source, e.msg)).collect();
            match std::fs::write(&p, txt) { Ok(_) => crate::okay!("logs", "exported to {}", p.display()), Err(e) => crate::error!("logs", "{e}") }
        }
    });
    use crate::log::Level;
    let entries = crate::log::snapshot();
    let f = app.logs.filter.to_lowercase();
    let shown: Vec<_> = entries.iter().filter(|e| {
        let lv = match app.logs.min_level {
            1 => e.level != Level::Debug,
            2 => matches!(e.level, Level::Warn | Level::Error),
            3 => e.level == Level::Data,
            _ => true,
        };
        lv && (f.is_empty() || e.msg.to_lowercase().contains(&f) || e.source.to_lowercase().contains(&f))
    }).collect();
    widgets::panel_frame().fill(BG).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("logscroll").max_height(ui.available_height() - 10.0).stick_to_bottom(app.logs.autoscroll).auto_shrink([false, false]).show_rows(ui, 16.0, shown.len(), |ui, range| {
            for e in &shown[range] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&e.time).color(GREEN_DIM).size(11.5));
                    ui.label(RichText::new(e.level.tag()).color(BG).background_color(level_color(e.level)).size(11.5));
                    ui.label(RichText::new(format!("{:<8}", e.source)).color(CYAN).size(11.5));
                    ui.label(RichText::new(&e.msg).color(level_color(e.level)).size(11.5));
                });
            }
        });
    });
}

// ------------------------------------------------------------------ SETTINGS

pub fn settings(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "10", "SETTINGS", format!("saved to {}", crate::config::Config::path().display()).as_str());
    let c = &mut app.cfg_edit;
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        widgets::panel_frame().show(ui, |ui| {
            ui.label(RichText::new("SOURCE").color(AMBER));
            ui.checkbox(&mut c.simulate, "SIMULATOR (no hardware — synthetic RF world)");
            ui.checkbox(&mut c.spawn_rtl_tcp, "spawn local rtl_tcp (uncheck to use a remote server)");
            ui.horizontal(|ui| { ui.label("rtl_tcp host"); ui.text_edit_singleline(&mut c.rtl_tcp_host); });
            ui.horizontal(|ui| { ui.label("port"); ui.add(egui::DragValue::new(&mut c.rtl_tcp_port)); ui.label("device #"); ui.add(egui::DragValue::new(&mut c.device_index).range(0..=8)); });
            ui.horizontal(|ui| { ui.label("ppm correction"); ui.add(egui::DragValue::new(&mut c.ppm).range(-200..=200)); });
            ui.checkbox(&mut c.bias_tee, "bias-tee (RTL-SDR Blog v3/v4: powers LNA / active antenna)");
        });
        ui.add_space(6.0);
        widgets::panel_frame().show(ui, |ui| {
            ui.label(RichText::new("STATION (QTH)").color(AMBER));
            ui.horizontal(|ui| { ui.label("lat"); ui.add(egui::DragValue::new(&mut c.station_lat).range(-90.0..=90.0).speed(0.001).fixed_decimals(4)); ui.label("lon"); ui.add(egui::DragValue::new(&mut c.station_lon).range(-180.0..=180.0).speed(0.001).fixed_decimals(4)); });
            ui.horizontal(|ui| { ui.label("altitude m"); ui.add(egui::DragValue::new(&mut c.station_alt_m).range(-100.0..=5000.0)); });
            ui.label(RichText::new("used for ADS-B range/bearing, CPR decoding and satellite passes").color(GREEN_DIM).size(10.5));
        });
        ui.add_space(6.0);
        widgets::panel_frame().show(ui, |ui| {
            ui.label(RichText::new("UI / STORAGE").color(AMBER));
            ui.checkbox(&mut c.scanlines, "CRT scanlines");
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
            ui.label(RichText::new("EXTERNAL TOOLS").color(AMBER));
            for (name, what, path, hint) in &app.tools {
                ui.horizontal(|ui| {
                    match path {
                        Some(_) => ui.label(RichText::new("[FOUND]  ").color(GREEN)),
                        None => ui.label(RichText::new("[MISSING]").color(RED)),
                    };
                    ui.label(RichText::new(format!("{name:<10}")).color(WHITE));
                    ui.label(RichText::new(what).color(GREEN_DIM).size(11.0));
                });
                if path.is_none() { ui.label(RichText::new(format!("           → {hint}")).color(AMBER).size(11.0)); }
            }
            ui.horizontal(|ui| { ui.label("satdump bin"); ui.text_edit_singleline(&mut c.satdump_bin); });
            ui.horizontal(|ui| { ui.label("rtl_433 bin"); ui.text_edit_singleline(&mut c.rtl_433_bin); });
            if ui.button("re-check").clicked() { app.tools = super::app::check_tools(c); }
            ui.add_space(4.0);
            ui.label(RichText::new("If the dongle is busy: `sudo rmmod dvb_usb_rtl28xxu` (or blacklist it) — the DVB-T kernel driver grabs RTL2832U sticks.").color(GREEN_DIM).size(10.5));
        });
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.add(egui::Button::new(RichText::new("SAVE & APPLY").color(BG).strong()).fill(GREEN)).clicked() {
            let was_sim = app.engine.cfg.simulate;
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

fn tv_time(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| time::hms(&d).chars().take(5).collect()).unwrap_or_default()
}

fn tv_event(e: &crate::tv::ts::Event) -> String {
    match e.start {
        Some(s) => format!("{}–{} {}", tv_time(s), tv_time(s + e.duration_s as i64), e.name),
        None => e.name.clone(),
    }
}

fn cnr_color(c: Option<f32>) -> Color32 {
    match c {
        Some(c) if c >= 20.0 => GREEN,
        Some(c) if c >= 16.0 => AMBER,
        Some(_) => RED,
        None => GREEN_DIM,
    }
}

pub fn tv(app: &mut App, ui: &mut egui::Ui) {
    use crate::modes::tv::{Action, Params};
    widgets::header(ui, "08", "DVB-T DIGITAL TV", "find the TV multiplexes you receive, list their channels and what's on now, and watch or record one");
    let running = app.engine.is_running(ModeKind::Tv);
    let other = other_active(app, ModeKind::Tv);
    let (scanning, muxes, probe, live, playing, recording, player, viewing, converting) = {
        let s = app.engine.shared.lock();
        let t = &s.tv;
        (t.scanning, t.muxes.clone(), t.probe.clone(), t.live.clone(), t.playing, t.recording.clone(), t.player.clone(), t.viewing, t.converting.clone())
    };
    let watching = running && scanning.is_none() && live.is_some();
    egui::Frame::new().fill(BG).stroke(egui::Stroke::new(1.0, GREEN_DARK)).inner_margin(6.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        note(ui, "Digital TV comes in multiplexes: one 8 MHz UHF channel carries 4–8 TV/radio channels. SCAN finds the ones your antenna receives (≈1 min). \
Pick one to see its channels; WATCH plays it in mpv/ffplay/VLC, REC saves a .ts file. Runs the dongle's own DVB-T demodulator from userspace — no kernel driver or root needed.");
        if player.is_none() && crate::modes::tv::find_player().is_none() {
            ui.label(RichText::new("no video player found: install mpv to watch (sudo pacman -S mpv). Scanning and recording work without it.").color(AMBER).size(11.0));
        }
    });
    ui.horizontal_wrapped(|ui| {
        let (from, to) = if app.tv.full { (21, 69) } else { (21, 48) };
        if running {
            if ui.add(egui::Button::new(RichText::new("■ STOP").color(BG).strong().size(15.0)).fill(RED).min_size(Vec2::new(120.0, 30.0))).clicked() { app.engine.stop(); }
        }
        let lbl = match other { Some(o) => format!("▶ SCAN UHF {from}–{to}  (stops {o})"), None => format!("▶ SCAN UHF {from}–{to}") };
        let b = egui::Button::new(RichText::new(lbl).color(BG).strong().size(15.0)).fill(if other.is_some() { AMBER } else { GREEN }).min_size(Vec2::new(170.0, 30.0));
        if ui.add_enabled(scanning.is_none(), b).clicked() {
            app.start(StartParams::Tv(Params { action: Action::Scan { from, to } }));
        }
        ui.checkbox(&mut app.tv.full, "full UHF 21–69");
        hint(ui, "Spain uses UHF 21–48 since the 700 MHz band went to 5G (2020). Tick to scan the full band (other countries / old maps).");
        ui.separator();
        ui.label(RichText::new("CHANNEL").color(GREEN_DIM));
        ui.add(egui::DragValue::new(&mut app.tv.ch).range(21..=69).prefix("UHF "));
        ui.label(RichText::new(format!("{:.0} MHz", crate::tv::rtl::uhf_hz(app.tv.ch) as f64 / 1e6)).color(GREEN_DIM));
        if ui.button("TUNE").on_hover_text("stay on this channel and show live signal quality (good for aiming the antenna)").clicked() {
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
                section(ui, &format!("▶ {}", name.0));
                ui.label(RichText::new(&name.1).color(WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("■ STOP").color(BG)).fill(RED)).clicked() { app.engine.send(Cmd::TvView(None)); }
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
                section(ui, &format!("LIVE · UHF {} · {:.0} MHz", l.ch, crate::tv::rtl::uhf_hz(l.ch) as f64 / 1e6));
                let (txt, col) = if l.status.locked { ("● LOCKED", GREEN) } else if l.status.signal { ("◌ SIGNAL, SYNCING", AMBER) } else { ("○ NO SIGNAL", RED) };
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
            section(ui, &format!("MULTIPLEXES ({})", muxes.len()));
            if muxes.is_empty() { note(ui, "none yet — press SCAN"); }
            egui::Grid::new("tvmux").striped(true).spacing(Vec2::new(10.0, 3.0)).show(ui, |ui| {
                for h in ["CH", "MHz", "CNR", "NETWORK", "CH#", "SEEN"] { ui.label(RichText::new(h).color(AMBER).size(11.0)); }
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
            section(ui, &format!("CHANNELS ON UHF {ch} ({})", svcs.len()));
            if svcs.is_empty() { note(ui, "no channel list yet — SCAN or TUNE to this multiplex"); }
            let max_chars = ((ui.available_width() - 470.0) / 7.3).max(10.0) as usize;
            egui::Grid::new("tvsvc").striped(true).spacing(Vec2::new(8.0, 3.0)).show(ui, |ui| {
                for h in ["#", "NAME", "TYPE", "NOW", ""] { ui.label(RichText::new(h).color(AMBER).size(11.0)); }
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
                        if ui.small_button(if is_viewing { "■ stop" } else { "▶ watch" }).on_hover_text("watch inside the app").clicked() {
                            if tuned_here { app.engine.send(Cmd::TvView(if is_viewing { None } else { Some(s.id) })); }
                            else { app.start(StartParams::Tv(Params { action: Action::Watch { ch, view: Some(s.id), play: None, rec: None } })); }
                        }
                        if ui.small_button(if is_playing { "■ ext" } else { "↗" }).on_hover_text("open in an external player window (mpv / ffplay / VLC)").clicked() {
                            if tuned_here { app.engine.send(Cmd::TvPlay(if is_playing { None } else { Some(s.id) })); }
                            else { app.start(StartParams::Tv(Params { action: Action::Watch { ch, view: None, play: Some(s.id), rec: None } })); }
                        }
                        if ui.small_button(if is_rec { "■ rec" } else { "● rec" }).on_hover_text(format!("save to {}/tv/*.ts (plays in any player)", app.engine.cfg.data_dir.display())).clicked() {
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

fn location_row(app: &mut App, ui: &mut egui::Ui) {
    let c = &app.engine.cfg;
    let (mut la, mut lo, mut alt) = app.loc_edit.unwrap_or((c.station_lat, c.station_lon, c.station_alt_m));
    ui.label(RichText::new("MY LOCATION").color(GREEN_DIM));
    let mut ch = ui.add(egui::DragValue::new(&mut la).range(-90.0..=90.0).speed(0.001).fixed_decimals(4).prefix("lat ")).changed();
    ch |= ui.add(egui::DragValue::new(&mut lo).range(-180.0..=180.0).speed(0.001).fixed_decimals(4).prefix("lon ")).changed();
    ch |= ui.add(egui::DragValue::new(&mut alt).range(-100.0..=5000.0).speed(1.0).fixed_decimals(0).prefix("alt ").suffix(" m")).changed();
    if ch { app.loc_edit = Some((la, lo, alt)); }
    if let Some(v) = app.radar_view {
        if ui.small_button("use map centre").on_hover_text("drag the radar to your house first").clicked() { app.loc_edit = Some((v.0, v.1, alt)); }
    }
    hint(ui, "Your antenna position: used for distances/bearings, decoding positions of planes that send only half a position, and satellite pass predictions. Get it from any map app (right-click → coordinates). Drag the radar and press 'use map centre' to pick it on the map.");
    if let Some((la, lo, alt)) = app.loc_edit {
        if ui.add(egui::Button::new(RichText::new("SAVE LOCATION").color(BG).strong()).fill(AMBER)).clicked() {
            for c in [&mut app.engine.cfg, &mut app.cfg_edit] { c.station_lat = la; c.station_lon = lo; c.station_alt_m = alt; }
            match app.engine.cfg.save() {
                Ok(_) => crate::okay!("config", "station location set to {la:.4}, {lo:.4}, {alt:.0} m"),
                Err(e) => crate::error!("config", "cannot save config: {e}"),
            }
            app.loc_edit = None;
            app.radar_view = None;
            app.engine.reload_orbits(false);
            if app.engine.is_running(ModeKind::Adsb) { app.start(StartParams::Adsb); }
        }
        if ui.small_button("cancel").clicked() { app.loc_edit = None; }
    }
}

fn offline_panel(app: &mut App, ui: &mut egui::Ui) {
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        note(ui, "Everything except the map, aircraft details and satellite orbit updates works without internet. Download these once and the radar works offline too.");
        // aircraft database
        ui.horizontal_wrapped(|ui| {
            section(ui, "AIRCRAFT DATABASE");
            let status = app.acdb.status.lock().clone();
            ui.label(RichText::new(if status.is_empty() { "loading…".into() } else { status }).color(WHITE));
            if ui.button("download / update (9 MB)").on_hover_text(crate::modes::acdb::URL).clicked() { app.acdb.download(app.engine.cfg.data_dir.clone()); }
            hint(ui, "~650,000 airframes: registration, type and model by transponder address (from the tar1090 community database). Works offline.");
            ui.separator();
            if ui.checkbox(&mut app.engine.cfg.online_lookups, "online lookups (adsbdb.com)").on_hover_text("adds operator, flight route and photo; turn off to stay fully offline").changed() {
                app.cfg_edit.online_lookups = app.engine.cfg.online_lookups;
                let _ = app.engine.cfg.save();
            }
        });
        ui.add_space(4.0);
        // map packs
        ui.horizontal_wrapped(|ui| {
            section(ui, "OFFLINE MAP");
            let dir = app.map_tiles.cache_dir().to_path_buf();
            if ui.small_button("cache size").clicked() { crate::info!("map", "map cache: {:.0} MB in {}", crate::map::cache_size_mb(&dir), dir.display()); }
            hint(ui, "Downloads the vector map tiles the radar needs into ~/wave-scanner-data/tiles. The whole world at full detail is ~85 GB, so only the zoom levels the radar actually uses are fetched for the area you pick.");
        });
        let pf = app.map_tiles.prefetch.lock().clone();
        let busy = pf.as_ref().map(|p| !p.finished.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false);
        ui.horizontal_wrapped(|ui| {
            for (name, la0, la1, lo0, lo1, z, what) in crate::map::PACKS {
                let (la0, la1, lo0, lo1) = if la0 == 0.0 && la1 == 0.0 { crate::map::bbox_around(app.engine.cfg.station_lat, app.engine.cfg.station_lon, 400.0) } else { (la0, la1, lo0, lo1) };
                let list = crate::map::tiles_in(la0, la1, lo0, lo1, z);
                let lbl = format!("{name}: {} tiles ≈ {:.0} MB", list.len(), crate::map::estimate_mb(list.len()));
                if ui.add_enabled(!busy, egui::Button::new(lbl)).on_hover_text(format!("zoom 3–{z}. {what}")).clicked() {
                    app.map_tiles.start_prefetch(name, list);
                }
            }
        });
        if let Some(p) = pf {
            use std::sync::atomic::Ordering::Relaxed;
            let done = p.done.load(Relaxed);
            let txt = format!("{}: {done}/{} tiles · {:.1} MB downloaded · {} failed{}", p.name, p.total, p.bytes.load(Relaxed) as f64 / 1e6, p.failed.load(Relaxed),
                if p.finished.load(Relaxed) { " · done" } else { "" });
            ui.horizontal(|ui| {
                ui.add(egui::ProgressBar::new(done as f32 / p.total.max(1) as f32).text(txt).fill(GREEN_DARK).desired_width(ui.available_width() - 80.0));
                if busy && ui.small_button("cancel").clicked() { p.cancel.store(true, Relaxed); }
            });
        }
    });
}

// ------------------------------------------------------------------ meteor pass details + recordings

fn pass_details(app: &mut App, ui: &mut egui::Ui, p: &crate::orbit::Pass, sats: &[std::sync::Arc<crate::orbit::Sat>], obs: &Observer) {
    let sat = sats.iter().find(|s| s.info.name == p.sat);
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            section(ui, &format!("PASS · {}", p.sat));
            if ui.small_button("close").clicked() { app.wx.sel_pass = None; }
        });
        let dur = (p.los - p.aos).num_seconds();
        let (ql, q) = crate::orbit::pass_quality(p.max_el);
        let day = crate::orbit::sun_elevation(obs.lat, obs.lon, &p.tca) > 5.0;
        let tca = sat.and_then(|s| s.look(obs, &p.tca));
        // ground distance covered while above ~10° (≈ image length); LEO ground speed ~6.9 km/s
        let mut above10 = 0i64;
        if let Some(s) = sat {
            let mut t = p.aos;
            while t <= p.los { if s.look(obs, &t).map(|l| l.el > 10.0).unwrap_or(false) { above10 += 10; } t += chrono::Duration::seconds(10); }
        }
        let dop = sat.and_then(|s| Some((s.doppler(obs, &p.aos, 137.9e6)?, s.doppler(obs, &p.los, 137.9e6)?)));
        egui::Grid::new("passd").spacing(Vec2::new(14.0, 1.0)).show(ui, |ui| {
            kvg(ui, "rises", format!("{}  from the {} ({:.0}°)", time::day_hm(&p.aos), compass(p.aos_az), p.aos_az)); ui.end_row();
            kvg(ui, "highest", format!("{}  {:.0}° up{}", time::hms(&p.tca), p.max_el, tca.map(|l| format!(" toward the {} · {:.0} km away", compass(l.az), l.range_km)).unwrap_or_default())); ui.end_row();
            kvg(ui, "sets", format!("{}  to the {} ({:.0}°)", time::hms(&p.los), compass(p.los_az), p.los_az)); ui.end_row();
            kvg(ui, "duration", format!("{} min {} s above the horizon, {} min above 10°", dur / 60, dur % 60, above10 / 60)); ui.end_row();
            kvg(ui, "light", if day { "daylight → colour + infrared".into() } else { "night → infrared only".into() }); ui.end_row();
            if let Some((a, b)) = dop { kvg(ui, "doppler", format!("{:+.1} kHz → {:+.1} kHz (corrected automatically)", a / 1e3, b / 1e3)); ui.end_row(); }
        });
        let img_km = above10 as f64 * 6.9;
        let verdict = match q {
            0 | 1 => (RED, format!("Unlikely to give a usable image ({ql}): the satellite stays low, so the signal is weak and buildings/trees block it. Maybe a few noisy lines.")),
            2 => (AMBER, format!("Partial image likely ({ql}): expect ~{:.0} km of picture with noise near the start and end.", img_km * 0.6)),
            _ => (GREEN, format!("Good pass ({ql}): with a decent outdoor antenna expect a ~{img_km:.0} km long strip, 2,800 km wide.")),
        };
        ui.label(RichText::new(verdict.1).color(verdict.0));
        note(ui, "Not every pass gives an image: the satellite must be high enough (>25–30° is good), the antenna outdoors with open sky, and the satellite actually transmitting (Meteors occasionally switch off or change frequency).");
        if p.aos > chrono::Utc::now() {
            let idx = SATS.iter().position(|s| s.name == p.sat);
            if let Some(i) = idx {
                if ui.button(RichText::new("◎ capture this satellite's next pass").color(CYAN)).clicked() {
                    app.wx.sat = i;
                    app.wx.freq_idx = 0;
                    app.engine.armed = Some(modes::weather::Params {
                        sat_index: i, freq_hz: SATS[i].freqs_mhz[0] * 1e6, baud: if app.wx.baud80 { 80_000 } else { 72_000 },
                        oqpsk: app.wx.oqpsk, record: true, auto_decode: true, until: None,
                    });
                    crate::okay!("meteor", "auto-capture armed for {}", p.sat);
                }
            }
        }
    });
}

fn recordings_panel(app: &mut App, ui: &mut egui::Ui) {
    let dir = app.engine.cfg.data_dir.join("meteor");
    let mut recs: Vec<(std::path::PathBuf, u64, std::time::SystemTime)> = std::fs::read_dir(&dir).map(|d| d.filter_map(|e| e.ok()).filter_map(|e| {
        let p = e.path();
        if p.extension().map(|x| x == "cs16").unwrap_or(false) {
            let m = e.metadata().ok()?;
            Some((p, m.len(), m.modified().ok()?))
        } else { None }
    }).collect()).unwrap_or_default();
    recs.sort_by(|a, b| b.2.cmp(&a.2));
    let decoding = app.engine.shared.lock().weather.decoding;
    let has_satdump = crate::sdr::which(&app.engine.cfg.satdump_bin).is_some();
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            section(ui, &format!("RECORDINGS ({})", recs.len()));
            hint(ui, "Raw satellite signal saved during a pass (.cs16 = complex 16-bit samples). SatDump turns it into images; you can decode any time later.");
        });
        note(ui, &format!("in {}", dir.display()));
        if !has_satdump { ui.label(RichText::new("SatDump is not installed — recordings are kept and can be decoded once it is.").color(AMBER).size(11.0)); }
        if recs.is_empty() { note(ui, "none yet — recordings appear here after a captured pass"); }
        egui::Grid::new("recs").striped(true).spacing(Vec2::new(10.0, 2.0)).show(ui, |ui| {
            for (p, len, t) in recs.iter().take(20) {
                let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
                let t: chrono::DateTime<chrono::Utc> = (*t).into();
                ui.label(RichText::new(time::day_hm(&t)).color(GREEN_DIM).size(11.5));
                ui.label(RichText::new(truncate(&name, 44)).color(WHITE).size(11.5)).on_hover_text(p.display().to_string());
                ui.label(RichText::new(format!("{:.0} MB", *len as f64 / 1e6)).color(GREEN_DIM).size(11.5));
                if ui.add_enabled(has_satdump && !decoding, egui::Button::new("DECODE")).clicked() {
                    let baud = if name.contains("80000") || app.wx.baud80 { 80_000 } else { 72_000 };
                    modes::weather::spawn_satdump(&app.engine.cfg, &app.engine.shared, p, baud);
                }
                ui.end_row();
            }
        });
    });
}

// ------------------------------------------------------------------ DOCS

const DOCS: &str = include_str!("docs.md");

pub fn docs(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "11", "DOCS", "radio 101 and how everything in wave-scanner works");
    ui.horizontal(|ui| {
        ui.label(RichText::new("SEARCH").color(GREEN_DIM));
        ui.add(egui::TextEdit::singleline(&mut app.docs_filter).hint_text("e.g. squelch, doppler, CNR…").desired_width(260.0));
        if !app.docs_filter.is_empty() && ui.small_button("clear").clicked() { app.docs_filter.clear(); }
    });
    ui.add_space(4.0);
    let filter = app.docs_filter.to_lowercase();
    // split into chapters at "# "
    let mut chapters: Vec<(&str, Vec<&str>)> = vec![];
    for line in DOCS.lines() {
        if let Some(t) = line.strip_prefix("# ") { chapters.push((t, vec![])); }
        else if let Some(c) = chapters.last_mut() { c.1.push(line); }
    }
    let wrap = ui.available_width().min(1000.0);
    for (i, (title, lines)) in chapters.iter().enumerate() {
        let hit = filter.is_empty() || title.to_lowercase().contains(&filter) || lines.iter().any(|l| l.to_lowercase().contains(&filter));
        if !hit { continue; }
        let open = if filter.is_empty() { None } else { Some(true) };
        egui::CollapsingHeader::new(RichText::new(*title).color(AMBER).size(16.0).strong())
            .id_salt(("doc", i))
            .default_open(i == 0)
            .open(open)
            .show(ui, |ui| {
                ui.set_max_width(wrap);
                for l in lines {
                    let matched = !filter.is_empty() && l.to_lowercase().contains(&filter);
                    if let Some(h) = l.strip_prefix("## ") {
                        ui.add_space(6.0);
                        ui.label(RichText::new(h).color(CYAN).size(14.0).strong());
                    } else if let Some(b) = l.strip_prefix("- ") {
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new(" ▸").color(GREEN_DIM));
                            ui.add(egui::Label::new(RichText::new(b).color(if matched { AMBER } else { WHITE })).wrap());
                        });
                    } else if l.trim().is_empty() {
                        ui.add_space(4.0);
                    } else {
                        ui.add(egui::Label::new(RichText::new(*l).color(if matched { AMBER } else { WHITE })).wrap());
                    }
                }
                ui.add_space(6.0);
            });
    }
}

// ------------------------------------------------------------------ clickable frequencies

/// A frequency you can click: listen to it, inspect it in the spectrum, or try a decoder.
pub fn freq_link(app: &mut App, ui: &mut egui::Ui, hz: f64) {
    let txt = RichText::new(format!("{:.5} MHz", hz / 1e6)).color(CYAN).underline().size(12.0);
    let r = ui.add(egui::Label::new(txt).sense(egui::Sense::click())).on_hover_text("click: listen · inspect · decode");
    egui::Popup::menu(&r).show(|ui| {
        ui.label(RichText::new(format!("{:.5} MHz · {}", hz / 1e6, band_name(hz))).color(AMBER));
        if let Some(ch) = channel_info(hz) { note(ui, &ch); }
        let demod = if (87.5e6..108.0e6).contains(&hz) { Demod::Wfm } else if (108e6..137e6).contains(&hz) { Demod::Am } else { Demod::Nfm };
        if ui.button(format!("▶ listen now ({})", demod.name())).clicked() {
            app.radio.freq_mhz = hz / 1e6;
            app.radio.demod = demod;
            app.start(StartParams::Radio(modes::radio::Params { freq_hz: hz, demod, squelch_db: app.radio.squelch, volume: app.radio.volume, scan: None }));
            app.page = Page::Radio;
        }
        if ui.button("◎ inspect in SPECTRUM (with audio)").clicked() {
            // keep the signal off the centre (DC spike)
            app.spec.center_mhz = (hz - 300e3) / 1e6;
            app.spec.cursor = Some(hz);
            app.spec.listen = modes::Listen::Auto;
            app.start(StartParams::Spectrum(modes::spectrum::Params { center_hz: hz - 300e3, rate: app.spec.rate, fft: app.spec.fft, inspect: Some(hz), auto_id: false, listen: modes::Listen::Auto, volume: app.spec.volume }));
            app.page = Page::Spectrum;
        }
        for p in [modes::data::Proto::Dmr, modes::data::Proto::Pocsag] {
            if ui.button(format!("decode as {}", p.name())).clicked() {
                app.data.proto = p;
                app.data.custom_mhz = hz / 1e6;
                app.start(StartParams::Data(modes::data::Params { proto: p, custom_hz: hz, band: app.data.band }));
                app.page = Page::Data;
            }
        }
        {
            let mut s = app.engine.shared.lock();
            let near = |s: &crate::state::Shared| s.discoveries.items.iter().enumerate()
                .filter(|(_, x)| (x.freq - hz).abs() <= if (87.5e6..108e6).contains(&hz) { 40e3 } else { 6e3 })
                .min_by(|a, b| (a.1.freq - hz).abs().partial_cmp(&(b.1.freq - hz).abs()).unwrap()).map(|(i, _)| i);
            let idx = near(&s);
            let fav = idx.map(|i| s.discoveries.items[i].favourite).unwrap_or(false);
            if ui.button(if fav { "remove from favourites" } else { "add to favourites" }).on_hover_text("favourites live in SPECTRUM → DISCOVER and survive REFRESH").clicked() {
                if idx.is_none() { s.discoveries.record(hz, 12.5e3, -120.0, 0.0, "manual", band_name(hz)); }
                if let Some(i) = near(&s) { s.discoveries.items[i].favourite = !fav; }
                s.discoveries.dirty = true;
                s.discoveries.rev += 1;
            }
        }
        if ui.button("copy frequency").clicked() { ui.ctx().copy_text(format!("{:.5}", hz / 1e6)); }
    });
}

// ------------------------------------------------------------------ HUNT results

fn hunt_panel(app: &mut App, ui: &mut egui::Ui) {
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

/// Bar-graph audio spectrum with peak hold (for radio channels in the TV player).
fn audio_bars(app: &mut App, ui: &mut egui::Ui, w: f32, h: f32) {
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

fn discover_page(app: &mut App, ui: &mut egui::Ui) {
    let st = app.engine.shared.lock().discover.clone();
    let running = st.is_some() && app.engine.is_running(ModeKind::Spectrum);
    let other = other_active(app, ModeKind::Spectrum).or_else(|| if app.engine.is_running(ModeKind::Spectrum) && !running { Some("SPECTRUM") } else { None });
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        note(ui, "DISCOVER walks the whole range 2 MHz at a time, listens a moment at each step and saves every signal that stands out of the noise. \
It loops until you stop it; each pass refreshes what is active. Findings are kept between sessions — mark the interesting ones as favourites (FAV): REFRESH clears the rest.");
        ui.horizontal_wrapped(|ui| {
            if running {
                if ui.add(egui::Button::new(RichText::new("■ STOP").color(BG).strong().size(15.0)).fill(RED).min_size(Vec2::new(110.0, 28.0))).clicked() { app.engine.stop(); }
            } else {
                let lbl = match other { Some(o) => format!("▶ DISCOVER  (stops {o})"), None => "▶ DISCOVER".into() };
                if ui.add(egui::Button::new(RichText::new(lbl).color(BG).strong().size(15.0)).fill(if other.is_some() { AMBER } else { GREEN }).min_size(Vec2::new(150.0, 28.0))).clicked() {
                    app.start(StartParams::Discover(modes::discover::Params { start_hz: app.disc.range.0 * 1e6, end_hz: app.disc.range.1 * 1e6, dwell_ms: app.disc.dwell_ms, threshold_db: app.disc.thr }));
                }
            }
            ui.separator();
            ui.add_enabled_ui(!running, |ui| {
                egui::ComboBox::from_id_salt("discrange").selected_text(format!("{:.0}–{:.0} MHz", app.disc.range.0, app.disc.range.1)).show_ui(ui, |ui| {
                    for (n, a, b) in modes::discover::RANGES { if ui.selectable_label(false, n).clicked() { app.disc.range = (a, b); } }
                });
                ui.add(egui::DragValue::new(&mut app.disc.range.0).range(24.0..=1760.0).speed(1.0).prefix("from "));
                ui.add(egui::DragValue::new(&mut app.disc.range.1).range(25.0..=1766.0).speed(1.0).prefix("to "));
                ui.label(RichText::new("LISTEN").color(GREEN_DIM));
                ui.add(egui::Slider::new(&mut app.disc.dwell_ms, 100..=2000).suffix(" ms").logarithmic(true)).on_hover_text("time at each 2 MHz step: longer catches more short bursts (walkies, data), but a pass takes longer");
                ui.label(RichText::new("MIN").color(GREEN_DIM));
                ui.add(egui::Slider::new(&mut app.disc.thr, 6.0..=30.0).suffix(" dB")).on_hover_text("how far above the noise a signal must be to be saved");
            });
            let hops = ((app.disc.range.1 - app.disc.range.0) / 1.92).ceil();
            ui.label(RichText::new(format!("≈ {:.0} min per pass", hops * (0.15 + app.disc.dwell_ms as f64 / 1e3) / 60.0)).color(GREEN_DIM).size(11.0));
        });
        ui.horizontal_wrapped(|ui| gain_row(app, ui));
        if let Some(d) = &st {
            let frac = ((d.pos - d.start) / (d.end - d.start)).clamp(0.0, 1.0);
            ui.add(egui::ProgressBar::new(frac as f32).fill(GREEN_DARK)
                .text(format!("pass {} · {:.1} MHz · {} new this pass", d.pass, d.pos / 1e6, d.new_this_pass)));
            // overview: strongest signal per 2 MHz step, click to look there live
            let (resp, p) = ui.allocate_painter(Vec2::new(ui.available_width(), 46.0), egui::Sense::click());
            let r = resp.rect;
            p.rect_filled(r, 0.0, BG);
            let n = d.hop_snr.len().max(1);
            let w = r.width() / n as f32;
            for (i, v) in d.hop_snr.iter().enumerate() {
                if !v.is_finite() { continue; }
                let h = (v / 50.0).clamp(0.02, 1.0) * (r.height() - 4.0);
                let x = r.left() + i as f32 * w;
                let col = if *v > 30.0 { AMBER } else if *v > 0.0 { GREEN } else { GREEN_DARK };
                p.rect_filled(egui::Rect::from_min_max(egui::Pos2::new(x, r.bottom() - h), egui::Pos2::new(x + w.max(1.0), r.bottom())), 0.0, col);
            }
            let cx = r.left() + ((d.pos - d.start) / (d.end - d.start)) as f32 * r.width();
            p.line_segment([egui::Pos2::new(cx, r.top()), egui::Pos2::new(cx, r.bottom())], egui::Stroke::new(2.0, CYAN));
            for mhz in [100.0, 200.0, 400.0, 600.0, 800.0, 1000.0, 1200.0, 1400.0, 1600.0] {
                if mhz * 1e6 <= d.start || mhz * 1e6 >= d.end { continue; }
                let x = r.left() + ((mhz * 1e6 - d.start) / (d.end - d.start)) as f32 * r.width();
                p.text(egui::Pos2::new(x, r.top() + 1.0), egui::Align2::CENTER_TOP, format!("{mhz:.0}"), egui::FontId::monospace(9.0), GREEN_DIM);
            }
            if let Some(pos) = resp.hover_pos() {
                let f = d.start + ((pos.x - r.left()) / r.width()) as f64 * (d.end - d.start);
                resp.clone().on_hover_text(format!("{:.1} MHz — click to stop and look here live", f / 1e6));
            }
            if resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let f = d.start + ((pos.x - r.left()) / r.width()) as f64 * (d.end - d.start);
                    app.disc.tab = 0;
                    app.spec.center_mhz = (f / 1e5).round() / 10.0;
                    app.start(StartParams::Spectrum(modes::spectrum::Params { center_hz: app.spec.center_mhz * 1e6, rate: app.spec.rate, fft: app.spec.fft, inspect: None, auto_id: app.auto_id, listen: app.spec.listen, volume: app.spec.volume }));
                }
            }
            note(ui, "bars = strongest signal (dB over noise) at each 2 MHz step of this pass; amber = very strong");
        }
    });
    ui.add_space(6.0);
    discoveries_panel(app, ui);
}

fn discoveries_panel(app: &mut App, ui: &mut egui::Ui) {
    let (items, rev) = { let s = app.engine.shared.lock(); (s.discoveries.items.clone(), s.discoveries.rev) };
    let _ = rev;
    let total = items.len();
    let favs = items.iter().filter(|f| f.favourite).count();
    let filter = app.disc.filter.to_lowercase();
    let mut list: Vec<&crate::state::Finding> = items.iter().filter(|f| !app.disc.fav_only || f.favourite).filter(|f| {
        filter.is_empty() || format!("{:.4} {} {} {} {}", f.freq / 1e6, f.kind, f.note, band_name(f.freq), channel_info(f.freq).unwrap_or_default()).to_lowercase().contains(&filter)
    }).collect();
    match app.disc.sort {
        1 => list.sort_by(|a, b| b.snr_db.partial_cmp(&a.snr_db).unwrap()),
        2 => list.sort_by(|a, b| b.hits.cmp(&a.hits)),
        3 => list.sort_by(|a, b| b.last.cmp(&a.last)),
        _ => {}
    }
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            section(ui, &format!("FINDINGS ({total} · {favs} favourites)"));
            hint(ui, "Every signal found by DISCOVER, the live spectrum, the radio scanner and HUNT, saved in ~/wave-scanner-data/discoveries.json. FAV = favourite: survives REFRESH. Click a frequency to listen / inspect / decode; click a row for details and notes.");
            ui.add(egui::TextEdit::singleline(&mut app.disc.filter).hint_text("filter: 145, airband, DMR, note…").desired_width(200.0));
            ui.checkbox(&mut app.disc.fav_only, "favourites only");
            egui::ComboBox::from_id_salt("dsort").selected_text(["by frequency", "strongest", "most seen", "newest"][app.disc.sort as usize]).show_ui(ui, |ui| {
                for (i, n) in ["by frequency", "strongest", "most seen", "newest"].iter().enumerate() { ui.selectable_value(&mut app.disc.sort, i as u8, *n); }
            });
            if app.disc.confirm_refresh {
                ui.label(RichText::new(format!("delete {} non-favourites?", total - favs)).color(AMBER));
                if ui.button(RichText::new("yes, refresh").color(RED)).clicked() {
                    app.engine.shared.lock().discoveries.refresh();
                    app.disc.confirm_refresh = false;
                    app.disc.sel = None;
                }
                if ui.small_button("cancel").clicked() { app.disc.confirm_refresh = false; }
            } else if ui.button("REFRESH (keep favourites)").on_hover_text("clear everything except favourites — then run DISCOVER to rebuild the list").clicked() {
                app.disc.confirm_refresh = true;
            }
        });
        let row_h = 20.0;
        egui::ScrollArea::vertical().id_salt("finds").max_height(380.0).auto_shrink([false, true]).show_rows(ui, row_h, list.len(), |ui, range| {
            for f in &list[range] {
                ui.horizontal(|ui| {
                    ui.set_height(row_h);
                    let star = if f.favourite { RichText::new("FAV").color(BG).background_color(AMBER).size(11.0) } else { RichText::new(" + ").color(GREEN_DIM).size(11.0) };
                    if ui.add(egui::Button::new(star).frame(!f.favourite).min_size(Vec2::new(30.0, 16.0))).on_hover_text(if f.favourite { "remove from favourites" } else { "favourite: keep through refreshes" }).clicked() {
                        let mut s = app.engine.shared.lock();
                        if let Some(x) = s.discoveries.items.iter_mut().find(|x| x.freq == f.freq) { x.favourite = !x.favourite; }
                        s.discoveries.dirty = true;
                        s.discoveries.rev += 1;
                    }
                    freq_link(app, ui, f.freq);
                    let what = {
                        let ch = channel_info(f.freq);
                        let mut w = f.kind.clone();
                        if let Some(c) = ch { if !w.contains(&c) { w = format!("{c} · {w}"); } }
                        if !f.note.is_empty() { w = format!("“{}” {w}", f.note); }
                        w
                    };
                    let sel = app.disc.sel == Some(f.freq);
                    let maxc = ((ui.available_width() - 330.0) / 7.2).max(16.0) as usize;
                    if ui.selectable_label(sel, RichText::new(truncate(&what, maxc)).color(if f.favourite { WHITE } else { GREEN }).size(11.5)).on_hover_text(&what).clicked() {
                        app.disc.sel = if sel { None } else { Some(f.freq) };
                        app.disc.note_edit = f.note.clone();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let t = chrono::DateTime::from_timestamp(f.last, 0).unwrap_or_default();
                        ui.label(RichText::new(time::ago(&t)).color(GREEN_DIM).size(11.0)).on_hover_text(time::utc_tip(&t));
                        ui.label(RichText::new(format!("{}×", f.hits)).color(GREEN_DIM).size(11.0));
                        ui.label(RichText::new(format!("+{:.0} dB", f.snr_db)).color(if f.snr_db > 30.0 { AMBER } else { GREEN }).size(11.0));
                        ui.label(RichText::new(if f.bw_hz >= 1e6 { format!("{:.1} MHz", f.bw_hz / 1e6) } else { format!("{:.1} kHz", f.bw_hz / 1e3) }).color(GREEN_DIM).size(11.0));
                    });
                });
            }
        });
        if list.is_empty() { note(ui, if total == 0 { "nothing yet — press ▶ DISCOVER (or use the live spectrum, radio scanner or HUNT)" } else { "nothing matches the filter" }); }
        // details of the selected finding
        let Some(f) = app.disc.sel.and_then(|fq| items.iter().find(|x| x.freq == fq)).cloned() else { return };
        ui.separator();
        ui.horizontal(|ui| {
            section(ui, "FINDING");
            freq_link(app, ui, f.freq);
            ui.label(RichText::new(band_name(f.freq)).color(GREEN_DIM).size(11.0));
            if ui.small_button("close").clicked() { app.disc.sel = None; }
        });
        egui::Grid::new("findd").spacing(Vec2::new(12.0, 1.0)).show(ui, |ui| {
            if let Some(c) = channel_info(f.freq) { kvg(ui, "channel", c); ui.end_row(); }
            kvg(ui, "looks like", f.kind.clone()); ui.end_row();
            kvg(ui, "signal", format!("+{:.0} dB over noise · peak {:.0} dBFS · {:.1} kHz wide", f.snr_db, f.peak_db, f.bw_hz / 1e3)); ui.end_row();
            let (a, b) = (chrono::DateTime::from_timestamp(f.first, 0).unwrap_or_default(), chrono::DateTime::from_timestamp(f.last, 0).unwrap_or_default());
            kvg(ui, "seen", format!("{}× · first {} · last {}", f.hits, time::day_hm(&a), time::day_hm(&b))); ui.end_row();
            kvg(ui, "found by", f.sources.join(", ")); ui.end_row();
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("NOTE").color(GREEN_DIM));
            let r = ui.add(egui::TextEdit::singleline(&mut app.disc.note_edit).hint_text("e.g. taxi company, neighbour's weather station…").desired_width(320.0));
            if r.lost_focus() || ui.small_button("save note").clicked() {
                let mut s = app.engine.shared.lock();
                if let Some(x) = s.discoveries.items.iter_mut().find(|x| x.freq == f.freq) { x.note = app.disc.note_edit.trim().to_string(); }
                s.discoveries.dirty = true;
                s.discoveries.rev += 1;
            }
            let fav = f.favourite;
            if ui.button(if fav { "remove favourite" } else { "+ favourite" }).clicked() {
                let mut s = app.engine.shared.lock();
                if let Some(x) = s.discoveries.items.iter_mut().find(|x| x.freq == f.freq) { x.favourite = !fav; }
                s.discoveries.dirty = true;
                s.discoveries.rev += 1;
            }
            if ui.button(RichText::new("delete").color(RED)).clicked() {
                let mut s = app.engine.shared.lock();
                s.discoveries.items.retain(|x| x.freq != f.freq);
                s.discoveries.dirty = true;
                s.discoveries.rev += 1;
                app.disc.sel = None;
            }
        });
    });
}
