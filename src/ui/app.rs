//! Main window: header, left mode menu, page area, bottom status bar.
use super::theme::*;
use super::widgets;
use crate::config::Config;
use crate::engine::Engine;
use crate::modes::{Demod, StartParams};
use crate::state::ModeKind;
use eframe::egui::{self, Color32, Key, RichText, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Spectrum,
    Sweep,
    Adsb,
    Weather,
    Radio,
    Ism,
    Data,
    Tv,
    Logs,
    Settings,
    Docs,
}

impl Page {
    pub fn mode(self) -> Option<ModeKind> {
        Some(match self {
            Page::Spectrum => ModeKind::Spectrum,
            Page::Sweep => ModeKind::Sweep,
            Page::Adsb => ModeKind::Adsb,
            Page::Weather => ModeKind::Weather,
            Page::Radio => ModeKind::Radio,
            Page::Ism => ModeKind::Ism,
            Page::Data => ModeKind::Data,
            Page::Tv => ModeKind::Tv,
            _ => return None,
        })
    }
    pub fn of(m: ModeKind) -> Page {
        match m {
            ModeKind::Spectrum => Page::Spectrum,
            ModeKind::Sweep => Page::Sweep,
            ModeKind::Adsb => Page::Adsb,
            ModeKind::Weather => Page::Weather,
            ModeKind::Radio => Page::Radio,
            ModeKind::Ism => Page::Ism,
            ModeKind::Data => Page::Data,
            ModeKind::Tv => Page::Tv,
        }
    }
    const NAV: [(Page, &'static str, &'static str, &'static str); 11] = [
        (Page::Spectrum, "01", "SPECTRUM", "live FFT + waterfall"),
        (Page::Sweep, "02", "BAND SWEEP", "wide range survey"),
        (Page::Adsb, "03", "ADS-B SKY", "aircraft @ 1090 MHz"),
        (Page::Weather, "04", "METEOR SAT", "LRPT weather images"),
        (Page::Radio, "05", "RADIO RX", "FM / AM / NFM + scan"),
        (Page::Ism, "06", "ISM SENSORS", "433/868 MHz devices"),
        (Page::Data, "07", "DIGITAL DATA", "ACARS·AIS·APRS·POCSAG·DMR"),
        (Page::Tv, "08", "DVB-T TV", "digital TV channels"),
        (Page::Logs, "09", "LOGS", "event console"),
        (Page::Settings, "10", "SETTINGS", "device & station"),
        (Page::Docs, "11", "DOCS", "radio 101 & how it works"),
    ];
}

pub struct DiscForm { pub tab: u8, pub range: (f64, f64), pub dwell_ms: u64, pub thr: f32, pub filter: String, pub fav_only: bool, pub sort: u8, pub sel: Option<f64>, pub confirm_refresh: bool, pub note_edit: String }
pub struct SpecForm { pub center_mhz: f64, pub rate: u32, pub fft: usize, pub db_min: f32, pub db_max: f32, pub cursor: Option<f64>, pub listen: crate::modes::Listen, pub volume: f32 }
pub struct SweepForm { pub start_mhz: f64, pub end_mhz: f64, pub bin_khz: f64, pub interval: f32 }
pub struct WxForm { pub sel_pass: Option<(String, i64)>, pub sat: usize, pub freq_idx: usize, pub baud80: bool, pub oqpsk: bool, pub record: bool, pub auto_decode: bool, pub apt_in: String, pub satdump_in: String, pub selected_img: Option<PathBuf> }
pub struct RadioForm { pub voice_only: bool, pub freq_mhz: f64, pub demod: Demod, pub squelch: f32, pub volume: f32, pub step_khz: f64, pub scan_start: f64, pub scan_end: f64, pub scan_step_khz: f64 }
pub struct IsmForm { pub freq_mhz: f64 }
pub struct DataForm { pub sel_hunt: Option<u64>, pub sel_entity: Option<String>, pub band: (f64, f64), pub proto: crate::modes::data::Proto, pub custom_mhz: f64, pub selected: Option<usize>, pub filter: String }
pub struct TvForm { pub big: bool, pub bands: Vec<f32>, pub peaks: Vec<f32>, pub full: bool, pub ch: u32, pub sel: Option<u32>, pub tex: Option<egui::TextureHandle>, pub seq: u64, pub volume: f32 }
pub struct LogForm { pub filter: String, pub min_level: usize, pub autoscroll: bool }

pub struct App {
    pub engine: Engine,
    pub page: Page,
    pub spec: SpecForm,
    pub sweep: SweepForm,
    pub wx: WxForm,
    pub radio: RadioForm,
    pub ism: IsmForm,
    pub logs: LogForm,
    pub data: DataForm,
    pub tv: TvForm,
    pub disc: DiscForm,
    pub docs_filter: String,
    pub cfg_edit: Config,
    pub gain_auto: bool,
    pub gain_val: f32,
    pub wf_tex: Option<egui::TextureHandle>,
    pub wf_rev: u64,
    pub sweep_tex: Option<egui::TextureHandle>,
    pub sweep_rev: u64,
    pub img_tex: HashMap<PathBuf, egui::TextureHandle>,
    pub selected_plane: Option<u32>,
    pub map_tiles: crate::map::MapTiles,
    pub lookups: crate::modes::adsb_info::Lookups,
    pub acdb: crate::modes::acdb::DbHandle,
    pub loc_edit: Option<(f64, f64, f64)>,
    pub photo_tex: HashMap<String, egui::TextureHandle>,
    pub radar_view: Option<(f64, f64)>,
    pub carrier_filter: usize,
    pub auto_id: bool,
    pub map_cache: crate::map::ShapeCache,
    pub t0: Instant,
    pub tools: Vec<(String, String, Option<PathBuf>, &'static str)>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, cfg: Config) -> Self {
        apply(&cc.egui_ctx);
        let tools = check_tools(&cfg);
        for (name, _, p, hint) in &tools {
            match p {
                Some(p) => crate::okay!("init", "tool {name}: {}", p.display()),
                None => crate::warn!("init", "tool {name} missing — {hint}"),
            }
        }
        if cfg.simulate {
            crate::warn!("init", "SIMULATION MODE — toggle off in SETTINGS to use the real RTL-SDR");
        }
        let gain_auto = cfg.gain_db.is_none();
        let gain_val = cfg.gain_db.unwrap_or(40.2);
        let mut wx_images = crate::modes::weather::find_pngs(&cfg.data_dir.join("meteor"));
        wx_images.truncate(200);
        let engine = Engine::new(cfg.clone());
        let map_tiles = crate::map::MapTiles::new(cfg.subdir("tiles"), cfg.map_tilejson.clone());
        let lookups = crate::modes::adsb_info::Lookups::new(cfg.subdir("adsbdb"));
        let acdb = crate::modes::acdb::DbHandle::start(cfg.data_dir.clone());
        engine.shared.lock().weather.images = wx_images;
        crate::okay!("init", "wave-scanner ready — pick a mode on the left, then press START");
        Self {
            engine,
            page: Page::Spectrum,
            spec: SpecForm { center_mhz: 98.0, rate: 2_048_000, fft: 2048, db_min: -80.0, db_max: -10.0, cursor: None, listen: crate::modes::Listen::Auto, volume: 0.7 },
            sweep: SweepForm { start_mhz: 88.0, end_mhz: 108.0, bin_khz: 10.0, interval: 0.0 },
            wx: WxForm { sel_pass: None, sat: 0, freq_idx: 0, baud80: false, oqpsk: true, record: true, auto_decode: true, apt_in: String::new(), satdump_in: String::new(), selected_img: None },
            radio: RadioForm { voice_only: false, freq_mhz: 98.0, demod: Demod::Wfm, squelch: -45.0, volume: 0.6, step_khz: 100.0, scan_start: 118.0, scan_end: 137.0, scan_step_khz: 25.0 },
            ism: IsmForm { freq_mhz: 433.92 },
            data: DataForm { sel_hunt: None, sel_entity: None, band: (430e6, 440e6), proto: crate::modes::data::Proto::Acars, custom_mhz: 438.5, selected: None, filter: String::new() },
            docs_filter: String::new(),
            disc: DiscForm { tab: 0, range: (24.0, 1766.0), dwell_ms: 250, thr: 12.0, filter: String::new(), fav_only: false, sort: 0, sel: None, confirm_refresh: false, note_edit: String::new() },
            tv: TvForm { big: false, bands: vec![], peaks: vec![], full: false, ch: 30, sel: None, tex: None, seq: 0, volume: 0.8 },
            logs: LogForm { filter: String::new(), min_level: 0, autoscroll: true },
            cfg_edit: cfg,
            gain_auto,
            gain_val,
            wf_tex: None,
            wf_rev: 0,
            sweep_tex: None,
            sweep_rev: 0,
            img_tex: HashMap::new(),
            selected_plane: None,
            map_tiles,
            lookups,
            acdb,
            loc_edit: None,
            photo_tex: HashMap::new(),
            radar_view: None,
            carrier_filter: 0,
            auto_id: false,
            map_cache: Default::default(),
            t0: Instant::now(),
            tools,
        }
    }

