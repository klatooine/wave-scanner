use super::*;

pub fn spectrum(app: &mut App, ui: &mut egui::Ui) {
    let discovering = app.engine.shared.lock().discover.is_some();
    let running = app.engine.is_running(ModeKind::Spectrum) && !discovering;
    // tuning bar
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        ui.vertical(|ui| {
            ui.label(caps("Center"));
            ui.horizontal(|ui| {
                let r = ui.add(egui::DragValue::new(&mut app.spec.center_mhz).range(24.0..=1766.0).speed(0.01).fixed_decimals(4)
                    .custom_formatter(|v, _| format!("{v:.4}"))).on_hover_text("drag or type; scroll on the spectrum below to move it");
                ui.label(RichText::new("MHz").color(GREEN_DIM));
                ui.label(pill(band_name(app.spec.center_mhz * 1e6)));
                if r.changed() && running { app.engine.send(Cmd::Tune(app.spec.center_mhz * 1e6)); }
            });
        });
        ui.vertical(|ui| {
            ui.label(caps("Span"));
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for r in [1_024_000u32, 1_536_000, 2_048_000, 2_400_000] {
                        if seg(ui, app.spec.rate == r, &format!("{:.1}", r as f64 / 1e6)).on_hover_text("MHz shown at once (set before Start)").clicked() { app.spec.rate = r; }
                    }
                });
            });
        });
        ui.vertical(|ui| {
            ui.label(caps("Resolution"));
            ui.add_enabled_ui(!running, |ui| {
                egui::ComboBox::from_id_salt("fft").selected_text(RichText::new(format!("{:.2} kHz", app.spec.rate as f64 / app.spec.fft as f64 / 1e3)).font(mono(12.5))).width(90.0).show_ui(ui, |ui| {
                    for n in [512, 1024, 2048, 4096, 8192] { ui.selectable_value(&mut app.spec.fft, n, format!("{:.2} kHz (FFT {n})", app.spec.rate as f64 / n as f64 / 1e3)); }
                });
            });
        });
        ui.vertical(|ui| {
            ui.label(caps("Gain"));
            gain_row(app, ui);
        });
        ui.vertical(|ui| {
            ui.label(caps(" "));
            if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Spectrum)) {
                if go {
                    app.start(StartParams::Spectrum(modes::spectrum::Params { center_hz: app.spec.center_mhz * 1e6, rate: app.spec.rate, fft: app.spec.fft, inspect: app.spec.cursor, auto_id: app.auto_id, listen: app.spec.listen, volume: app.spec.volume }));
                } else {
                    app.engine.stop();
                }
            }
        });
    });
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if let Some(f) = band_shortcuts(ui, app.spec.center_mhz, &SPECTRUM_BANDS) {
            app.spec.center_mhz = f;
            app.spec.cursor = None;
            if running { app.engine.send(Cmd::Tune(f * 1e6)); app.engine.send(Cmd::Inspect(None)); }
        }
        ui.add_space(16.0);
        ui.label(caps("Audio"));
        listen_selector(app, ui);
    });
    ui.add_space(10.0);
    let (row, center, span, mine) = {
        let s = app.engine.shared.lock();
        (s.spectrum.row.clone(), s.spectrum.center_hz, s.spectrum.span_hz, s.active.as_ref().map(|a| a.kind) == Some(ModeKind::Spectrum))
    };
    if !mine && !row.is_empty() {
        note(ui, &format!("Showing the live spectrum of {} (the receiver is busy there).", widgets::sentence_case(app.engine.active_kind().map(|k| k.name()).unwrap_or("-"))));
    }
    let (carriers, an) = {
        let s = app.engine.shared.lock();
        (s.carriers.clone(), s.analyzer.clone())
    };
    let mut markers: Vec<(f64, Color32)> = carriers.iter()
        .filter(|c| c.last_seen_i.elapsed().as_secs() < 3)
        .map(|c| (c.freq, Color32::from_rgba_unmultiplied(242, 178, 76, 50))).collect();
    if let Some(f) = an.freq.or(app.spec.cursor) { markers.push((f, CYAN)); }
    let h = (ui.available_height() * 0.36).clamp(180.0, 340.0);
    if let Some(f) = widgets::spectrum(ui, &row, center, span, (app.spec.db_min, app.spec.db_max), h, &markers) {
        // inspect exactly where clicked; only snap onto a narrow signal a few kHz away
        let radius = (span / 400.0).min(6_000.0);
        let snap = carriers.iter().filter(|c| c.bw_hz < 50e3 && (c.freq - f).abs() < radius).min_by(|a, b| (a.freq - f).abs().partial_cmp(&(b.freq - f).abs()).unwrap()).map(|c| c.freq)
            .unwrap_or((f / 100.0).round() * 100.0);
        app.spec.cursor = Some(snap);
        app.engine.send(Cmd::Inspect(Some(snap)));
    }
    widgets::waterfall(ui, &app.wf_tex, (h * 0.85).max(150.0));
    ui.horizontal(|ui| {
        ui.label(RichText::new("Colour range").size(11.5).color(GREEN_DIM));
        ui.add(egui::DragValue::new(&mut app.spec.db_min).range(-140.0..=0.0).suffix(" dB"));
        ui.label(RichText::new("to").size(11.5).color(GREEN_DIM));
        ui.add(egui::DragValue::new(&mut app.spec.db_max).range(-120.0..=20.0).suffix(" dB"));
        if ui.small_button("Auto").on_hover_text("fit colours and scale to the current signals").clicked() {
            let s = app.engine.shared.lock();
            let f = crate::dsp::noise_floor(&s.spectrum.row);
            let m = s.spectrum.row.iter().cloned().fold(f32::MIN, f32::max);
            drop(s);
            if f.is_finite() && m.is_finite() && m > f { app.spec.db_min = f - 8.0; app.spec.db_max = m + 5.0; app.wf_rev = 0; }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let autoid = ui.checkbox(&mut app.auto_id, "Auto-identify FM stations (RDS)").on_hover_text("cycles over the FM stations in view and reads their names");
            if autoid.changed() { app.engine.send(Cmd::AutoId(app.auto_id)); }
        });
    });
    ui.add_space(8.0);
    selected_strip(app, ui, &an, running);
}

