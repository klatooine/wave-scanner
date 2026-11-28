use super::*;

/// Scan: "Find signals" walks the whole range and saves everything above the SNR threshold
/// into the Signals list; "Panorama" is the band sweep.
pub fn scan(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "", "Scan", "find what is on the air — everything above the threshold lands in Signals on the right");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, name) in ["Find signals", "Panorama"].iter().enumerate() {
            if seg(ui, app.disc.tab == i as u8, name).clicked() { app.disc.tab = i as u8; }
        }
    });
    ui.add_space(10.0);
    if app.disc.tab == 0 {
        discover_page(app, ui);
        ui.add_space(8.0);
        let n = app.engine.shared.lock().discoveries.items.len();
        note(ui, &format!("{n} signals saved. Use the list on the right to filter, star and jump to them; ↗ opens a signal in Inspect."));
    } else {
        sweep(app, ui);
    }
}