    /// CLI helper: open a page by name and optionally start its mode with the form defaults.
    pub fn open(&mut self, page: Option<&str>, start: bool) {
        let Some(name) = page else { return };
        self.page = match name.to_lowercase().as_str() {
            "spectrum" => Page::Spectrum,
            "sweep" => Page::Sweep,
            "adsb" | "ads-b" | "sky" => Page::Adsb,
            "meteor" | "weather" | "sat" => Page::Weather,
            "radio" => Page::Radio,
            "ism" | "433" => Page::Ism,
            "data" | "digital" => Page::Data,
            "tv" | "dvb" | "dvbt" => Page::Tv,
            "logs" => Page::Logs,
            "settings" => Page::Settings,
            "docs" | "help" => Page::Docs,
            other => { crate::warn!("init", "unknown page {other}"); return; }
        };
        if !start { return; }
        use crate::modes::*;
        let p = match self.page {
            Page::Spectrum => StartParams::Spectrum(spectrum::Params { center_hz: self.spec.center_mhz * 1e6, rate: self.spec.rate, fft: self.spec.fft, inspect: None, auto_id: self.auto_id, listen: self.spec.listen, volume: self.spec.volume }),
            Page::Sweep => StartParams::Sweep(sweep::Params { start_hz: self.sweep.start_mhz * 1e6, end_hz: self.sweep.end_mhz * 1e6, bin_hz: self.sweep.bin_khz * 1e3, interval_s: self.sweep.interval }),
            Page::Adsb => StartParams::Adsb,
            Page::Weather => StartParams::Weather(weather::Params { sat_index: self.wx.sat, freq_hz: crate::orbit::SATS[self.wx.sat].freqs_mhz[0] * 1e6, baud: 72_000, oqpsk: self.wx.oqpsk, record: false, auto_decode: false, until: None }),
            Page::Radio => StartParams::Radio(radio::Params { freq_hz: self.radio.freq_mhz * 1e6, demod: self.radio.demod, squelch_db: self.radio.squelch, volume: self.radio.volume, scan: None }),
            Page::Ism => StartParams::Ism(ism::Params { freq_hz: self.ism.freq_mhz * 1e6 }),
            Page::Data => StartParams::Data(data::Params { proto: self.data.proto, custom_hz: self.data.custom_mhz * 1e6, band: self.data.band }),
            Page::Tv => StartParams::Tv(tv::Params { action: tv::Action::Scan { from: 21, to: 48 } }),
            _ => return,
        };
        self.start(p);
    }

