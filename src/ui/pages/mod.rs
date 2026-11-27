//! Per-mode pages. Navigating here never changes the active mode — only START/STOP does.
mod adsb;
mod data;
mod docs;
mod ism;
mod logs;
mod radio;
mod settings;
mod spectrum;
mod sweep;
mod tv;
mod weather;
pub use adsb::*;
pub use data::*;
pub use docs::*;
pub use ism::*;
pub use logs::*;
pub use radio::*;
pub use settings::*;
pub use spectrum::*;
pub use sweep::*;
pub use tv::*;
pub use weather::*;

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

fn kvg(ui: &mut egui::Ui, k: &str, v: String) {
    ui.label(RichText::new(k).color(GREEN_DIM).size(11.5));
    ui.label(RichText::new(v).color(WHITE).size(11.5));
}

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
