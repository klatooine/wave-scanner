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
    /// whole-range scan (DISCOVER) + band sweep panorama
    Scan,
    /// one signal, full analysis (opened from the signal list or the spectrum)
    Inspect,
    Sweep,
    Adsb,
    Weather,
    Radio,
    /// every recording: play, tag, filter; overnight scheduler
    Recordings,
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
            Page::Spectrum | Page::Inspect => ModeKind::Spectrum,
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
            ModeKind::Sweep => Page::Scan,
            ModeKind::Adsb => Page::Adsb,
            ModeKind::Weather => Page::Weather,
            ModeKind::Radio => Page::Radio,
            ModeKind::Ism => Page::Ism,
            ModeKind::Data => Page::Data,
            ModeKind::Tv => Page::Tv,
        }
    }
    /// top-bar tabs: (page, label, tooltip)
    pub const NAV: [(Page, &'static str, &'static str); 12] = [
        (Page::Spectrum, "Spectrum", "live spectrum + waterfall, click a signal to inspect it"),
        (Page::Scan, "Scan", "scan the whole range and keep everything above the noise"),
        (Page::Radio, "Radio", "listen: FM / AM / NFM, channel scanner, recordings"),
        (Page::Recordings, "Recordings", "every call and pass recorded: play, tag, filter · overnight scheduler"),
        (Page::Adsb, "ADS-B", "aircraft on 1090 MHz, with the map"),
        (Page::Weather, "Satellites", "Meteor LRPT weather images"),
        (Page::Ism, "ISM", "433 / 868 MHz sensors and remotes"),
        (Page::Data, "Data", "ACARS · AIS · APRS · POCSAG · DMR"),
        (Page::Tv, "TV", "DVB-T digital TV"),
        (Page::Logs, "Logs", "event console"),
        (Page::Settings, "Settings", "device, station, storage"),
        (Page::Docs, "Help", "radio 101 and how this app works"),
    ];
    /// The signal-list section this page filters to (None = show everything).
    pub fn section(self) -> Option<crate::ui::signals::Section> {
        use crate::ui::signals::Section;
        Some(match self {
            Page::Radio => Section::Voice,
            Page::Adsb => Section::Adsb,
            Page::Weather => Section::Satellite,
            Page::Ism => Section::Ism,
            Page::Data => Section::Data,
            Page::Tv => Section::Tv,
            _ => return None,
        })
    }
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

pub struct InspectForm { pub step_hz: f64, pub auto_centre: bool, pub tab: u8, pub hex_mode: u8, pub last_centre: Option<Instant>, pub came_from: Page }

pub struct App {
    /// boxed so the background ticker can hold on to it (see ui/tray.rs)
    pub engine: Box<Engine>,
    pub recs: crate::recordings::Index,
    pub player: crate::recordings::Player,
    pub rec_filter: crate::recordings::Filter,
    pub rec_sel: Option<String>,
    pub rec_tag_input: String,
    pub rec_limit: usize,
    pub rec_volume: f32,
    /// recordings waiting for "Move to trash?" to be confirmed
    pub rec_delete: Option<Vec<String>>,
    pub sched_until: String,
    pub acars: crate::msglog::AcarsIndex,
    pub atc: crate::modes::atc::AtcTable,
    /// the aircraft whose controller the radio was tuned to from the ADS-B page
    pub atc_for: Option<(u32, String, f64)>,
    pub signals: crate::ui::signals::ListState,
    pub insp: InspectForm,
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
    /// tray icon + engine ticks while the window gets no frames
    pub bg: Option<super::tray::Background>,
}

impl Drop for App {
    // the ticker uses the engine: stop it first
    fn drop(&mut self) { if let Some(b) = &mut self.bg { b.shutdown(); } }
}

impl App {
    /// `engine`: the one that kept running in the tray while there was no window, if any.
    pub fn new(cc: &eframe::CreationContext<'_>, cfg: Config, engine: Option<Box<Engine>>) -> Self {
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
        let mut engine = engine.unwrap_or_else(|| {
            let mut e = Box::new(Engine::new(cfg.clone()));
            e.load_arm();
            e
        });
        let map_tiles = crate::map::MapTiles::new(cfg.subdir("tiles"), cfg.map_tilejson.clone());
        let lookups = crate::modes::adsb_info::Lookups::new(cfg.subdir("adsbdb"));
        let acdb = crate::modes::acdb::DbHandle::start(cfg.data_dir.clone());
        engine.shared.lock().weather.images = wx_images;
        crate::okay!("init", "wave-scanner ready — pick a page at the top, then press Start");
        // last: from here on the engine is shared with the ticker thread
        let bg = Some(super::tray::Background::start(&mut engine, Some(cc.egui_ctx.clone()), true));
        Self {
            recs: crate::recordings::Index::new(&cfg.data_dir),
            player: Default::default(),
            rec_filter: Default::default(),
            rec_sel: None,
            rec_tag_input: String::new(),
            rec_limit: 200,
            rec_volume: 1.0,
            rec_delete: None,
            sched_until: "07:00".into(),
            acars: Default::default(),
            atc: crate::modes::atc::AtcTable::load(&cfg.data_dir),
            atc_for: None,
            engine,
            signals: Default::default(),
            insp: InspectForm { step_hz: 100.0, auto_centre: false, tab: 0, hex_mode: 0, last_centre: None, came_from: Page::Spectrum },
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
            bg,
        }
    }