    pub fn start(&mut self, p: StartParams) {
        self.engine.start(p);
    }

    fn nav(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.label(RichText::new(" MODES").color(GREEN_DIM).size(11.0));
        let active = self.engine.active_kind();
        for (i, (page, code, name, sub)) in Page::NAV.iter().enumerate() {
            if i == 8 {
                ui.add_space(8.0);
                ui.label(RichText::new(" SYSTEM").color(GREEN_DIM).size(11.0));
            }
            let selected = self.page == *page;
            let is_active = page.mode().is_some() && page.mode() == active;
            let blink = (self.t0.elapsed().as_secs_f32() * 2.0) as u32 % 2 == 0;
            let marker = if is_active { if blink { "●" } else { "○" } } else if selected { "▸" } else { " " };
            let col = if selected { BG } else if is_active { AMBER } else { GREEN };
            let fill = if selected { GREEN } else { Color32::TRANSPARENT };
            let txt = RichText::new(format!("{marker} {code} {name:<12}")).color(col).size(13.5);
            let resp = ui.add_sized(Vec2::new(ui.available_width(), 26.0), egui::Button::new(txt).fill(fill).stroke(egui::Stroke::new(1.0, if selected { GREEN } else { GREEN_DARK })));
            let resp = resp.on_hover_text(format!("{sub}  [F{}]", i + 1));
            if resp.clicked() {
                self.page = *page;
            }
            ui.label(RichText::new(format!("      {sub}")).color(if selected { GREEN_DIM } else { GREEN_DARK }).size(10.0));
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(6.0);
            let src = if self.engine.cfg.simulate { RichText::new(" SRC: SIMULATOR").color(MAGENTA) } else { RichText::new(" SRC: RTL-SDR").color(GREEN_DIM) };
            ui.label(src.size(11.0));
            ui.label(RichText::new(format!(" QTH {:.3} {:.3}", self.engine.cfg.station_lat, self.engine.cfg.station_lon)).color(GREEN_DARK).size(10.5));
            ui.label(RichText::new(" 1 antenna = 1 mode").color(GREEN_DARK).size(10.5));
        });
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let t = self.t0.elapsed().as_secs_f32();
            let glitch = ["▓▒░", "▒░▓", "░▓▒"][(t * 3.0) as usize % 3];
            ui.label(RichText::new(format!("{glitch} WAVE//SCANNER")).color(GREEN).size(18.0).strong());
            ui.label(RichText::new("v0.1  rtl-sdr multi-mode receiver").color(GREEN_DIM).size(11.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let now = chrono::Utc::now();
                ui.label(RichText::new(super::time::hms(&now)).color(CYAN).size(15.0)).on_hover_text(super::time::utc_tip(&now));
                if self.engine.cfg.simulate {
                    ui.add_space(8.0);
                    ui.label(RichText::new(" SIM ").color(BG).background_color(MAGENTA).strong());
                    ui.add_space(8.0);
                }
                if let Some(e) = self.engine.shared.lock().last_error.clone() {
                    ui.label(RichText::new(format!("[!] {}", truncate(&e, 70))).color(RED)).on_hover_text(e);
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let (active, row) = {
            let s = self.engine.shared.lock();
            (s.active.clone(), s.spectrum.row.clone())
        };
        ui.horizontal_centered(|ui| {
            match &active {
                Some(a) => {
                    let blink = (self.t0.elapsed().as_secs_f32() * 2.0) as u32 % 2 == 0;
                    ui.label(RichText::new(format!(" {} {} ", if blink { "●" } else { "○" }, a.kind.name())).color(BG).background_color(AMBER).strong());
                    let up = a.started.elapsed().as_secs();
                    ui.label(RichText::new(format!("RUN {:02}:{:02}:{:02}", up / 3600, up / 60 % 60, up % 60)).color(GREEN));
                    ui.label(RichText::new("│").color(GREEN_DARK));
                    ui.label(RichText::new(widgets::fmt_freq(a.center_hz)).color(CYAN));
                    let rate = if a.kind == ModeKind::Sweep || (a.kind == ModeKind::Tv && a.sample_rate > 9e6) { format!("span {:.1} MHz", a.sample_rate / 1e6) } else { format!("{:.3} Msps", a.sample_rate / 1e6) };
                    ui.label(RichText::new(rate).color(GREEN_DIM));
                    ui.label(RichText::new(&a.detail).color(GREEN_DIM));
                }
                None => {
                    if self.engine.active_kind().is_some() {
                        ui.label(RichText::new(" ◌ STARTING… ").color(BG).background_color(GREEN_DIM));
                    } else {
                        ui.label(RichText::new(" ○ IDLE ").color(GREEN).background_color(GREEN_DARK));
                        ui.label(RichText::new("dongle free").color(GREEN_DIM));
                    }
                }
            }
            ui.label(RichText::new("│").color(GREEN_DARK));
            let sp = widgets::sparkline(ui, &row, Vec2::new(240.0, 22.0)).on_hover_text("live spectrum of the active mode — click to open it");
            if sp.clicked() {
                if let Some(k) = self.engine.active_kind() { self.page = Page::of(k); }
            }
            ui.label(RichText::new("│").color(GREEN_DARK));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(k) = self.engine.active_kind() {
                    if ui.add(egui::Button::new(RichText::new("⇢ GO TO ACTIVE").color(BG).strong()).fill(GREEN)).clicked() {
                        self.page = Page::of(k);
                    }
                    if ui.add(egui::Button::new(RichText::new("■").color(BG)).fill(RED)).on_hover_text("stop active mode").clicked() {
                        if k == ModeKind::Weather { self.engine.armed = None; }
                        self.engine.stop();
                    }
                }
                if let Some(l) = crate::log::last() {
                    let col = level_color(l.level);
                    let w = ui.available_width();
                    let max = ((w / 7.5) as usize).saturating_sub(12);
                    let resp = ui.add(egui::Label::new(RichText::new(truncate(&format!("{} {}: {}", l.time, l.source, l.msg), max)).color(col)).sense(egui::Sense::click()));
                    if resp.on_hover_text("open LOGS").clicked() { self.page = Page::Logs; }
                }
            });
        });
    }

