use super::*;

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
    if let Some((icao, what, mhz)) = app.atc_for.clone() {
        let here = (app.radio.freq_mhz - mhz).abs() < 0.0005;
        if here {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Listening for {what}")).color(CYAN).size(13.5));
                if ui.small_button("Back to ADS-B").on_hover_text("restart ADS-B and select the aircraft again").clicked() {
                    app.selected_plane = Some(icao);
                    app.atc_for = None;
                    app.start(StartParams::Adsb);
                    app.page = Page::Adsb;
                }
            });
        } else {
            app.atc_for = None;
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Radio)) {
            if go { app.start(StartParams::Radio(params(app, false))); } else { app.engine.stop(); }
        }
        ui.separator();
        ui.label(caps("MODE"));
        ui.spacing_mut().item_spacing.x = 0.0;
        for (d, tip) in [(Demod::Wfm, "wide FM: broadcast radio (87.5–108 MHz)"), (Demod::Nfm, "narrow FM: walkie-talkies, marine, ham, taxis"), (Demod::Am, "AM: aircraft voice (118–137 MHz)")] {
            if seg(ui, app.radio.demod == d, d.name()).on_hover_text(tip).clicked() {
                app.radio.demod = d;
                app.engine.send(Cmd::Demod(d));
            }
        }
        ui.spacing_mut().item_spacing.x = 8.0;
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
            egui::ComboBox::from_id_salt("stations").selected_text(format!("Stations ({})", stations.len())).show_ui(ui, |ui| {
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
    ui.add_space(6.0);
    if let Some(f) = band_shortcuts(ui, app.radio.freq_mhz, &RADIO_BANDS) {
        let d = crate::ui::signals::demod_for(f * 1e6, 0.0);
        app.radio.freq_mhz = f;
        if app.radio.demod != d { app.radio.demod = d; app.engine.send(Cmd::Demod(d)); }
        if running { app.engine.send(Cmd::Tune(f * 1e6)); }
    }
    ui.add_space(6.0);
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
                ui.label(caps("TUNE"));
                ui.label(RichText::new(format!("-{}", if span >= 1.0 { format!("{span:.0}M") } else { format!("{:.0}k", span * 1e3) })).color(GREEN_DARK).size(10.5));
                let k = widgets::tune_slider(ui, "radio", &mut app.radio.freq_mhz, span, st, (ui.available_width() - 60.0).clamp(120.0, 460.0));
                ui.label(RichText::new(format!("+{}", if span >= 1.0 { format!("{span:.0}M") } else { format!("{:.0}k", span * 1e3) })).color(GREEN_DARK).size(10.5));
                k
            }).inner;
            if k && (app.radio.freq_mhz - before).abs() > 1e-7 && running {
                app.engine.send(Cmd::Tune(app.radio.freq_mhz * 1e6)); // pauses a running scan
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{:.4}", app.radio.freq_mhz)).font(mono(40.0)).color(if open && running { AMBER } else { WHITE }));
                ui.vertical(|ui| {
                    if let Some(n) = rds.as_ref().and_then(|r| r.ps.clone()).or(known.clone()) {
                        ui.label(RichText::new(n).color(CYAN).font(bold(20.0)));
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
                        if ui.add(egui::Button::new(RichText::new("■ Stop rec").color(RED)).fill(DANGER_BG).stroke(egui::Stroke::new(1.0, RED))).clicked() { app.engine.send(Cmd::Record(false)); }
                        ui.label(RichText::new(format!("● {:02}:{:02}  {}", (*secs as u32) / 60, (*secs as u32) % 60, p.file_name().unwrap_or_default().to_string_lossy())).color(RED).size(11.5));
                    }
                    None => {
                        if ui.add_enabled(running, egui::Button::new(RichText::new("● Rec").color(RED))).on_hover_text(format!("record what you hear to a WAV file in {}/radio", app.engine.cfg.data_dir.display())).clicked() {
                            app.engine.send(Cmd::Record(true));
                        }
                    }
                }
                ui.separator();
                let (mut auto_rec, mut nr) = { let s = app.engine.shared.lock(); (s.radio.auto_record, !s.radio.noise_reduction_off) };
                if ui.checkbox(&mut auto_rec, "auto-record calls").on_hover_text(format!("save every transmission to its own WAV (plus its I/Q) in {}/radio/transmissions — only the calls, no silence or hiss", app.engine.cfg.data_dir.display())).changed() {
                    app.engine.shared.lock().radio.auto_record = auto_rec;
                }
                if ui.checkbox(&mut nr, "noise reduction").on_hover_text("AM / NFM: keep the voice band (300–3000 Hz) and push down the steady hiss under the voice. Recordings get it too.").changed() {
                    app.engine.shared.lock().radio.noise_reduction_off = !nr;
                }
            });
            if running && !audio_ok { ui.label(RichText::new("[!] no audio device — meter only").color(RED)); }
            ui.horizontal(|ui| {
                ui.label(caps("SQUELCH"));
                if ui.add(egui::Slider::new(&mut app.radio.squelch, -90.0..=0.0).suffix(" dB")).changed() { app.engine.send(Cmd::Squelch(app.radio.squelch)); }
                hint(ui, "Mutes audio unless the signal is stronger than this. Set it just above the noise so you only hear real transmissions.");
                if ui.small_button("just above noise").clicked() { app.radio.squelch = sig + 3.0; app.engine.send(Cmd::Squelch(app.radio.squelch)); }
            });
            // the squelch the receiver really uses: never below the measured noise + 6 dB (AM/NFM)
            let thr = app.engine.shared.lock().radio.scan_threshold;
            if running && !scanning && app.radio.demod != Demod::Wfm && thr > app.radio.squelch + 0.5 && thr < 0.0 {
                note(ui, &format!("auto squelch: held at {thr:.0} dB (measured noise + 6 dB) so plain hiss stays muted; raise SQUELCH to be stricter"));
            }
            if app.engine.cfg.gain_db.is_none() {
                ui.label(RichText::new("⚠ Gain is on Auto: the dongle's automatic gain lifts the noise to a loud, fixed level and buries weak voices. Use a fixed gain: about 40 dB for airband, walkie-talkies and ham, 0–10 dB for FM broadcast.").color(AMBER).size(12.0));
            }
            ui.horizontal(|ui| {
                ui.label(caps("VOLUME"));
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
                ui.label(caps("Ranges"));
                for (n, a, b, s, d, tip) in [
                    ("airband", 118.0, 137.0, 25.0 / 3.0, Demod::Am, "aircraft and control towers (AM, 8.33 kHz channels: covers the old 25 kHz ones too)"),
                    ("military air", 225.0, 400.0, 25.0, Demod::Am, "military aircraft, UHF AM (often in the clear; military ground radio is encrypted)"),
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
                let mut auto_rec = app.engine.shared.lock().radio.auto_record;
                if ui.checkbox(&mut auto_rec, "auto-record").on_hover_text(format!("save every transmission to its own file: audio WAV + channel IQ (48 kHz stereo WAV, for decoding later) in {}/radio/transmissions. Works while scanning or listening.", app.engine.cfg.data_dir.display())).changed() {
                    app.engine.shared.lock().radio.auto_record = auto_rec;
                }
                ui.checkbox(&mut app.radio.voice_only, "voice only").on_hover_text("stop only on analog voice: channels that analyse as digital (DMR, dPMR, data bursts) are skipped automatically. Applies when the scan starts.");
                let txt = if running && scanning { "■ Stop scan" } else { "» Scan" };
                if ui.button(RichText::new(txt).color(CYAN)).clicked() {
                    if running && scanning { app.engine.send(Cmd::Scan(None)); }
                    else if running { app.engine.send(Cmd::Scan(params(app, true).scan)); }
                    else { app.start(StartParams::Radio(params(app, true))); }
                }
            });
            if !(running && scanning) {
                note(ui, "How it works: pick a range (or type from/to/step), press » Scan. It checks about 1 MHz of channels at once (the whole airband in a few seconds) \
and STOPS by itself on any channel where someone transmits, so you hear them. When they stop talking it waits 1.5 s for a reply, then continues. \
It loops until you press Stop scan. Everything it found is listed under Activity found, and in Signals on the right.");
            }
            if let (true, Some((a, b, st))) = (running && scanning, scan_range) {
                let (status, thr, locked, paused) = { let s = app.engine.shared.lock(); (s.radio.scan_status.clone(), s.radio.scan_threshold, s.radio.lockouts.len(), s.radio.scan_paused) };
                let stopped = status.starts_with("STOPPED") || status.starts_with("waiting") || paused.is_some();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if status.is_empty() { "starting…".to_string() } else { status }).color(if stopped { AMBER } else { CYAN }).strong());
                    if let Some(p) = paused {
                        if ui.add(egui::Button::new(RichText::new("▶ Resume").color(ON_ACCENT).strong()).fill(CYAN)).on_hover_text(format!("continue scanning from {:.4} MHz", p / 1e6)).clicked() {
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
            {
                let (cur, saved) = { let s = app.engine.shared.lock(); (s.radio.tx_recording.clone(), s.radio.tx_saved.front().cloned().map(|x| (x, s.radio.tx_saved.len()))) };
                if let Some((p, secs)) = &cur {
                    ui.label(RichText::new(format!("● auto-recording {:.0} s  {}", secs, p.file_name().unwrap_or_default().to_string_lossy())).color(RED).size(11.5));
                }
                if let Some(((t, f, secs, p), n)) = saved {
                    ui.label(RichText::new(format!("{n} transmissions saved · last {t} {:.4} MHz {secs:.0} s → {}", f / 1e6, p.display())).color(GREEN_DIM).size(11.0));
                }
            }
            if !hits.is_empty() {
                ui.label(caps("ACTIVITY FOUND"));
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
                section(ui, "Transmission");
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
                ui.label(caps("CTCSS"));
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
        note(ui, if scanning { "click the spectrum to tune exactly there — the scan pauses, Resume continues where it was" } else { "click the spectrum to tune exactly there" });
        widgets::waterfall(ui, &app.wf_tex, 120.0);
    }
}

// ------------------------------------------------------------------ DIGITAL DATA