/// The compact "selected signal" bar under the waterfall; the full analysis is on Inspect.
fn selected_strip(app: &mut App, ui: &mut egui::Ui, an: &crate::state::AnalyzerState, running: bool) {
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let Some(f) = an.freq.or(app.spec.cursor) else {
            note(ui, if running { "Click a signal on the spectrum (or a row in Signals) to select it." } else { "Press Start, then click a signal to select it." });
            return;
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            ui.vertical(|ui| {
                ui.label(caps("Selected"));
                ui.label(RichText::new(format!("{:.4} MHz", f / 1e6)).font(mono(19.0)).color(WHITE));
            });
            ui.vertical(|ui| {
                let name = an.rds.as_ref().and_then(|r| r.label()).unwrap_or_else(|| channel_info(f).unwrap_or_else(|| band_name(f).to_string()));
                ui.label(RichText::new(name).font(bold(15.0)));
                if an.freq.is_some() { ui.label(RichText::new(&an.guess).color(Color32::from_rgb(159, 221, 235))); }
            });
            if an.freq.is_some() {
                ui.label(RichText::new(format!("BW {}   SNR {:.0} dB   peak {:.1}", fmt_bw(an.bw20_hz), an.snr_db, an.peak_db)).font(mono(12.0)).color(GREEN_DIM));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("↗  Inspect").font(bold(13.5)).color(Color32::from_rgb(6, 34, 42))).fill(CYAN).corner_radius(6.0).min_size(Vec2::new(0.0, 32.0))).clicked() {
                    crate::ui::signals::open_inspect(app, f);
                }
                if let Some(d) = &an.listening {
                    if ui.button(RichText::new(format!("■ Stop audio ({d})")).color(AMBER)).clicked() {
                        app.spec.listen = crate::modes::Listen::Off;
                        app.engine.send(Cmd::Listen(crate::modes::Listen::Off));
                    }
                }
                if ui.button("Close").on_hover_text("deselect (stops audio)").clicked() {
                    app.spec.cursor = None;
                    app.engine.send(Cmd::Inspect(None));
                }
            });
        });
    });
}