    /// CLI helper: open a page by name and optionally start its mode with the form defaults.
    pub fn open(&mut self, page: Option<&str>, start: bool, freq_mhz: Option<f64>) {
        if let Some(f) = freq_mhz {
            self.spec.center_mhz = f;
            self.radio.freq_mhz = f;
            self.radio.demod = crate::ui::signals::demod_for(f * 1e6, 0.0);
        }
        if page.map(|p| p.eq_ignore_ascii_case("inspect")).unwrap_or(false) {
            let f = freq_mhz.unwrap_or(self.spec.center_mhz);
            crate::ui::signals::open_inspect(self, f * 1e6);
            return;
        }
        let Some(name) = page else { return };
        self.page = match name.to_lowercase().as_str() {
            "spectrum" => Page::Spectrum,
            "sweep" => Page::Sweep,
            "scan" | "discover" => Page::Scan,
            "adsb" | "ads-b" | "sky" => Page::Adsb,
            "meteor" | "weather" | "sat" => Page::Weather,
            "radio" => Page::Radio,
            "recordings" | "recs" | "log" => Page::Recordings,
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
        // starting something by hand takes the dongle back from the overnight scheduler
        if self.engine.sched.is_some() { self.engine.stop_schedule(); }
        self.engine.start(p);
    }

    /// Top bar: app name, page tabs, what is running, stop.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let (r, p) = ui.allocate_painter(Vec2::new(22.0, 22.0), egui::Sense::hover());
            let c = r.rect;
            let pts: Vec<egui::Pos2> = [(0.0, 0.5), (0.13, 0.5), (0.25, 0.22), (0.45, 0.78), (0.6, 0.35), (0.72, 0.5), (1.0, 0.5)]
                .iter().map(|(x, y)| egui::pos2(c.left() + x * c.width(), c.top() + y * c.height())).collect();
            p.add(egui::Shape::line(pts, egui::Stroke::new(2.0, CYAN)));
            ui.add_space(6.0);
            ui.label(RichText::new("wave-scanner").font(bold(14.0)).color(GREEN));
            ui.add_space(18.0);
            let active = self.engine.active_kind();
            for (i, (page, name, tip)) in Page::NAV.iter().enumerate() {
                let sel = self.page == *page || (self.page == Page::Inspect && *page == Page::Spectrum) || (self.page == Page::Sweep && *page == Page::Scan);
                let running = page.mode().is_some() && page.mode() == active || (*page == Page::Scan && self.engine.shared.lock().discover.is_some());
                let txt = RichText::new(*name).size(13.5).color(if sel { GREEN } else { GREEN_DIM });
                let resp = ui.add(egui::Button::new(txt).frame(false).min_size(Vec2::new(0.0, 40.0)))
                    .on_hover_text(format!("{tip}  [F{}]", i + 1));
                if sel {
                    let r = resp.rect;
                    ui.painter().line_segment([egui::pos2(r.left() + 4.0, r.bottom() - 1.0), egui::pos2(r.right() - 4.0, r.bottom() - 1.0)], egui::Stroke::new(2.0, CYAN));
                }
                if running {
                    ui.painter().circle_filled(egui::pos2(resp.rect.right() - 2.0, resp.rect.top() + 11.0), 3.0, OK);
                }
                if resp.clicked() { self.page = *page; }
                ui.add_space(8.0);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if let Some(k) = self.engine.active_kind() {
                    let b = egui::Button::new(RichText::new("■  Stop").color(RED).font(bold(13.0))).fill(Color32::TRANSPARENT).stroke(egui::Stroke::new(1.0, RED)).corner_radius(6.0);
                    if ui.add(b).on_hover_text("stop the receiver").clicked() {
                        self.engine.stop_schedule();
                        self.engine.stop();
                    }
                    let up = self.engine.shared.lock().active.as_ref().map(|a| a.started.elapsed().as_secs()).unwrap_or(0);
                    let r = ui.add(egui::Label::new(RichText::new(format!("● {} {:02}:{:02}:{:02}", widgets::sentence_case(k.name()), up / 3600, up / 60 % 60, up % 60)).font(mono(12.0)).color(OK)).sense(egui::Sense::click()));
                    if r.on_hover_text("go to it").clicked() { self.page = Page::of(k); }
                } else {
                    ui.label(RichText::new("idle · dongle free").font(mono(12.0)).color(GREEN_DIM));
                }
                if let Some(st) = self.engine.sched.as_ref().map(|s| s.status.clone()) {
                    let r = ui.add(egui::Label::new(RichText::new(" Overnight ").color(ON_ACCENT).background_color(CYAN).font(bold(11.0))).sense(egui::Sense::click()));
                    if r.on_hover_text(format!("overnight scheduler: {st}")).clicked() { self.page = Page::Recordings; }
                }
                if self.engine.cfg.simulate {
                    ui.label(RichText::new(" SIMULATOR ").color(BG).background_color(MAGENTA).font(bold(11.0)));
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let active = self.engine.shared.lock().active.clone();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            if let Some(a) = &active {
                ui.label(RichText::new(widgets::fmt_freq(a.center_hz)).font(mono(11.5)).color(GREEN_DIM));
                let rate = if a.kind == ModeKind::Sweep || (a.kind == ModeKind::Tv && a.sample_rate > 9e6) { format!("span {:.1} MHz", a.sample_rate / 1e6) } else { format!("{:.3} MS/s", a.sample_rate / 1e6) };
                ui.label(RichText::new(rate).font(mono(11.5)).color(GREEN_DIM));
                if !a.detail.is_empty() { ui.label(RichText::new(truncate(&a.detail, 60)).size(11.5).color(GREEN_DIM)); }
            }
            if let Some(e) = self.engine.shared.lock().last_error.clone() {
                ui.label(RichText::new(format!("⚠ {}", truncate(&e, 70))).size(11.5).color(RED)).on_hover_text(e);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let now = chrono::Utc::now();
                ui.label(RichText::new(super::time::hms(&now)).font(mono(11.5)).color(GREEN_DIM)).on_hover_text(super::time::utc_tip(&now));
                if let Some(l) = crate::log::last() {
                    let w = ui.available_width();
                    let max = ((w / 6.5) as usize).saturating_sub(12);
                    let resp = ui.add(egui::Label::new(RichText::new(truncate(&format!("{} {}: {}", l.time, l.source, l.msg), max)).size(11.5).color(level_color(l.level))).sense(egui::Sense::click()));
                    if resp.on_hover_text("open Logs").clicked() { self.page = Page::Logs; }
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
        let keys = [Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12];
        ctx.input(|i| {
            for (k, (p, ..)) in keys.iter().zip(Page::NAV.iter()) {
                if i.key_pressed(*k) { self.page = *p; }
            }
        });
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(b) = &mut self.bg { b.shutdown(); }
        let tray = self.bg.as_ref().is_some_and(|b| b.tray_ok());
        let dir = self.engine.cfg.store_dir();
        if tray && !super::tray::quit_requested() && self.engine.busy_in_background() {
            // closed, not quit: keep recording in the tray (main picks the engine up)
            self.engine.shared.lock().discoveries.save(&dir);
            crate::okay!("tray", "window closed — still running in the tray (Quit from the tray icon's menu)");
            let placeholder = Box::new(Engine::placeholder(self.engine.cfg.clone()));
            *super::tray::HANDOFF.lock() = Some(std::mem::replace(&mut self.engine, placeholder));
            return;
        }
        self.engine.shared.lock().discoveries.save(&dir);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // the background ticker touches the engine only while it holds this
        let lock = self.bg.as_ref().map(|b| b.frame_lock.clone());
        let _frame = lock.as_ref().map(|l| l.lock());
        self.engine.tick();
        if let Some(b) = &self.bg { *b.ui_tick.lock() = Instant::now(); }
        self.hotkeys(&ctx);
        self.update_textures(&ctx);
        egui::Panel::top("hdr")
            .exact_size(48.0)
            .frame(egui::Frame::new().fill(Color32::from_rgb(14, 17, 23)).inner_margin(egui::Margin::symmetric(16, 0)).stroke(egui::Stroke::new(1.0, GRID)))
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status")
            .exact_size(26.0)
            .frame(egui::Frame::new().fill(Color32::from_rgb(14, 17, 23)).inner_margin(egui::Margin::symmetric(16, 2)).stroke(egui::Stroke::new(1.0, GRID)))
            .show(ui, |ui| self.status_bar(ui));
        // the signal list is always there (except on the full-width help page)
        if self.page != Page::Docs {
            egui::Panel::right("signals")
                .default_size(360.0)
                .size_range(300.0..=520.0)
                .resizable(true)
                .frame(egui::Frame::new().fill(Color32::from_rgb(14, 17, 23)).inner_margin(egui::Margin::symmetric(14, 12)).stroke(egui::Stroke::new(1.0, GRID)))
                .show(ui, |ui| super::signals::panel(self, ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(20, 14)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.page {
                    Page::Spectrum => super::pages::spectrum(self, ui),
                    Page::Scan => super::pages::scan(self, ui),
                    Page::Inspect => super::pages::inspect(self, ui),
                    Page::Sweep => super::pages::sweep(self, ui),
                    Page::Adsb => super::pages::adsb(self, ui),
                    Page::Weather => super::pages::weather(self, ui),
                    Page::Radio => super::pages::radio(self, ui),
                    Page::Recordings => super::pages::recordings(self, ui),
                    Page::Ism => super::pages::ism(self, ui),
                    Page::Data => super::pages::data(self, ui),
                    Page::Tv => super::pages::tv(self, ui),
                    Page::Logs => super::pages::logs(self, ui),
                    Page::Settings => super::pages::settings(self, ui),
                    Page::Docs => super::pages::docs(self, ui),
                });
            });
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
