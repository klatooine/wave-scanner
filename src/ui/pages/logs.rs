use super::*;

pub fn logs(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "09", "EVENT CONSOLE", "everything the receivers, decoders and external tools report");
    ui.horizontal(|ui| {
        ui.label(RichText::new("FILTER").color(GREEN_DIM));
        ui.add(egui::TextEdit::singleline(&mut app.logs.filter).hint_text("grep…").desired_width(220.0));
        let levels = ["ALL", "INFO+", "WARN+", "DATA only"];
        egui::ComboBox::from_id_salt("lvl").selected_text(levels[app.logs.min_level]).show_ui(ui, |ui| {
            for (i, l) in levels.iter().enumerate() { ui.selectable_value(&mut app.logs.min_level, i, *l); }
        });
        ui.checkbox(&mut app.logs.autoscroll, "follow");
        if ui.button("clear").clicked() { crate::log::clear(); }
        if ui.button("copy all").on_hover_text("copy the whole log to the clipboard").clicked() {
            let txt: String = crate::log::snapshot().iter().map(|e| format!("{} {} {:<8} {}\n", e.time, e.level.tag(), e.source, e.msg)).collect();
            ui.ctx().copy_text(txt);
            crate::okay!("logs", "log copied to clipboard");
        }
        if ui.button("export").clicked() {
            let p = app.engine.cfg.subdir("logs").join(format!("log_{}.txt", chrono::Local::now().format("%Y%m%d_%H%M%S")));
            let txt: String = crate::log::snapshot().iter().map(|e| format!("{} {} {:<8} {}\n", e.time, e.level.tag(), e.source, e.msg)).collect();
            match std::fs::write(&p, txt) { Ok(_) => crate::okay!("logs", "exported to {}", p.display()), Err(e) => crate::error!("logs", "{e}") }
        }
    });
    use crate::log::Level;
    let entries = crate::log::snapshot();
    let f = app.logs.filter.to_lowercase();
    let shown: Vec<_> = entries.iter().filter(|e| {
        let lv = match app.logs.min_level {
            1 => e.level != Level::Debug,
            2 => matches!(e.level, Level::Warn | Level::Error),
            3 => e.level == Level::Data,
            _ => true,
        };
        lv && (f.is_empty() || e.msg.to_lowercase().contains(&f) || e.source.to_lowercase().contains(&f))
    }).collect();
    widgets::panel_frame().fill(BG).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("logscroll").max_height(ui.available_height() - 10.0).stick_to_bottom(app.logs.autoscroll).auto_shrink([false, false]).show_rows(ui, 16.0, shown.len(), |ui, range| {
            for e in &shown[range] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&e.time).color(GREEN_DIM).size(11.5));
                    ui.label(RichText::new(e.level.tag()).color(BG).background_color(level_color(e.level)).size(11.5));
                    ui.label(RichText::new(format!("{:<8}", e.source)).color(CYAN).size(11.5));
                    ui.label(RichText::new(&e.msg).color(level_color(e.level)).size(11.5));
                });
            }
        });
    });
}

// ------------------------------------------------------------------ SETTINGS