pub(crate) fn carrier_table(app: &mut App, ui: &mut egui::Ui, carriers: &[crate::state::Carrier], running: bool) {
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
                    let r = ui.label(caps(h));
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
                        if ui.small_button("Inspect").on_hover_text("open in the analyzer (Spectrum must be running and the signal in view)").clicked() {
                            app.spec.cursor = Some(c.freq);
                            if running { app.engine.send(Cmd::Inspect(Some(c.freq))); }
                        }
                        if ui.small_button("Radio").on_hover_text("prefill RADIO RX with this frequency (does not start it)").clicked() {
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

pub(crate) fn analyzer_panel(app: &mut App, ui: &mut egui::Ui, an: &crate::state::AnalyzerState, running: bool) {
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
                    if ui.add(egui::Button::new(RichText::new("■ Stop audio").color(RED)).fill(DANGER_BG).stroke(egui::Stroke::new(1.0, RED))).clicked() {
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
            ui.label(caps("DECODE AS"));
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

pub(crate) fn listen_selector(app: &mut App, ui: &mut egui::Ui) {
    use crate::modes::Listen;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (l, name, tip) in [
            (Listen::Off, "Off", "silent — analyse only"),
            (Listen::Auto, "Auto", "WFM/AM/NFM picked from the band and width"),
            (Listen::Fixed(Demod::Wfm), "WFM", "broadcast FM"),
            (Listen::Fixed(Demod::Nfm), "NFM", "narrow FM: walkie-talkies, marine, ham, PMR"),
            (Listen::Fixed(Demod::Am), "AM", "airband voice"),
        ] {
            if seg(ui, app.spec.listen == l, name).on_hover_text(tip).clicked() {
                app.spec.listen = l;
                app.engine.send(Cmd::Listen(l));
            }
        }
        ui.add_space(8.0);
        let r = ui.add(egui::Slider::new(&mut app.spec.volume, 0.0..=2.0).show_value(false)).on_hover_text("volume");
        if r.changed() { app.engine.send(Cmd::Volume(app.spec.volume)); }
    });
}

pub(crate) fn fmt_bw(hz: f64) -> String {
    if hz >= 1e3 { format!("{:.1} kHz", hz / 1e3) } else { format!("{hz:.0} Hz") }
}

pub(crate) fn rds_box(ui: &mut egui::Ui, r: &crate::dsp::rds::RdsInfo, stereo: bool) {
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(caps("RDS"));
            let name = r.ps.clone().unwrap_or_else(|| if r.ps_partial.trim().is_empty() { "receiving…".into() } else { format!("{}…", r.ps_partial) });
            ui.label(RichText::new(name).color(CYAN).font(bold(20.0)));
            if stereo { ui.label(RichText::new(" stereo ").size(11.5).color(OK).background_color(PANEL)); }
            if r.tp { ui.label(RichText::new(" traffic ").size(11.5).color(AMBER).background_color(PANEL)).on_hover_text("station carries traffic announcements"); }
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

pub(crate) fn discover_page(app: &mut App, ui: &mut egui::Ui) {
    let st = app.engine.shared.lock().discover.clone();
    let running = st.is_some() && app.engine.is_running(ModeKind::Spectrum);
    let other = other_active(app, ModeKind::Spectrum).or_else(|| if app.engine.is_running(ModeKind::Spectrum) && !running { Some("SPECTRUM") } else { None });
    widgets::panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        note(ui, "Walks the whole range 2 MHz at a time, listens a moment at each step and saves every signal that stands out of the noise by at least the SNR below. \
It loops until you stop it; each pass updates what is active. Signals are kept between sessions; star the ones you care about.");
        ui.horizontal_wrapped(|ui| {
            if let Some(go) = widgets::start_stop(ui, running, other) {
                if go {
                    app.start(StartParams::Discover(modes::discover::Params { start_hz: app.disc.range.0 * 1e6, end_hz: app.disc.range.1 * 1e6, dwell_ms: app.disc.dwell_ms, threshold_db: app.disc.thr }));
                } else { app.engine.stop(); }
            }
            ui.separator();
            ui.add_enabled_ui(!running, |ui| {
                egui::ComboBox::from_id_salt("discrange").selected_text(format!("{:.0}–{:.0} MHz", app.disc.range.0, app.disc.range.1)).show_ui(ui, |ui| {
                    for (n, a, b) in modes::discover::RANGES { if ui.selectable_label(false, n).clicked() { app.disc.range = (a, b); } }
                });
                ui.add(egui::DragValue::new(&mut app.disc.range.0).range(24.0..=1760.0).speed(1.0).prefix("from "));
                ui.add(egui::DragValue::new(&mut app.disc.range.1).range(25.0..=1766.0).speed(1.0).prefix("to "));
                ui.label(caps("Dwell"));
                ui.add(egui::Slider::new(&mut app.disc.dwell_ms, 100..=2000).suffix(" ms").logarithmic(true)).on_hover_text("time at each 2 MHz step: longer catches more short bursts (walkies, data), but a pass takes longer");
                ui.label(caps("Keep if SNR ≥"));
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
                    app.page = Page::Spectrum;
                    app.spec.center_mhz = (f / 1e5).round() / 10.0;
                    app.start(StartParams::Spectrum(modes::spectrum::Params { center_hz: app.spec.center_mhz * 1e6, rate: app.spec.rate, fft: app.spec.fft, inspect: None, auto_id: app.auto_id, listen: app.spec.listen, volume: app.spec.volume }));
                }
            }
            note(ui, "bars = strongest signal (dB over noise) at each 2 MHz step of this pass; amber = very strong");
        }
    });
}

pub(crate) fn discoveries_panel(app: &mut App, ui: &mut egui::Ui) {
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
            ui.label(caps("NOTE"));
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
