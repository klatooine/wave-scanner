//! "Instrument" look: neutral dark surfaces, one cyan accent, amber for audio / activity.
//! Inter for the interface, JetBrains Mono for numbers (both bundled, SIL OFL — see assets/fonts).
//!
//! The old phosphor constant names are kept (GREEN = primary text, GREEN_DIM = muted text,
//! GREEN_DARK = borders…) so every page picks up the new palette without touching each call site.
use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};
use std::sync::Arc;

/// window background
pub const BG: Color32 = Color32::from_rgb(11, 13, 18);
/// page background
pub const PANEL: Color32 = Color32::from_rgb(14, 17, 23);
/// cards / raised surfaces
pub const PANEL2: Color32 = Color32::from_rgb(18, 21, 28);
pub const GRID: Color32 = Color32::from_rgb(26, 31, 42);
/// primary text
pub const GREEN: Color32 = Color32::from_rgb(230, 233, 239);
/// secondary text
pub const GREEN_DIM: Color32 = Color32::from_rgb(139, 147, 163);
/// borders, inactive fills
pub const GREEN_DARK: Color32 = Color32::from_rgb(42, 49, 64);
pub const CYAN: Color32 = Color32::from_rgb(79, 209, 232);
pub const AMBER: Color32 = Color32::from_rgb(242, 178, 76);
pub const RED: Color32 = Color32::from_rgb(255, 133, 137);
pub const MAGENTA: Color32 = Color32::from_rgb(180, 156, 247);
pub const WHITE: Color32 = Color32::from_rgb(250, 251, 253);
/// "on air" / OK
pub const OK: Color32 = Color32::from_rgb(61, 220, 151);
/// selected row / accent wash
pub const ACCENT_BG: Color32 = Color32::from_rgb(18, 38, 48);
pub const ACCENT_LINE: Color32 = Color32::from_rgb(44, 110, 128);

/// text on a cyan (primary) button
pub const ON_ACCENT: Color32 = Color32::from_rgb(6, 34, 42);
/// background of a destructive / stop button
pub const DANGER_BG: Color32 = Color32::from_rgb(42, 20, 22);

pub const TEXT: Color32 = GREEN;
pub const MUTED: Color32 = GREEN_DIM;
pub const BORDER: Color32 = GREEN_DARK;

pub fn mono(size: f32) -> FontId { FontId::new(size, FontFamily::Monospace) }
pub fn sans(size: f32) -> FontId { FontId::new(size, FontFamily::Proportional) }
/// semibold Inter
pub fn bold(size: f32) -> FontId { FontId::new(size, FontFamily::Name("bold".into())) }

fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    f.font_data.insert("inter".into(), Arc::new(FontData::from_static(include_bytes!("../../assets/fonts/Inter-Regular.ttf"))));
    f.font_data.insert("inter-semibold".into(), Arc::new(FontData::from_static(include_bytes!("../../assets/fonts/Inter-SemiBold.ttf"))));
    f.font_data.insert("jbmono".into(), Arc::new(FontData::from_static(include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf"))));
    // keep egui's defaults behind ours as fallbacks (symbols, emoji)
    f.families.entry(FontFamily::Proportional).or_default().insert(0, "inter".into());
    f.families.entry(FontFamily::Monospace).or_default().insert(0, "jbmono".into());
    let mut b = vec!["inter-semibold".to_string()];
    b.extend(f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    f.families.insert(FontFamily::Name("bold".into()), b);
    f
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.all_styles_mut(|s| {
        use TextStyle::*;
        s.text_styles = [
            (Heading, bold(19.0)),
            (Body, sans(13.5)),
            (Monospace, mono(13.0)),
            (Button, sans(13.5)),
            (Small, sans(11.0)),
        ]
        .into();
        let v = &mut s.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(GREEN);
        v.panel_fill = PANEL;
        v.window_fill = PANEL2;
        v.extreme_bg_color = BG;
        v.faint_bg_color = PANEL2;
        v.code_bg_color = BG;
        v.hyperlink_color = CYAN;
        v.warn_fg_color = AMBER;
        v.error_fg_color = RED;
        v.window_stroke = Stroke::new(1.0, GREEN_DARK);
        v.window_corner_radius = CornerRadius::same(8);
        v.menu_corner_radius = CornerRadius::same(6);
        v.selection.bg_fill = Color32::from_rgb(36, 50, 74);
        v.selection.stroke = Stroke::new(1.0, CYAN);
        v.striped = true;
        v.slider_trailing_fill = true;
        let w = &mut v.widgets;
        for (wv, bg, stroke, fg) in [
            (&mut w.noninteractive, PANEL, GRID, GREEN_DIM),
            (&mut w.inactive, PANEL2, GREEN_DARK, GREEN),
            (&mut w.hovered, Color32::from_rgb(28, 34, 46), Color32::from_rgb(64, 74, 94), WHITE),
            (&mut w.active, Color32::from_rgb(36, 50, 74), CYAN, WHITE),
            (&mut w.open, Color32::from_rgb(28, 34, 46), GREEN_DARK, GREEN),
        ] {
            wv.bg_fill = bg;
            wv.weak_bg_fill = bg;
            wv.bg_stroke = Stroke::new(1.0, stroke);
            wv.fg_stroke = Stroke::new(1.0, fg);
            wv.corner_radius = CornerRadius::same(6);
            wv.expansion = 0.0;
        }
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.interact_size.y = 26.0;
        s.interaction.selectable_labels = true; // drag-select any text, Ctrl+C to copy
    });
}