    fn update_textures(&mut self, ctx: &egui::Context) {
        let s = self.engine.shared.lock();
        if s.spectrum.rev != self.wf_rev {
            self.wf_rev = s.spectrum.rev;
            if s.spectrum.waterfall.is_empty() {
                self.wf_tex = None;
            } else {
                let w = s.spectrum.waterfall.front().map(|r| r.len()).unwrap_or(1).min(1024);
                let img = widgets::waterfall_image(&s.spectrum.waterfall, w, self.spec.db_min, self.spec.db_max);
                match &mut self.wf_tex {
                    Some(t) if t.size() == img.size => t.set(img, egui::TextureOptions::LINEAR),
                    _ => self.wf_tex = Some(ctx.load_texture("wf", img, egui::TextureOptions::LINEAR)),
                }
            }
        }
        if s.sweep.rev != self.sweep_rev {
            self.sweep_rev = s.sweep.rev;
            if !s.sweep.waterfall.is_empty() {
                let lo = crate::dsp::noise_floor(&s.sweep.bins) - 5.0;
                let img = widgets::waterfall_image(&s.sweep.waterfall, 1024, lo, lo + 45.0);
                match &mut self.sweep_tex {
                    Some(t) if t.size() == img.size => t.set(img, egui::TextureOptions::LINEAR),
                    _ => self.sweep_tex = Some(ctx.load_texture("swf", img, egui::TextureOptions::LINEAR)),
                }
            }
        }
    }

