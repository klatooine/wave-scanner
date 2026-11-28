use super::*;

pub(crate) const DOCS: &str = include_str!("../docs.md");

pub fn docs(app: &mut App, ui: &mut egui::Ui) {
    widgets::header(ui, "11", "DOCS", "radio 101 and how everything in wave-scanner works");
    ui.horizontal(|ui| {
        ui.label(RichText::new("SEARCH").color(GREEN_DIM));
        ui.add(egui::TextEdit::singleline(&mut app.docs_filter).hint_text("e.g. squelch, doppler, CNR…").desired_width(260.0));
        if !app.docs_filter.is_empty() && ui.small_button("clear").clicked() { app.docs_filter.clear(); }
    });
    ui.add_space(4.0);
    let filter = app.docs_filter.to_lowercase();
    // split into chapters at "# "
    let mut chapters: Vec<(&str, Vec<&str>)> = vec![];
    for line in DOCS.lines() {
        if let Some(t) = line.strip_prefix("# ") { chapters.push((t, vec![])); }
        else if let Some(c) = chapters.last_mut() { c.1.push(line); }
    }
    let wrap = ui.available_width().min(1000.0);
    for (i, (title, lines)) in chapters.iter().enumerate() {
        let hit = filter.is_empty() || title.to_lowercase().contains(&filter) || lines.iter().any(|l| l.to_lowercase().contains(&filter));
        if !hit { continue; }
        let open = if filter.is_empty() { None } else { Some(true) };
        egui::CollapsingHeader::new(RichText::new(*title).color(AMBER).size(16.0).strong())
            .id_salt(("doc", i))
            .default_open(i == 0)
            .open(open)
            .show(ui, |ui| {
                ui.set_max_width(wrap);
                let mut fence: Option<(&str, String)> = None;
                for l in lines {
                    // ```mermaid / ```bandmap blocks are drawn natively (see ui::diagram)
                    if let Some((kind, src)) = fence.as_mut() {
                        if l.trim() == "```" {
                            if *kind == "bandmap" { crate::ui::diagram::bandmap(ui, src); } else { crate::ui::diagram::mermaid(ui, src); }
                            fence = None;
                        } else { src.push_str(l); src.push('\n'); }
                        continue;
                    }
                    if let Some(k) = l.trim().strip_prefix("```") {
                        fence = Some((if k.trim() == "bandmap" { "bandmap" } else { "mermaid" }, String::new()));
                        continue;
                    }
                    let matched = !filter.is_empty() && l.to_lowercase().contains(&filter);
                    if let Some(h) = l.strip_prefix("## ") {
                        ui.add_space(6.0);
                        ui.label(RichText::new(h).color(CYAN).size(14.0).strong());
                    } else if let Some(b) = l.strip_prefix("- ") {
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new(" ▸").color(GREEN_DIM));
                            ui.add(egui::Label::new(RichText::new(b).color(if matched { AMBER } else { WHITE })).wrap());
                        });
                    } else if l.trim().is_empty() {
                        ui.add_space(4.0);
                    } else {
                        ui.add(egui::Label::new(RichText::new(*l).color(if matched { AMBER } else { WHITE })).wrap());
                    }
                }
                ui.add_space(6.0);
            });
    }
}

// ------------------------------------------------------------------ clickable frequencies
