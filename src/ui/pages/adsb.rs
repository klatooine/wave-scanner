use super::*;

pub fn adsb(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "03", "ADS-B sky scanner", "aircraft broadcast their identity, position, altitude and speed on 1090 MHz — decoded live");
    let running = app.engine.is_running(ModeKind::Adsb);
    ui.horizontal_wrapped(|ui| {
        if let Some(go) = widgets::start_stop(ui, running, other_active(app, ModeKind::Adsb)) {
            if go { app.start(StartParams::Adsb); } else { app.engine.stop(); }
        }
        ui.separator();
        ui.label(caps("RANGE"));
        let mut persist = false;
        let r = ui.add(egui::Slider::new(&mut app.engine.cfg.adsb_max_range_km, 5.0..=450.0).logarithmic(true).fixed_decimals(0).suffix(" km"));
        persist |= r.drag_stopped() || (r.changed() && !r.dragged());
        if ui.small_button("Centre on me").clicked() { app.radar_view = None; }
        if let Some(sel) = app.selected_plane {
            if ui.small_button("Centre on selected").clicked() {
                let s = app.engine.shared.lock();
                if let Some((Some(la), Some(lo))) = s.adsb.aircraft.get(&sel).map(|a| (a.lat, a.lon)) { app.radar_view = Some((la, lo)); }
            }
        }
        ui.separator();
        persist |= ui.checkbox(&mut app.engine.cfg.map_enabled, "Map").on_hover_text("vector basemap from OpenFreeMap (cached in ~/wave-scanner-data/tiles)").changed();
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
    egui::CollapsingHeader::new(RichText::new("Offline data (map and aircraft database)").color(CYAN)).id_salt("offline").show(ui, |ui| offline_panel(app, ui));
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
    // ACARS messages heard earlier (Data page, one dongle) matched to the aircraft on the map
    app.acars.refresh(&app.engine.cfg.store_dir(), 30);
    let marks: std::collections::HashSet<u32> = planes.iter().filter(|a| {
        let reg = app.acdb.get(a.icao).map(|e| e.registration);
        !app.acars.for_aircraft(reg.as_deref(), &a.callsign).is_empty()
    }).map(|a| a.icao).collect();
    if app.acars.total > 0 {
        note(ui, &format!("{} ACARS message(s) in the last 24 h · {} aircraft on the map have some (magenta mark)", app.acars.total, marks.len()));
    }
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
        let inp = widgets::radar(ui, &planes, station, view, range, t, app.selected_plane, map, side, &marks);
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

pub(crate) fn aircraft_table(app: &mut App, ui: &mut egui::Ui, planes: &[&crate::state::Aircraft], running: bool) {
    egui::ScrollArea::vertical().id_salt("planes").max_height(ui.available_height().min(420.0).max(200.0)).show(ui, |ui| {
        egui::Grid::new("planes").striped(true).spacing(Vec2::new(10.0, 3.0)).show(ui, |ui| {
            for (h, tip) in [
                ("ICAO", "transponder address"), ("CALLSIGN", "flight id — hover for meaning"), ("OPERATOR", "decoded from the callsign"),
                ("ALT ft", "altitude"), ("GS kt", "ground speed"), ("TRK", "track °"), ("V/S", "ft/min"), ("SQWK", "ATC code"),
                ("DIST", "from you"), ("LAST SEEN", "local time — hover for UTC; kept 10 min"),
            ] {
                ui.label(caps(h)).on_hover_text(tip);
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

pub(crate) fn aircraft_details(app: &mut App, ui: &mut egui::Ui, a: &crate::state::Aircraft) {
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
                ui.add_space(4.0);
                controller_row(app, ui, a);
                acars_list(app, ui, a, offline.as_ref().map(|e| e.registration.clone()));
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

pub(crate) fn icao_country(icao: u32) -> &'static str {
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

pub(crate) fn location_row(app: &mut App, ui: &mut egui::Ui) {
    let c = &app.engine.cfg;
    let (mut la, mut lo, mut alt) = app.loc_edit.unwrap_or((c.station_lat, c.station_lon, c.station_alt_m));
    ui.label(caps("MY LOCATION"));
    let mut ch = ui.add(egui::DragValue::new(&mut la).range(-90.0..=90.0).speed(0.001).fixed_decimals(4).prefix("lat ")).changed();
    ch |= ui.add(egui::DragValue::new(&mut lo).range(-180.0..=180.0).speed(0.001).fixed_decimals(4).prefix("lon ")).changed();
    ch |= ui.add(egui::DragValue::new(&mut alt).range(-100.0..=5000.0).speed(1.0).fixed_decimals(0).prefix("alt ").suffix(" m")).changed();
    if ch { app.loc_edit = Some((la, lo, alt)); }
    if let Some(v) = app.radar_view {
        if ui.small_button("use map centre").on_hover_text("drag the radar to your house first").clicked() { app.loc_edit = Some((v.0, v.1, alt)); }
    }
    hint(ui, "Your antenna position: used for distances/bearings, decoding positions of planes that send only half a position, and satellite pass predictions. Get it from any map app (right-click → coordinates). Drag the radar and press 'use map centre' to pick it on the map.");
    if let Some((la, lo, alt)) = app.loc_edit {
        if ui.add(egui::Button::new(RichText::new("Save location").color(ON_ACCENT).strong()).fill(CYAN)).clicked() {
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

pub(crate) fn offline_panel(app: &mut App, ui: &mut egui::Ui) {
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

/// "Hear its controller": the likely ATC frequencies for this aircraft, one click to listen.
fn controller_row(app: &mut App, ui: &mut egui::Ui, a: &crate::state::Aircraft) {
    app.recs.refresh(60);
    let heard = app.recs.heard_khz(chrono::Local::now() - chrono::Duration::days(7));
    let picks = crate::modes::atc::pick(a, &app.atc, &heard);
    let Some(first) = picks.first() else { return };
    ui.label(RichText::new("Hear its controller").font(bold(13.0)).color(TEXT));
    note(ui, &format!("likely {} — {}", first.freq.role.name(), first.why));
    let mut go = None;
    ui.horizontal_wrapped(|ui| {
        for (i, p) in picks.iter().take(5).enumerate() {
            let txt = format!("▶ {:.3} {}{}", p.freq.mhz, p.freq.name, if p.heard > 0 { format!(" · {} call{} here", p.heard, if p.heard == 1 { "" } else { "s" }) } else { String::new() });
            let b = if i == 0 {
                egui::Button::new(RichText::new(txt).color(ON_ACCENT).strong()).fill(CYAN).corner_radius(6.0)
            } else {
                egui::Button::new(RichText::new(txt).color(GREEN).size(12.0)).fill(PANEL2).corner_radius(6.0)
            };
            if ui.add(b).on_hover_text(format!("{} · {}", p.freq.role.name(), p.why)).clicked() { go = Some(p.clone()); }
        }
    });
    note(ui, &format!("switches the dongle from ADS-B to the radio (AM, auto squelch). Frequencies: {} — edit it if one is wrong", crate::modes::atc::AtcTable::path(&app.engine.cfg.data_dir).display()));
    if let Some(p) = go {
        let who = if a.callsign.trim().is_empty() { format!("{:06X}", a.icao) } else { a.callsign.trim().to_string() };
        crate::okay!("atc", "{who}: listening to {} {:.3} MHz ({})", p.freq.name, p.freq.mhz, p.why);
        app.radio.freq_mhz = p.freq.mhz;
        app.radio.demod = Demod::Am;
        // below the noise = automatic squelch (measured noise + 6 dB)
        app.radio.squelch = -90.0;
        app.atc_for = Some((a.icao, format!("{who} · {} ({})", p.freq.name, p.freq.role.name()), p.freq.mhz));
        app.start(StartParams::Radio(modes::radio::Params { freq_hz: p.freq.mhz * 1e6, demod: Demod::Am, squelch_db: -90.0, volume: app.radio.volume, scan: None }));
        app.page = Page::Radio;
    }
}

/// ACARS messages of this aircraft from the last 24 h.
fn acars_list(app: &mut App, ui: &mut egui::Ui, a: &crate::state::Aircraft, reg: Option<String>) {
    let msgs: Vec<crate::msglog::LogMsg> = app.acars.for_aircraft(reg.as_deref(), &a.callsign).into_iter().cloned().collect();
    if msgs.is_empty() {
        note(ui, "no ACARS from this aircraft in the last 24 h (run Data → ACARS for a while to collect some; one dongle, so not at the same time as ADS-B)");
        return;
    }
    egui::CollapsingHeader::new(RichText::new(format!("ACARS messages ({}, last 24 h)", msgs.len())).color(MAGENTA)).id_salt(("acars", a.icao)).default_open(true).show(ui, |ui| {
        for m in msgs.iter().take(30) {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(time::hms(&m.time)).font(mono(11.5)).color(GREEN_DIM));
                ui.label(RichText::new(&m.summary).size(12.0).color(WHITE));
            });
            if let Some(t) = m.field("text").filter(|t| t.len() > 100) {
                ui.label(RichText::new(t).font(mono(11.0)).color(TEXT));
            }
        }
    });
}