    fn hotkeys(&mut self, ctx: &egui::Context) {
        let keys = [Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10];
        ctx.input(|i| {
            for (k, (p, ..)) in keys.iter().zip(Page::NAV.iter()) {
                if i.key_pressed(*k) { self.page = *p; }
            }
        });
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let dir = self.engine.cfg_data_dir();
        self.engine.shared.lock().discoveries.save(&dir);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.engine.tick();
        self.hotkeys(&ctx);
        self.update_textures(&ctx);
        egui::Panel::top("hdr")
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(10, 6)).stroke(egui::Stroke::new(1.0, GREEN_DARK)))
            .show(ui, |ui| self.header(ui));
        egui::Panel::bottom("status")
            .exact_size(36.0)
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(8, 4)).stroke(egui::Stroke::new(1.0, GREEN_DIM)))
            .show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("nav")
            .exact_size(220.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(8, 4)).stroke(egui::Stroke::new(1.0, GREEN_DARK)))
            .show(ui, |ui| self.nav(ui));
        let central = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(PANEL).inner_margin(12.0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.page {
                    Page::Spectrum => super::pages::spectrum(self, ui),
                    Page::Sweep => super::pages::sweep(self, ui),
                    Page::Adsb => super::pages::adsb(self, ui),
                    Page::Weather => super::pages::weather(self, ui),
                    Page::Radio => super::pages::radio(self, ui),
                    Page::Ism => super::pages::ism(self, ui),
                    Page::Data => super::pages::data(self, ui),
                    Page::Tv => super::pages::tv(self, ui),
                    Page::Logs => super::pages::logs(self, ui),
                    Page::Settings => super::pages::settings(self, ui),
                    Page::Docs => super::pages::docs(self, ui),
                });
            });
        if self.engine.cfg.scanlines && !(self.page == Page::Tv && self.engine.shared.lock().tv.viewing.is_some()) {
            let r = central.response.rect;
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("scanlines")));
            let mut y = r.top();
            while y < r.bottom() {
                p.line_segment([egui::pos2(r.left(), y), egui::pos2(r.right(), y)], egui::Stroke::new(1.0, Color32::from_black_alpha(38)));
                y += 3.0;
            }
        }
        // a TV picture on screen needs a repaint per frame (25 fps → poll at ~60 Hz)
        let tv_on = self.page == Page::Tv && self.engine.shared.lock().tv.viewing.is_some();
        ctx.request_repaint_after(std::time::Duration::from_millis(if tv_on { 16 } else if self.engine.active_kind().is_some() { 40 } else { 250 }));
    }
}

