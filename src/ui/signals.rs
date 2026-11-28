//! The signal list: every signal any mode has found (persisted in discoveries.json), always
//! shown on the right. It filters itself to the page you are on, and has search, type,
//! SNR threshold, favourites and an "interesting" filter. Clicking a row tunes there;
//! ↗ opens the full Inspect page.
use super::app::{App, Page};
use super::theme::*;
use super::widgets::fmt_freq;
use crate::modes::{self, Cmd, Demod, StartParams};
use crate::state::{Finding, ModeKind};
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};

/// What a signal most likely is, from its frequency and whatever the modes said about it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Broadcast,
    Voice,
    Data,
    Sensor,
    Aircraft,
    Satellite,
    Tv,
    Phone,
    Spur,
    Unknown,
}

impl Kind {
    pub const ALL: [Kind; 10] = [Kind::Broadcast, Kind::Voice, Kind::Data, Kind::Sensor, Kind::Aircraft, Kind::Satellite, Kind::Tv, Kind::Phone, Kind::Spur, Kind::Unknown];
    pub fn name(self) -> &'static str {
        match self {
            Kind::Broadcast => "Broadcast",
            Kind::Voice => "Voice",
            Kind::Data => "Data",
            Kind::Sensor => "Sensor",
            Kind::Aircraft => "Aircraft",
            Kind::Satellite => "Satellite",
            Kind::Tv => "TV",
            Kind::Phone => "Phone network",
            Kind::Spur => "Receiver spur",
            Kind::Unknown => "Unknown",
        }
    }
    /// short badge text
    pub fn badge(self) -> &'static str {
        match self {
            Kind::Broadcast => "BCAST",
            Kind::Voice => "VOICE",
            Kind::Data => "DATA",
            Kind::Sensor => "ISM",
            Kind::Aircraft => "ADS-B",
            Kind::Satellite => "SAT",
            Kind::Tv => "TV",
            Kind::Phone => "CELL",
            Kind::Spur => "SPUR",
            Kind::Unknown => "?",
        }
    }
}

/// The part of the list a page cares about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Voice,
    Adsb,
    Satellite,
    Ism,
    Data,
    Tv,
}

impl Section {
    pub fn describe(self) -> &'static str {
        match self {
            Section::Voice => "voice & audio",
            Section::Adsb => "aircraft (1090 MHz)",
            Section::Satellite => "satellite downlinks",
            Section::Ism => "sensors & remotes",
            Section::Data => "digital data & unknowns",
            Section::Tv => "TV multiplexes",
        }
    }
    pub fn page_name(self) -> &'static str {
        match self {
            Section::Voice => "Radio",
            Section::Adsb => "ADS-B",
            Section::Satellite => "Satellites",
            Section::Ism => "ISM",
            Section::Data => "Data",
            Section::Tv => "TV",
        }
    }
    pub fn contains(self, k: Kind) -> bool {
        match self {
            Section::Voice => matches!(k, Kind::Voice | Kind::Broadcast),
            Section::Adsb => k == Kind::Aircraft,
            Section::Satellite => k == Kind::Satellite,
            Section::Ism => k == Kind::Sensor,
            Section::Data => matches!(k, Kind::Data | Kind::Unknown),
            Section::Tv => k == Kind::Tv,
        }
    }
}

pub fn kind_of(f: &Finding) -> Kind {
    let k = f.kind.to_lowercase();
    let m = f.freq / 1e6;
    let has = |w: &[&str]| w.iter().any(|x| k.contains(x));
    if has(&["spur"]) { return Kind::Spur; }
    if (1089.0..1091.0).contains(&m) || has(&["ads-b", "adsb"]) { return Kind::Aircraft; }
    if (137.0..138.0).contains(&m) || has(&["meteor", "noaa", "satellite", "lrpt"]) { return Kind::Satellite; }
    if (433.05..434.79).contains(&m) || (863.0..870.0).contains(&m) || (314.0..316.0).contains(&m) || has(&["ism", "rtl_433", "sensor"]) { return Kind::Sensor; }
    if has(&["pocsag", "flex", "dmr", "aprs", "acars", "ais", "fsk", "pager", "tetra", "digital", "data", "packet"]) && !has(&["broadcast"]) { return Kind::Data; }
    if ((470.0..694.0).contains(&m) && f.bw_hz > 1e6) || has(&["dvb"]) { return Kind::Tv; }
    if (87.5..108.0).contains(&m) || (174.0..240.0).contains(&m) || has(&["broadcast", "dab", "rds"]) { return Kind::Broadcast; }
    if (791.0..821.0).contains(&m) || (925.0..960.0).contains(&m) || (1805.0..1880.0).contains(&m) || has(&["gsm", "4g", "lte"]) { return Kind::Phone; }
    if (118.0..137.0).contains(&m) || (144.0..146.0).contains(&m) || (156.0..163.0).contains(&m) || (430.0..440.0).contains(&m) || (446.0..446.2).contains(&m)
        || has(&["voice", "nfm", "airband", "ham", "pmr", "marine", " am"]) { return Kind::Voice; }
    Kind::Unknown
}

