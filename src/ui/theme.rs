//! Phosphor-terminal look.
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};

pub const BG: Color32 = Color32::from_rgb(4, 9, 6);
pub const PANEL: Color32 = Color32::from_rgb(7, 15, 10);
pub const PANEL2: Color32 = Color32::from_rgb(10, 22, 14);
pub const GRID: Color32 = Color32::from_rgb(16, 48, 26);
pub const GREEN: Color32 = Color32::from_rgb(57, 255, 110);
pub const GREEN_DIM: Color32 = Color32::from_rgb(30, 140, 64);
pub const GREEN_DARK: Color32 = Color32::from_rgb(14, 60, 30);
pub const CYAN: Color32 = Color32::from_rgb(0, 229, 255);
pub const AMBER: Color32 = Color32::from_rgb(255, 176, 0);
pub const RED: Color32 = Color32::from_rgb(255, 51, 85);
pub const MAGENTA: Color32 = Color32::from_rgb(255, 0, 170);
pub const WHITE: Color32 = Color32::from_rgb(210, 255, 220);

pub fn apply(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        use TextStyle::*;
        let mono = |size: f32| FontId::new(size, FontFamily::Monospace);
        s.text_styles = [
            (Heading, mono(20.0)),
            (Body, mono(13.0)),
            (Monospace, mono(13.0)),
            (Button, mono(13.0)),
            (Small, mono(10.5)),
        ]
        .into();
        let v = &mut s.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(GREEN);
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = BG;
        v.faint_bg_color = PANEL2;
        v.code_bg_color = BG;
        v.hyperlink_color = CYAN;
        v.warn_fg_color = AMBER;
        v.error_fg_color = RED;
        v.window_stroke = Stroke::new(1.0, GREEN_DIM);
        v.window_corner_radius = CornerRadius::ZERO;
        v.menu_corner_radius = CornerRadius::ZERO;
        v.selection.bg_fill = GREEN_DARK;
        v.selection.stroke = Stroke::new(1.0, GREEN);
        v.striped = true;
        v.slider_trailing_fill = true;
        let w = &mut v.widgets;
        for (wv, bg, stroke, fg) in [
            (&mut w.noninteractive, PANEL, GRID, GREEN_DIM),
            (&mut w.inactive, PANEL2, GREEN_DARK, GREEN),
            (&mut w.hovered, GREEN_DARK, GREEN_DIM, WHITE),
            (&mut w.active, GREEN_DIM, GREEN, BG),
            (&mut w.open, GREEN_DARK, GREEN, GREEN),
        ] {
            wv.bg_fill = bg;
            wv.weak_bg_fill = bg;
            wv.bg_stroke = Stroke::new(1.0, stroke);
            wv.fg_stroke = Stroke::new(1.0, fg);
            wv.corner_radius = CornerRadius::ZERO;
            wv.expansion = 0.0;
        }
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.interaction.selectable_labels = true; // drag-select any text, Ctrl+C to copy
        s.spacing.button_padding = egui::vec2(8.0, 3.0);
    });
}