pub fn level_color(l: crate::log::Level) -> Color32 {
    use crate::log::Level::*;
    match l {
        Debug => GREEN_DARK.gamma_multiply(1.8),
        Info => GREEN,
        Ok => CYAN,
        Warn => AMBER,
        Error => RED,
        Data => MAGENTA,
    }
}

pub fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>()) }
}

pub fn check_tools(cfg: &Config) -> Vec<(String, String, Option<PathBuf>, &'static str)> {
    vec![
        ("rtl_tcp".into(), "IQ streaming for spectrum/sweep/ADS-B/radio/meteor".into(), crate::sdr::which(&cfg.rtl_tcp_bin), "sudo pacman -S rtl-sdr"),
        ("rtl_433".into(), "ISM sensor decoding".into(), crate::sdr::which(&cfg.rtl_433_bin), "sudo pacman -S rtl_433"),
        ("mpv".into(), "plays DVB-T TV channels (optional; ffplay or VLC also work)".into(), crate::modes::tv::find_player().map(|p| p.1), "sudo pacman -S mpv"),
        ("satdump".into(), "Meteor LRPT → images".into(), crate::sdr::which(&cfg.satdump_bin), "AUR: git clone https://aur.archlinux.org/satdump.git && cd satdump && makepkg -si"),
    ]
}