/// Likely to be worth a look: not a broadcast / phone network / TV / spur, and either rare,
/// caught by the scanner, hunt or a decoder, or a solid unknown.
pub fn interesting(f: &Finding) -> bool {
    let k = kind_of(f);
    if matches!(k, Kind::Broadcast | Kind::Phone | Kind::Tv | Kind::Spur) { return false; }
    f.hits < 5
        || f.sources.iter().any(|s| s == "hunt" || s == "scanner" || s == "radio")
        || k == Kind::Data
        || (k == Kind::Unknown && f.snr_db >= 15.0)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Sort {
    #[default]
    Snr,
    Freq,
    Recent,
}

pub struct ListState {
    pub query: String,
    pub kind: Option<Kind>,
    pub min_snr: f32,
    pub fav_only: bool,
    pub interesting_only: bool,
    /// ignore the page's section filter
    pub show_all: bool,
    pub sort: Sort,
    pub confirm_forget: bool,
}

impl Default for ListState {
    fn default() -> Self {
        Self { query: String::new(), kind: None, min_snr: 0.0, fav_only: false, interesting_only: false, show_all: false, sort: Sort::Snr, confirm_forget: false }
    }
}

/// Apply every filter; returns the matching findings, sorted.
pub fn filtered(items: &[Finding], st: &ListState, section: Option<Section>) -> Vec<Finding> {
    let q = st.query.trim().to_lowercase();
    let mut v: Vec<Finding> = items.iter().filter(|f| {
        let k = kind_of(f);
        if let Some(s) = section { if !st.show_all && !s.contains(k) { return false; } }
        if let Some(want) = st.kind { if k != want { return false; } }
        if f.snr_db < st.min_snr { return false; }
        if st.fav_only && !f.favourite { return false; }
        if st.interesting_only && !interesting(f) { return false; }
        if !q.is_empty() {
            let hay = format!("{:.4} {} {} {} {}", f.freq / 1e6, f.kind, f.note, k.name(), f.sources.join(" ")).to_lowercase();
            if !q.split_whitespace().all(|w| hay.contains(w)) { return false; }
        }
        true
    }).cloned().collect();
    match st.sort {
        Sort::Snr => v.sort_by(|a, b| b.snr_db.partial_cmp(&a.snr_db).unwrap_or(std::cmp::Ordering::Equal)),
        Sort::Freq => v.sort_by(|a, b| a.freq.partial_cmp(&b.freq).unwrap_or(std::cmp::Ordering::Equal)),
        Sort::Recent => v.sort_by(|a, b| b.last.cmp(&a.last)),
    }
    v
}

fn ago(unix: i64) -> String {
    let d = chrono::Utc::now().timestamp() - unix;
    if d < 5 { "now".into() }
    else if d < 60 { format!("{d} s ago") }
    else if d < 3600 { format!("{} min ago", d / 60) }
    else if d < 86_400 { format!("{} h ago", d / 3600) }
    else { format!("{} d ago", d / 86_400) }
}

fn chip(ui: &mut egui::Ui, on: bool, text: &str, col: Color32) -> egui::Response {
    let (fg, fill, stroke) = if on { (col, Color32::from_rgb(30, 26, 16), col) } else { (Color32::from_rgb(181, 188, 201), Color32::TRANSPARENT, GREEN_DARK) };
    ui.add(egui::Button::new(RichText::new(text).size(12.0).color(fg)).fill(fill).stroke(Stroke::new(1.0, stroke)).corner_radius(12.0))
}

pub fn panel(app: &mut App, ui: &mut egui::Ui) {
    let section = app.page.section();
    let (items, total) = {
        let s = app.engine.shared.lock();
        (filtered(&s.discoveries.items, &app.signals, section), s.discoveries.items.len())
    };
    let st = &mut app.signals;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Signals").font(bold(15.0)));
        ui.label(RichText::new(format!("{} shown · {} found", items.len(), total)).size(12.0).color(GREEN_DIM));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let name = match st.sort { Sort::Snr => "SNR", Sort::Freq => "Frequency", Sort::Recent => "Recent" };
            egui::ComboBox::from_id_salt("sig_sort").selected_text(RichText::new(format!("Sort: {name}")).size(12.0)).width(110.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut st.sort, Sort::Snr, "SNR (strongest first)");
                ui.selectable_value(&mut st.sort, Sort::Freq, "Frequency");
                ui.selectable_value(&mut st.sort, Sort::Recent, "Last seen");
            });
        });
    });
    ui.add_space(4.0);
    ui.add(egui::TextEdit::singleline(&mut st.query).hint_text("Search frequency, name, type, notes").desired_width(f32::INFINITY).margin(Vec2::new(8.0, 6.0)));
    ui.add_space(4.0);
    if let Some(sec) = section {
        egui::Frame::new().fill(if st.show_all { PANEL2 } else { ACCENT_BG }).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // link first (right-aligned) so the text wraps in what is left instead of under it
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let t = if st.show_all { format!("Only {}", sec.page_name()) } else { "Show all".to_string() };
                    if ui.link(RichText::new(t).size(12.0)).clicked() { st.show_all = !st.show_all; }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true), |ui| {
                        if st.show_all {
                            ui.label(RichText::new("Showing everything").size(12.0).color(Color32::from_rgb(181, 188, 201)));
                        } else {
                            ui.label(RichText::new(format!("Showing {} ({})", sec.describe(), sec.page_name())).size(12.0).color(Color32::from_rgb(159, 221, 235)));
                        }
                    });
                });
            });
        });
        ui.add_space(4.0);
    }
    ui.horizontal_wrapped(|ui| {
        let label = st.kind.map(|k| format!("Type: {}", k.name())).unwrap_or_else(|| "Type: any".into());
        egui::ComboBox::from_id_salt("sig_kind").selected_text(RichText::new(label).size(12.0)).width(120.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut st.kind, None, "any");
            for k in Kind::ALL { ui.selectable_value(&mut st.kind, Some(k), k.name()); }
        });
        if chip(ui, st.fav_only, "★ Favourites", AMBER).on_hover_text("only signals you starred (they are kept forever)").clicked() { st.fav_only = !st.fav_only; }
        if chip(ui, st.interesting_only, "◆ Interesting", AMBER)
            .on_hover_text("likely worth a look: not a broadcast, phone network, TV or receiver spur, and rarely seen, caught by the scanner / hunt, decoded as data, or a strong unknown")
            .clicked() { st.interesting_only = !st.interesting_only; }
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("SNR ≥").size(12.0).color(GREEN_DIM));
        ui.label(RichText::new(format!("{:>2.0} dB", st.min_snr)).font(mono(12.0)));
        ui.add(egui::Slider::new(&mut st.min_snr, 0.0..=40.0).show_value(false));
    });
    ui.add_space(4.0);
    ui.separator();

    let selected = app.spec.cursor.or_else(|| if app.page == Page::Radio { Some(app.radio.freq_mhz * 1e6) } else { None });
    let mut tune: Option<Finding> = None;
    let mut inspect: Option<f64> = None;
    let mut star: Option<f64> = None;
    let footer_h = 58.0;
    egui::ScrollArea::vertical().id_salt("siglist").max_height((ui.available_height() - footer_h).max(80.0)).auto_shrink([false, false]).show(ui, |ui| {
        if items.is_empty() {
            ui.add_space(10.0);
            ui.label(RichText::new(if total == 0 { "Nothing found yet. Start Spectrum, Radio or a Scan and signals land here." } else { "Nothing matches these filters." }).color(GREEN_DIM));
        }
        for f in &items {
            let k = kind_of(f);
            let sel = selected.map(|c| (c - f.freq).abs() < (f.bw_hz / 2.0).max(5e3)).unwrap_or(false);
            let fill = if sel { ACCENT_BG } else { Color32::TRANSPARENT };
            let resp = egui::Frame::new().fill(fill).corner_radius(6.0).inner_margin(egui::Margin::symmetric(6, 5)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let sc = if f.favourite { AMBER } else { Color32::from_rgb(58, 66, 82) };
                    if ui.add(egui::Button::new(RichText::new("★").size(15.0).color(sc)).frame(false)).on_hover_text(if f.favourite { "remove from favourites" } else { "add to favourites (kept forever)" }).clicked() { star = Some(f.freq); }
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{:.4}", f.freq / 1e6)).font(mono(13.0)).color(GREEN));
                            ui.label(RichText::new(format!(" {} ", k.badge())).size(10.5).color(Color32::from_rgb(159, 221, 235)).background_color(Color32::from_rgb(26, 34, 48)));
                            if interesting(f) { ui.label(RichText::new("◆").size(11.0).color(AMBER)).on_hover_text("likely interesting"); }
                        });
                        let name = if !f.note.is_empty() { f.note.clone() } else if !f.kind.is_empty() { f.kind.clone() } else { crate::ui::pages::band_name(f.freq).to_string() };
                        ui.label(RichText::new(super::app::truncate(&name, 34)).size(12.0).color(Color32::from_rgb(181, 188, 201)));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("↗").size(14.0)).min_size(Vec2::new(28.0, 28.0))).on_hover_text("open in Inspect").clicked() { inspect = Some(f.freq); }
                        ui.vertical(|ui| {
                            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                                ui.label(RichText::new(format!("{:.0} dB", f.snr_db)).font(mono(12.0)));
                                ui.label(RichText::new(ago(f.last)).size(11.0).color(GREEN_DIM));
                            });
                        });
                    });
                });
            }).response;
            let r = ui.interact(resp.rect, ui.make_persistent_id(("sigrow", f.freq.to_bits())), Sense::click());
            if r.hovered() && !sel { ui.painter().rect_stroke(resp.rect, 6.0, Stroke::new(1.0, GREEN_DARK), egui::StrokeKind::Inside); }
            let r = r.on_hover_text(format!("{}\n{} · seen {} times · by {}\nclick to tune here", fmt_freq(f.freq), k.name(), f.hits, f.sources.join(", ")));
            if r.clicked() { tune = Some(f.clone()); }
        }
    });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new("◆ = likely interesting").size(11.0).color(GREEN_DIM));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if app.signals.confirm_forget {
                if ui.small_button(RichText::new("Yes, forget").color(RED)).clicked() {
                    app.engine.shared.lock().discoveries.refresh();
                    app.signals.confirm_forget = false;
                }
                if ui.small_button("Cancel").clicked() { app.signals.confirm_forget = false; }
            } else if ui.small_button("Forget all but ★").on_hover_text("clear the list, keeping favourites").clicked() {
                app.signals.confirm_forget = true;
            }
        });
    });

    if let Some(fq) = star {
        let mut s = app.engine.shared.lock();
        if let Some(x) = s.discoveries.items.iter_mut().find(|x| x.freq == fq) { x.favourite = !x.favourite; }
        s.discoveries.dirty = true;
        s.discoveries.rev += 1;
    }
    if let Some(f) = tune { tune_to(app, &f); }
    if let Some(f) = inspect { open_inspect(app, f); }
}

