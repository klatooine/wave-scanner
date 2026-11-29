use super::*;

pub fn weather(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "04", "Meteor-M weather satellites", "Russian polar satellites send live Earth images (LRPT) on 137 MHz as they pass overhead, ~4–6 times a day");
    let running = app.engine.is_running(ModeKind::Weather);
    let sat_info = &SATS[app.wx.sat];
    let armed = app.engine.arm.is_armed(sat_info.name);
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
    egui::Frame::new().fill(ACCENT_BG).stroke(egui::Stroke::new(1.0, ACCENT_LINE)).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        match crate::orbit::next_image(&mine, &obs, now) {
            Some((p, day)) => {
                let live = p.aos <= now;
                ui.horizontal_wrapped(|ui| {
                    ui.label(caps(if live { "Image pass in progress" } else { "Next image" }));
                    ui.label(RichText::new(if live { format!("ends {}", time::until(&p.los)) } else { time::until(&p.aos) }).color(CYAN).font(mono(22.0)));
                    ui.label(RichText::new(format!("{} · {} → {} · max {:.0}° ({})", p.sat.replace("METEOR-", ""), time::day_hm(&p.aos), time::hms(&p.los), p.max_el, crate::orbit::pass_quality(p.max_el).0)).color(WHITE))
                        .on_hover_text(format!("AOS {}\nLOS {}", time::utc_tip(&p.aos), time::utc_tip(&p.los)));
                });
                ui.label(RichText::new(if day {
                    "Daylight pass → full colour visible image expected (plus infrared)"
                } else {
                    "Night pass → infrared channels only (clouds, no colour)"
                }).color(if day { AMBER } else { GREEN_DIM }));
                let sd = crate::sdr::which(&app.engine.cfg.satdump_bin).is_some();
                note(ui, &format!(
                    "image ready ~1–3 min after the pass ends{}. Arm auto-capture and leave the app open, or press Start when the countdown hits zero.",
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
                // stops this capture; armed satellites stay armed for their next passes
                app.engine.stop();
            }
        }
        let all = app.engine.arm.all;
        let arm_txt = if all { "● Armed: all satellites (click to disarm all)" } else if armed { "● Armed: waits for the satellite (click to disarm)" } else { "○ Auto-capture its passes" };
        let b = egui::Button::new(RichText::new(arm_txt).color(if armed { ON_ACCENT } else { CYAN })).fill(if armed { CYAN } else { PANEL2 }).stroke(egui::Stroke::new(1.0, ACCENT_LINE));
        if ui.add(b).on_hover_text("records every pass of this satellite by itself: starts when it rises, stops when it sets, then decodes. Several satellites can be armed at once (table below). Keep the app open.").clicked() {
            if all {
                app.engine.set_arm_all(false);
            } else {
                if !armed {
                    let p = params(app);
                    let a = &mut app.engine.arm;
                    a.baud80 = p.baud == 80_000;
                    a.oqpsk = p.oqpsk;
                    a.auto_decode = p.auto_decode;
                    if app.wx.freq_idx > 0 { a.freqs.insert(sat_info.name.to_string(), p.freq_hz / 1e6); } else { a.freqs.remove(sat_info.name); }
                }
                app.engine.set_armed(sat_info.name, !armed);
            }
        }
        ui.separator();
        ui.add_enabled_ui(!running, |ui| {
            ui.label(caps("SATELLITE"));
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
    egui::CollapsingHeader::new(RichText::new("All satellites").size(14.0).strong()).id_salt("allsats_hdr").default_open(true).show(ui, |ui| {
        crate::ui::globe::satellites_panel(app, ui);
    });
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
                for h in ["SAT", "RISES", "SETS", "MAX", "QUALITY", "LIGHT", "DIR", "STARTS"] { ui.label(caps(h)); }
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
                    ui.label(c(if live { "now".into() } else { time::until(&p.aos) }));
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
                egui::ComboBox::from_id_salt("recs").selected_text(format!("Recordings ({})", recs.len())).show_ui(ui, |ui| {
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

pub(crate) fn texture_for(app: &mut App, ctx: &egui::Context, p: &std::path::Path) -> Option<egui::TextureHandle> {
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

pub(crate) fn pass_details(app: &mut App, ui: &mut egui::Ui, p: &crate::orbit::Pass, sats: &[std::sync::Arc<crate::orbit::Sat>], obs: &Observer) {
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
                if ui.button(RichText::new("○ Capture this satellite's passes").color(CYAN)).clicked() {
                    app.wx.sat = i;
                    app.wx.freq_idx = 0;
                    app.engine.set_armed(SATS[i].name, true);
                }
            }
        }
    });
}

pub(crate) fn recordings_panel(app: &mut App, ui: &mut egui::Ui) {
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
                if ui.add_enabled(has_satdump && !decoding, egui::Button::new("Decode")).clicked() {
                    let baud = if name.contains("80000") || app.wx.baud80 { 80_000 } else { 72_000 };
                    modes::weather::spawn_satdump(&app.engine.cfg, &app.engine.shared, p, baud);
                }
                ui.end_row();
            }
        });
    });
}

// ------------------------------------------------------------------ DOCS