/// Demodulator that fits a frequency / finding.
pub fn demod_for(freq: f64, bw: f64) -> Demod {
    if bw > 100e3 || (87.5e6..108e6).contains(&freq) { Demod::Wfm }
    else if (108e6..137e6).contains(&freq) { Demod::Am }
    else { Demod::Nfm }
}

/// Clicking a row: go there in whatever this page does.
pub fn tune_to(app: &mut App, f: &Finding) {
    match app.page {
        Page::Radio => {
            app.radio.freq_mhz = (f.freq / 1e6 * 1e5).round() / 1e5;
            app.radio.demod = demod_for(f.freq, f.bw_hz);
            if app.engine.is_running(ModeKind::Radio) {
                app.engine.send(Cmd::Demod(app.radio.demod));
                app.engine.send(Cmd::Tune(f.freq));
            }
        }
        Page::Data => {
            app.data.custom_mhz = (f.freq / 1e6 * 1e5).round() / 1e5;
        }
        Page::Inspect => open_inspect(app, f.freq),
        _ => {
            app.page = Page::Spectrum;
            show_in_spectrum(app, f.freq);
        }
    }
}

/// Put `freq` in the spectrum view and select it (retunes only if it is out of view).
pub fn show_in_spectrum(app: &mut App, freq: f64) {
    let span = app.spec.rate as f64;
    let center = app.spec.center_mhz * 1e6;
    let running = app.engine.is_running(ModeKind::Spectrum);
    if (freq - center).abs() > span * 0.4 || (freq - center).abs() < 20e3 {
        // keep the signal off the DC spike in the middle
        app.spec.center_mhz = ((freq - span * 0.15) / 1e3).round() / 1e3;
        if running { app.engine.send(Cmd::Tune(app.spec.center_mhz * 1e6)); }
    }
    app.spec.cursor = Some(freq);
    if running { app.engine.send(Cmd::Inspect(Some(freq))); }
}

/// Open the full Inspect page on `freq`, starting the spectrum receiver there if needed.
pub fn open_inspect(app: &mut App, freq: f64) {
    if app.page != Page::Inspect { app.insp.came_from = app.page; }
    app.page = Page::Inspect;
    if app.engine.is_running(ModeKind::Spectrum) {
        show_in_spectrum(app, freq);
    } else {
        let span = app.spec.rate as f64;
        app.spec.center_mhz = ((freq - span * 0.15) / 1e3).round() / 1e3;
        app.spec.cursor = Some(freq);
        app.start(StartParams::Spectrum(modes::spectrum::Params {
            center_hz: app.spec.center_mhz * 1e6, rate: app.spec.rate, fft: app.spec.fft, inspect: Some(freq),
            auto_id: false, listen: app.spec.listen, volume: app.spec.volume,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(mhz: f64, bw: f64, kind: &str) -> Finding {
        Finding { freq: mhz * 1e6, bw_hz: bw, snr_db: 20.0, hits: 10, kind: kind.into(), sources: vec!["discover".into()], ..Default::default() }
    }

    #[test]
    fn kinds_from_band_and_label() {
        assert_eq!(kind_of(&f(98.4, 180e3, "FM broadcast")), Kind::Broadcast);
        assert_eq!(kind_of(&f(446.00625, 11e3, "")), Kind::Voice);
        assert_eq!(kind_of(&f(433.92, 30e3, "")), Kind::Sensor);
        assert_eq!(kind_of(&f(1090.0, 2e6, "")), Kind::Aircraft);
        assert_eq!(kind_of(&f(466.075, 12e3, "POCSAG pager")), Kind::Data);
        assert_eq!(kind_of(&f(658.0, 7.6e6, "")), Kind::Tv);
        assert_eq!(kind_of(&f(230.4, 1e3, "possible receiver spur (28.8 MHz harmonic)")), Kind::Spur);
        assert_eq!(kind_of(&f(412.45, 11e3, "narrow (voice / data)")), Kind::Data);
        assert_eq!(kind_of(&f(299.1, 4e3, "")), Kind::Unknown);
    }

    #[test]
    fn interesting_skips_broadcasts_and_keeps_rare_or_decoded() {
        assert!(!interesting(&f(98.4, 180e3, "FM broadcast")));
        let mut pmr = f(446.00625, 11e3, "");
        assert!(!interesting(&pmr));
        pmr.sources.push("scanner".into());
        assert!(interesting(&pmr));
        let mut rare = f(299.1, 4e3, "");
        rare.hits = 2;
        assert!(interesting(&rare));
        assert!(interesting(&f(466.075, 12e3, "POCSAG")));
    }

    #[test]
    fn filters_combine() {
        let mut fav = f(145.5, 12e3, "2 m ham");
        fav.favourite = true;
        let items = vec![f(98.4, 180e3, "FM broadcast"), fav, f(1090.0, 2e6, ""), f(433.92, 30e3, "")];
        let mut st = ListState::default();
        // Radio page: voice + broadcast only
        assert_eq!(filtered(&items, &st, Some(Section::Voice)).len(), 2);
        st.show_all = true;
        assert_eq!(filtered(&items, &st, Some(Section::Voice)).len(), 4);
        st.fav_only = true;
        assert_eq!(filtered(&items, &st, None).len(), 1);
        st.fav_only = false;
        st.query = "433".into();
        assert_eq!(filtered(&items, &st, None)[0].freq, 433.92e6);
        st.query.clear();
        st.min_snr = 25.0;
        assert!(filtered(&items, &st, None).is_empty());
        st.min_snr = 0.0;
        st.kind = Some(Kind::Aircraft);
        assert_eq!(filtered(&items, &st, None).len(), 1);
    }
}
