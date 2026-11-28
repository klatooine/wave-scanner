//! Native rendering of the help page's diagrams. The sources are Mermaid flowcharts fenced as
//! ```` ```mermaid ```` in `docs.md`, so the same file renders on GitHub / any Markdown viewer,
//! and here they are parsed and laid out (layered, left→right or top→down) and drawn with the
//! app's theme — no browser, no JavaScript, no image files to keep in sync.
//!
//! Supported Mermaid subset: `flowchart`/`graph` with LR/RL/TD/TB/BT, nodes `A[box]`, `A(round)`,
//! `A([stadium])`, `A{decision}`, `A[(database)]`, `A((circle))`, `A>flag]`, edges `-->`, `---`,
//! `-.->`, `==>`, labels `-->|text|` and `-- text -->`, chains `A --> B --> C`, `A & B --> C`,
//! `subgraph id [title] … end`, `%%` comments, `<br>` line breaks; `classDef`/`class`/`style`/
//! `click`/`linkStyle` lines are ignored. ```` ```bandmap ```` draws the frequency band chart.
use super::theme::{AMBER, CYAN, GREEN, GREEN_DARK, GREEN_DIM, GRID, MAGENTA, PANEL2, RED};
use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shp { Box, Round, Stadium, Diamond, Db, Circle, Flag }

#[derive(Clone, Debug)]
pub struct Node { pub id: String, pub label: String, pub shape: Shp, pub group: Option<usize> }

#[derive(Clone, Debug)]
pub struct Edge { pub a: usize, pub b: usize, pub label: String, pub dashed: bool, pub thick: bool, pub arrow: bool }

#[derive(Clone, Debug)]
pub struct Group { pub title: String, pub parent: Option<usize> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir { LR, RL, TD, BT }

#[derive(Clone, Debug)]
pub struct Graph { pub dir: Dir, pub nodes: Vec<Node>, pub edges: Vec<Edge>, pub groups: Vec<Group> }

impl Graph {
    fn node(&mut self, id: &str, label: Option<(String, Shp)>, group: Option<usize>) -> usize {
        let i = match self.nodes.iter().position(|n| n.id == id) {
            Some(i) => i,
            None => {
                self.nodes.push(Node { id: id.into(), label: id.into(), shape: Shp::Box, group });
                self.nodes.len() - 1
            }
        };
        if let Some((l, s)) = label {
            self.nodes[i].label = l;
            self.nodes[i].shape = s;
            if self.nodes[i].group.is_none() { self.nodes[i].group = group; }
        }
        i
    }
}

fn clean(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(s);
    s.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n").replace("#quot;", "\"")
}

/// Parse one node reference at the start of `s`: returns (id, label+shape, rest).
fn node_ref(s: &str) -> Option<(String, Option<(String, Shp)>, &str)> {
    let s = s.trim_start();
    let end = s.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(s.len());
    if end == 0 { return None; }
    let id = s[..end].to_string();
    let rest = &s[end..];
    const OPEN: [(&str, &str, Shp); 9] = [
        ("([", "])", Shp::Stadium), ("[(", ")]", Shp::Db), ("((", "))", Shp::Circle), ("{{", "}}", Shp::Diamond),
        ("[", "]", Shp::Box), ("(", ")", Shp::Round), ("{", "}", Shp::Diamond), (">", "]", Shp::Flag), ("[/", "/]", Shp::Box),
    ];
    for (o, c, shp) in OPEN {
        if let Some(r) = rest.strip_prefix(o) {
            // a quoted label may contain the closing bracket
            let close = if r.trim_start().starts_with('"') {
                let q0 = r.find('"').unwrap();
                r[q0 + 1..].find('"').map(|q1| q0 + 1 + q1 + 1).and_then(|after| r[after..].find(c).map(|k| after + k))
            } else { r.find(c) };
            if let Some(k) = close {
                return Some((id, Some((clean(&r[..k]), shp)), &r[k + c.len()..]));
            }
        }
    }
    Some((id, None, rest))
}

/// Parse one edge operator at the start of `s`: (label, dashed, thick, arrow, rest).
fn edge_op(s: &str) -> Option<(String, bool, bool, bool, &str)> {
    let s = s.trim_start();
    // `-- text -->` / `== text ==>` / `-. text .->`
    for (open, ends) in [("-- ", ["-->", "---"]), ("== ", ["==>", "==="]), ("-. ", [".->", ".-"])] {
        if let Some(r) = s.strip_prefix(open) {
            for e in ends {
                if let Some(k) = r.find(e) {
                    let dashed = open.starts_with("-.");
                    return Some((clean(&r[..k]), dashed, open.starts_with('='), e.ends_with('>'), &r[k + e.len()..]));
                }
            }
        }
    }
    let ops: [(&str, bool, bool, bool); 8] = [
        ("-.->", true, false, true), ("-.-", true, false, false), ("==>", false, true, true), ("===", false, true, false),
        ("-->", false, false, true), ("---", false, false, false), ("--o", false, false, false), ("--x", false, false, false),
    ];
    for (op, dashed, thick, arrow) in ops {
        if let Some(mut r) = s.strip_prefix(op) {
            // longer arrows (`--->`, `-.-->`) are the same edge
            while let Some(x) = r.strip_prefix('-').or_else(|| r.strip_prefix('>')) { r = x; }
            let mut label = String::new();
            let t = r.trim_start();
            if let Some(t) = t.strip_prefix('|') {
                if let Some(k) = t.find('|') {
                    label = clean(&t[..k]);
                    r = &t[k + 1..];
                }
            }
            return Some((label, dashed, thick, arrow, r));
        }
    }
    None
}

/// `A & B` → node indices; returns the rest after them.
fn node_list<'a>(g: &mut Graph, mut s: &'a str, group: Option<usize>) -> Option<(Vec<usize>, &'a str)> {
    let mut v = vec![];
    loop {
        let (id, lab, rest) = node_ref(s)?;
        v.push(g.node(&id, lab, group));
        s = rest;
        match s.trim_start().strip_prefix('&') { Some(r) => s = r, None => return Some((v, s)) }
    }
}

pub fn parse(src: &str) -> Result<Graph, String> {
    let mut g = Graph { dir: Dir::TD, nodes: vec![], edges: vec![], groups: vec![] };
    let mut stack: Vec<usize> = vec![];
    let mut header = false;
    for (ln, raw) in src.lines().enumerate() {
        let line = raw.split("%%").next().unwrap_or("").trim().trim_end_matches(';');
        if line.is_empty() { continue; }
        if !header {
            let mut w = line.split_whitespace();
            match w.next() {
                Some("flowchart") | Some("graph") => {}
                other => return Err(format!("line {}: only flowcharts are supported (got {:?})", ln + 1, other.unwrap_or(""))),
            }
            g.dir = match w.next().unwrap_or("TD") { "LR" => Dir::LR, "RL" => Dir::RL, "BT" => Dir::BT, _ => Dir::TD };
            header = true;
            continue;
        }
        let first = line.split_whitespace().next().unwrap_or("");
        if ["classDef", "class", "style", "click", "linkStyle", "direction"].contains(&first) { continue; }
        if first == "subgraph" {
            let rest = line["subgraph".len()..].trim();
            let title = match (rest.find('['), rest.rfind(']')) {
                (Some(a), Some(b)) if b > a => clean(&rest[a + 1..b]),
                _ => clean(rest),
            };
            g.groups.push(Group { title, parent: stack.last().copied() });
            stack.push(g.groups.len() - 1);
            continue;
        }
        if first == "end" { stack.pop(); continue; }
        let group = stack.last().copied();
        let (mut left, mut s) = node_list(&mut g, line, group).ok_or_else(|| format!("line {}: cannot read `{line}`", ln + 1))?;
        while let Some((label, dashed, thick, arrow, rest)) = edge_op(s) {
            let (right, rest) = node_list(&mut g, rest, group).ok_or_else(|| format!("line {}: edge without a target in `{line}`", ln + 1))?;
            for &a in &left { for &b in &right { g.edges.push(Edge { a, b, label: label.clone(), dashed, thick, arrow }); } }
            left = right;
            s = rest;
        }
        if !s.trim().is_empty() { return Err(format!("line {}: unexpected `{}`", ln + 1, s.trim())); }
    }
    if !header { return Err("empty diagram".into()); }
    Ok(g)
}

// ------------------------------------------------------------------ layout

pub struct Layout {
    pub pos: Vec<Pos2>,
    pub size: Vec<Vec2>,
    pub bounds: Vec2,
}

/// Layered layout: rank = longest path from a source (back edges of cycles ignored), order within a
/// rank by the average position of the neighbours (a few down/up sweeps), then packed.
pub fn layout(g: &Graph, sizes: &[Vec2]) -> Layout {
    let n = g.nodes.len();
    // break cycles: DFS, drop edges to nodes on the stack
    let mut adj: Vec<Vec<usize>> = vec![vec![]; n];
    for e in &g.edges { if e.a != e.b { adj[e.a].push(e.b); } }
    let mut state = vec![0u8; n];
    let mut fwd: Vec<(usize, usize)> = vec![];
    fn dfs(u: usize, adj: &[Vec<usize>], st: &mut [u8], fwd: &mut Vec<(usize, usize)>) {
        st[u] = 1;
        for &v in &adj[u] {
            if st[v] == 1 { continue; }
            fwd.push((u, v));
            if st[v] == 0 { dfs(v, adj, st, fwd); }
        }
        st[u] = 2;
    }
    for u in 0..n { if state[u] == 0 { dfs(u, &adj, &mut state, &mut fwd); } }
    fwd.sort();
    fwd.dedup();
    let mut rank = vec![0usize; n];
    for _ in 0..n { for &(a, b) in &fwd { if rank[b] < rank[a] + 1 { rank[b] = rank[a] + 1; } } }
    // pull sources next to their first successor (keeps side inputs short)
    for u in 0..n {
        if fwd.iter().all(|&(_, b)| b != u) {
            if let Some(m) = fwd.iter().filter(|&&(a, _)| a == u).map(|&(_, b)| rank[b]).min() { rank[u] = m.saturating_sub(1); }
        }
    }
    let nr = rank.iter().max().map(|m| m + 1).unwrap_or(1);
    let mut layers: Vec<Vec<usize>> = vec![vec![]; nr];
    // initial order: grouped by subgraph, then source order
    let mut ord: Vec<usize> = (0..n).collect();
    ord.sort_by_key(|&i| (g.nodes[i].group.map(|x| x + 1).unwrap_or(0), i));
    for i in ord { layers[rank[i]].push(i); }
    let mut idx = vec![0f32; n];
    let reindex = |layers: &Vec<Vec<usize>>, idx: &mut Vec<f32>| for l in layers { for (k, &u) in l.iter().enumerate() { idx[u] = k as f32; } };
    reindex(&layers, &mut idx);
    for sweep in 0..6 {
        let down = sweep % 2 == 0;
        let range: Vec<usize> = if down { (1..nr).collect() } else { (0..nr.saturating_sub(1)).rev().collect() };
        for r in range {
            let mut key: Vec<(f32, usize)> = layers[r].iter().map(|&u| {
                let nb: Vec<f32> = fwd.iter().filter_map(|&(a, b)| if down && b == u { Some(idx[a]) } else if !down && a == u { Some(idx[b]) } else { None }).collect();
                (if nb.is_empty() { idx[u] } else { nb.iter().sum::<f32>() / nb.len() as f32 }, u)
            }).collect();
            // keep members of one subgraph together
            key.sort_by(|a, b| (g.nodes[a.1].group, a.0).partial_cmp(&(g.nodes[b.1].group, b.0)).unwrap());
            layers[r] = key.into_iter().map(|k| k.1).collect();
            reindex(&layers, &mut idx);
        }
    }
    let horiz = matches!(g.dir, Dir::LR | Dir::RL);
    let (gap_rank, gap_node) = (56.0f32, 22.0f32);
    // main axis = rank direction
    let main = |v: Vec2| if horiz { v.x } else { v.y };
    let cross = |v: Vec2| if horiz { v.y } else { v.x };
    let rank_w: Vec<f32> = layers.iter().map(|l| l.iter().map(|&u| main(sizes[u])).fold(0.0, f32::max)).collect();
    let layer_len: Vec<f32> = layers.iter().map(|l| l.iter().map(|&u| cross(sizes[u])).sum::<f32>() + gap_node * l.len().saturating_sub(1) as f32).collect();
    let total_cross = layer_len.iter().cloned().fold(0.0, f32::max);
    let mut pos = vec![Pos2::ZERO; n];
    let mut m = 0.0;
    for (r, l) in layers.iter().enumerate() {
        let mut c = (total_cross - layer_len[r]) / 2.0;
        for &u in l {
            let half = cross(sizes[u]) / 2.0;
            let (mm, cc) = (m + rank_w[r] / 2.0, c + half);
            pos[u] = if horiz { Pos2::new(mm, cc) } else { Pos2::new(cc, mm) };
            c += cross(sizes[u]) + gap_node;
        }
        m += rank_w[r] + gap_rank;
    }
    let total_main = (m - gap_rank).max(0.0);
    if matches!(g.dir, Dir::RL | Dir::BT) {
        for p in &mut pos { if horiz { p.x = total_main - p.x; } else { p.y = total_main - p.y; } }
    }
    let bounds = if horiz { Vec2::new(total_main, total_cross) } else { Vec2::new(total_cross, total_main) };
    Layout { pos, size: sizes.to_vec(), bounds }
}

// ------------------------------------------------------------------ drawing

// theme roles (only the long-standing theme names, so this works with any palette)
const TEXT: Color32 = GREEN;
const MUTED: Color32 = GREEN_DIM;
const OK: Color32 = GREEN;
fn sans(size: f32) -> egui::FontId { egui::FontId::proportional(size) }
fn mono(size: f32) -> egui::FontId { egui::FontId::monospace(size) }
fn wash(c: Color32) -> Color32 { Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 28) }

const PAD: f32 = 18.0;

fn shape_color(s: Shp) -> (Color32, Color32) {
    let line = match s {
        Shp::Db => AMBER,
        Shp::Diamond => MAGENTA,
        Shp::Stadium | Shp::Circle => OK,
        Shp::Flag => RED,
        _ => CYAN.gamma_multiply(0.6),
    };
    (wash(line), line)
}

/// Draw a Mermaid flowchart; parse errors are shown in place (and the source below them).
pub fn mermaid(ui: &mut egui::Ui, src: &str) {
    let g = match parse(src) {
        Ok(g) => g,
        Err(e) => {
            ui.label(egui::RichText::new(format!("diagram error: {e}")).color(RED));
            ui.label(egui::RichText::new(src).font(mono(11.0)).color(MUTED));
            return;
        }
    };
    let font = sans(13.0);
    let painter = ui.painter().clone();
    let galleys: Vec<_> = g.nodes.iter().map(|n| painter.layout(n.label.clone(), font.clone(), TEXT, 190.0)).collect();
    let sizes: Vec<Vec2> = g.nodes.iter().zip(&galleys).map(|(n, gl)| {
        let s = gl.size() + Vec2::new(22.0, 14.0);
        match n.shape {
            Shp::Diamond => s * Vec2::new(1.45, 1.6),
            Shp::Circle => Vec2::splat(s.x.max(s.y) + 6.0),
            Shp::Db => s + Vec2::new(0.0, 10.0),
            _ => s,
        }
    }).collect();
    let lay = layout(&g, &sizes);
    // subgraph frames need room for their titles
    let top_extra = if g.groups.is_empty() { 0.0 } else { 22.0 };
    let want = lay.bounds + Vec2::new(PAD * 2.0, PAD * 2.0 + top_extra);
    let avail = ui.available_width().max(200.0);
    // shrink to fit, but never below a readable size: wider diagrams scroll sideways
    let scale = (avail / want.x).clamp(0.72, 1.0);
    if want.x * scale > avail + 1.0 {
        egui::ScrollArea::horizontal().id_salt(src.len() ^ g.nodes.len() << 20).show(ui, |ui| draw(ui, &g, &lay, &galleys, want, top_extra, scale));
    } else {
        draw(ui, &g, &lay, &galleys, want, top_extra, scale);
    }
    ui.add_space(6.0);
}

fn draw(ui: &mut egui::Ui, g: &Graph, lay: &Layout, galleys: &[std::sync::Arc<egui::Galley>], want: Vec2, top_extra: f32, scale: f32) {
    let (resp, p) = ui.allocate_painter(want * scale, Sense::hover());
    let origin = resp.rect.min + Vec2::new(PAD, PAD + top_extra) * scale;
    let tr = |q: Pos2| origin + q.to_vec2() * scale;
    p.rect(resp.rect, CornerRadius::same(8), PANEL2, Stroke::new(1.0, GRID), StrokeKind::Inside);
    let rect_of = |i: usize| Rect::from_center_size(tr(lay.pos[i]), lay.size[i] * scale);
    // subgraphs, outermost first
    let depth = |mut k: usize| { let mut d = 0; while let Some(pk) = g.groups[k].parent { d += 1; k = pk; } d };
    let mut gorder: Vec<usize> = (0..g.groups.len()).collect();
    gorder.sort_by_key(|&k| depth(k));
    for k in gorder {
        let inside = |mut gi: Option<usize>| { while let Some(x) = gi { if x == k { return true; } gi = g.groups[x].parent; } false };
        let mut r: Option<Rect> = None;
        for (i, nd) in g.nodes.iter().enumerate() {
            if inside(nd.group) { r = Some(r.map(|r| r.union(rect_of(i))).unwrap_or(rect_of(i))); }
        }
        if let Some(r) = r {
            let d = depth(k) as f32;
            let r = r.expand2(Vec2::new(10.0, 10.0) * scale - Vec2::splat(d * 4.0 * scale)).with_min_y(r.min.y - (22.0 - d * 4.0) * scale);
            p.rect(r, CornerRadius::same(6), Color32::from_rgba_unmultiplied(79, 209, 232, 8), Stroke::new(1.0, GREEN_DARK), StrokeKind::Inside);
            p.text(r.left_top() + Vec2::new(8.0, 4.0) * scale, Align2::LEFT_TOP, &g.groups[k].title, sans(11.5 * scale), MUTED);
        }
    }
    let horiz = matches!(g.dir, Dir::LR | Dir::RL);
    // edges under the nodes
    let mut label_rects: Vec<Rect> = vec![];
    for e in &g.edges {
        let (ra, rb) = (rect_of(e.a), rect_of(e.b));
        let col = if e.thick { CYAN } else { GREEN_DIM };
        let stroke = Stroke::new(if e.thick { 2.2 } else { 1.3 }, col);
        if e.a == e.b {
            let c = ra.right_top();
            p.add(Shape::circle_stroke(c, 10.0 * scale, stroke));
            continue;
        }
        let (a, b, ca, cb) = {
            let d = rb.center() - ra.center();
            let along = if horiz { d.x.abs() > 1.0 } else { d.y.abs() <= 1.0 };
            if (horiz && along) || (!horiz && !along && d.x.abs() > d.y.abs()) {
                let s = d.x.signum();
                let a = Pos2::new(if s > 0.0 { ra.right() } else { ra.left() }, ra.center().y);
                let b = Pos2::new(if s > 0.0 { rb.left() } else { rb.right() }, rb.center().y);
                let k = ((b.x - a.x).abs() * 0.5).max(20.0 * scale) * s;
                (a, b, a + Vec2::new(k, 0.0), b - Vec2::new(k, 0.0))
            } else {
                let s = if d.y.abs() < 1.0 { 1.0 } else { d.y.signum() };
                let a = Pos2::new(ra.center().x, if s > 0.0 { ra.bottom() } else { ra.top() });
                let b = Pos2::new(rb.center().x, if s > 0.0 { rb.top() } else { rb.bottom() });
                let k = ((b.y - a.y).abs() * 0.5).max(20.0 * scale) * s;
                (a, b, a + Vec2::new(0.0, k), b - Vec2::new(0.0, k))
            }
        };
        let pts = bezier(a, ca, cb, b, 24);
        if e.dashed {
            p.extend(Shape::dashed_line(&pts, stroke, 5.0 * scale, 4.0 * scale));
        } else {
            p.add(Shape::line(pts.clone(), stroke));
        }
        if e.arrow {
            let dir = (b - pts[pts.len() - 3]).normalized();
            let n = Vec2::new(-dir.y, dir.x);
            let sz = 7.0 * scale.max(0.7);
            p.add(Shape::convex_polygon(vec![b, b - dir * sz + n * sz * 0.55, b - dir * sz - n * sz * 0.55], col, Stroke::NONE));
        }
        if !e.label.is_empty() {
            let gl = p.layout(e.label.clone(), sans(11.0 * scale), AMBER, 160.0);
            // middle of the edge, or further along it if another label is already there
            let n = pts.len() - 1;
            let r = [n / 2, n * 7 / 10, n * 3 / 10, n * 85 / 100].iter()
                .map(|&k| Rect::from_center_size(pts[k], gl.size() + Vec2::new(8.0, 4.0)))
                .find(|r| !label_rects.iter().any(|o| o.intersects(*r)))
                .unwrap_or_else(|| Rect::from_center_size(pts[n / 2], gl.size() + Vec2::new(8.0, 4.0)));
            label_rects.push(r);
            p.rect(r, CornerRadius::same(3), PANEL2, Stroke::NONE, StrokeKind::Inside);
            p.galley(r.min + Vec2::new(4.0, 2.0), gl, AMBER);
        }
    }
    let hover = resp.hover_pos();
    for (i, nd) in g.nodes.iter().enumerate() {
        let r = rect_of(i);
        let (fill, line) = shape_color(nd.shape);
        let hot = hover.is_some_and(|h| r.contains(h));
        let stroke = Stroke::new(if hot { 2.0 } else { 1.2 }, if hot { CYAN } else { line });
        match nd.shape {
            Shp::Box | Shp::Flag => { p.rect(r, CornerRadius::same(3), fill, stroke, StrokeKind::Inside); }
            Shp::Round => { p.rect(r, CornerRadius::same(10), fill, stroke, StrokeKind::Inside); }
            Shp::Stadium => { p.rect(r, CornerRadius::same((r.height() / 2.0).min(127.0) as u8), fill, stroke, StrokeKind::Inside); }
            Shp::Circle => { p.circle(r.center(), r.width() / 2.0, fill, stroke); }
            Shp::Diamond => {
                let c = r.center();
                p.add(Shape::convex_polygon(vec![Pos2::new(c.x, r.top()), Pos2::new(r.right(), c.y), Pos2::new(c.x, r.bottom()), Pos2::new(r.left(), c.y)], fill, stroke));
            }
            Shp::Db => {
                p.rect(r, CornerRadius::same(3), fill, stroke, StrokeKind::Inside);
                let y = r.top() + 6.0 * scale;
                p.line_segment([Pos2::new(r.left(), y), Pos2::new(r.right(), y)], stroke);
            }
        }
        let gl = if (scale - 1.0).abs() < 1e-3 { galleys[i].clone() } else { p.layout(nd.label.clone(), sans(13.0 * scale), TEXT, 190.0 * scale) };
        let off = if nd.shape == Shp::Db { Vec2::new(0.0, 3.0 * scale) } else { Vec2::ZERO };
        p.galley(r.center() - gl.size() / 2.0 + off, gl, TEXT);
    }
}

fn bezier(a: Pos2, b: Pos2, c: Pos2, d: Pos2, n: usize) -> Vec<Pos2> {
    (0..=n).map(|i| {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        (a.to_vec2() * u * u * u + b.to_vec2() * 3.0 * u * u * t + c.to_vec2() * 3.0 * u * t * t + d.to_vec2() * t * t * t).to_pos2()
    }).collect()
}

/// Frequency chart of what the RTL-SDR can tune (log scale, 24–1766 MHz), one row per kind of use.
/// Source lines: `start end label row` (MHz; row 0 = broadcast, 1 = voice, 2 = data, 3 = satellite).
pub fn bandmap(ui: &mut egui::Ui, src: &str) {
    let bands: Vec<(f64, f64, String, usize)> = src.lines().filter_map(|l| {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') { return None; }
        let mut w = l.splitn(3, ' ');
        let a: f64 = w.next()?.parse().ok()?;
        let b: f64 = w.next()?.parse().ok()?;
        let rest = w.next()?.trim();
        let (label, row) = match rest.rsplit_once(' ') { Some((l, r)) if r.parse::<usize>().is_ok() => (l.to_string(), r.parse().unwrap()), _ => (rest.to_string(), 0) };
        Some((a, b, label, row))
    }).collect();
    let rows = ["broadcast", "voice", "data", "satellite"];
    let row_h = 30.0;
    let label_w = 78.0;
    let w = ui.available_width().min(1000.0);
    let h = row_h * rows.len() as f32 + 34.0;
    let (resp, p) = ui.allocate_painter(Vec2::new(w, h), Sense::hover());
    let r = resp.rect;
    p.rect(r, CornerRadius::same(8), PANEL2, Stroke::new(1.0, GRID), StrokeKind::Inside);
    let (f0, f1) = (24f64.ln(), 1766f64.ln());
    let x0 = r.left() + label_w;
    let x1 = r.right() - 12.0;
    let fx = |f: f64| x0 + ((f.max(24.0).ln() - f0) / (f1 - f0)) as f32 * (x1 - x0);
    for (i, name) in rows.iter().enumerate() {
        let y = r.top() + 8.0 + i as f32 * row_h;
        p.text(Pos2::new(r.left() + 10.0, y + row_h / 2.0), Align2::LEFT_CENTER, *name, sans(11.0), MUTED);
        p.line_segment([Pos2::new(x0, y + row_h - 2.0), Pos2::new(x1, y + row_h - 2.0)], Stroke::new(1.0, GRID));
    }
    for f in [30.0, 50.0, 100.0, 200.0, 300.0, 500.0, 1000.0, 1500.0] {
        let x = fx(f);
        let yb = r.top() + 8.0 + rows.len() as f32 * row_h;
        p.line_segment([Pos2::new(x, r.top() + 6.0), Pos2::new(x, yb)], Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 10)));
        p.text(Pos2::new(x, yb + 4.0), Align2::CENTER_TOP, format!("{f:.0}"), mono(10.5), MUTED);
    }
    p.text(Pos2::new(x1, r.bottom() - 4.0), Align2::RIGHT_BOTTOM, "MHz (log scale)", sans(10.5), MUTED);
    let cols = [CYAN, AMBER, MAGENTA, OK];
    let hover = resp.hover_pos();
    let mut tip: Option<String> = None;
    // labels that don't fit inside their band go beside it, if that spot is still free
    let mut used: Vec<Vec<(f32, f32)>> = vec![vec![]; rows.len()];
    for (a, b, _, row) in &bands { used[(*row).min(rows.len() - 1)].push((fx(*a) - 1.0, fx(*b).max(fx(*a) + 3.0) + 1.0)); }
    let mut order: Vec<usize> = (0..bands.len()).collect();
    order.sort_by(|&i, &j| (bands[j].1 - bands[j].0).partial_cmp(&(bands[i].1 - bands[i].0)).unwrap());
    let mut place: Vec<Option<Pos2>> = vec![None; bands.len()];
    for &i in &order {
        let (a, b, label, row) = &bands[i];
        let row = (*row).min(rows.len() - 1);
        let (xa, xb) = (fx(*a), fx(*b).max(fx(*a) + 3.0));
        let tw = p.layout_no_wrap(label.clone(), sans(10.5), TEXT).size().x;
        if tw + 6.0 <= xb - xa {
            place[i] = Some(Pos2::new((xa + xb) / 2.0 - tw / 2.0, r.top() + 8.0 + row as f32 * row_h + (row_h - 2.0) / 2.0));
            continue;
        }
        for x in [xb + 4.0, xa - 4.0 - tw] {
            let span = (x - 2.0, x + tw + 2.0);
            if span.0 >= x0 && span.1 <= x1 + 6.0 && !used[row].iter().any(|u| span.0 < u.1 && u.0 < span.1) {
                used[row].push(span);
                place[i] = Some(Pos2::new(x, r.top() + 8.0 + row as f32 * row_h + (row_h - 2.0) / 2.0));
                break;
            }
        }
    }
    for (bi, (a, b, label, row)) in bands.iter().enumerate() {
        let row = (*row).min(rows.len() - 1);
        let y = r.top() + 8.0 + row as f32 * row_h;
        let (xa, xb) = (fx(*a), fx(*b).max(fx(*a) + 3.0));
        let br = Rect::from_min_max(Pos2::new(xa, y + 4.0), Pos2::new(xb, y + row_h - 6.0));
        let c = cols[row];
        let hot = hover.is_some_and(|h| br.expand(2.0).contains(h));
        p.rect(br, CornerRadius::same(2), c.gamma_multiply(if hot { 0.55 } else { 0.28 }), Stroke::new(1.0, c), StrokeKind::Inside);
        if let Some(at) = place[bi] {
            let gl = p.layout_no_wrap(label.clone(), sans(10.5), TEXT);
            let inside = at.x >= xa && at.x + gl.size().x <= xb;
            p.galley(Pos2::new(at.x, at.y - gl.size().y / 2.0), gl, if inside { TEXT } else { c });
        }
        if hot { tip = Some(format!("{label}: {a}–{b} MHz")); }
    }
    if let Some(t) = tip { resp.on_hover_text(t); }
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nodes_edges_labels_and_groups() {
        let g = parse("flowchart LR\n  %% comment\n  subgraph hw [Hardware]\n    A([Antenna]) --> B[RTL-SDR<br>dongle]\n  end\n  B -->|USB| C{{rtl_tcp}} -.-> D[(files)]\n  C & D --- E\n  A -- raw RF --> E\n  classDef x fill:#f00\n").unwrap();
        assert_eq!(g.dir, Dir::LR);
        assert_eq!(g.nodes.len(), 5);
        assert_eq!(g.nodes[1].label, "RTL-SDR\ndongle");
        assert_eq!(g.nodes[0].shape, Shp::Stadium);
        assert_eq!(g.nodes[2].shape, Shp::Diamond);
        assert_eq!(g.nodes[3].shape, Shp::Db);
        assert_eq!(g.nodes[0].group, Some(0));
        assert_eq!(g.groups[0].title, "Hardware");
        assert_eq!(g.edges.len(), 6);
        assert_eq!(g.edges[1].label, "USB");
        assert!(g.edges[2].dashed && g.edges[2].arrow);
        assert!(!g.edges[3].arrow);
        assert_eq!(g.edges[5].label, "raw RF");
    }

    #[test]
    fn layout_ranks_follow_edges_even_with_cycles() {
        let g = parse("graph TD\nA-->B\nB-->C\nC-->A\nA-->D").unwrap();
        let sizes = vec![Vec2::new(60.0, 30.0); g.nodes.len()];
        let l = layout(&g, &sizes);
        assert!(l.pos[0].y < l.pos[1].y && l.pos[1].y < l.pos[2].y);
        assert!(l.bounds.x > 0.0 && l.bounds.y > 0.0);
    }

    #[test]
    fn rejects_unsupported_diagrams() {
        assert!(parse("sequenceDiagram\nA->>B: hi").is_err());
    }

    /// Every diagram in the help must parse, so a typo never reaches the help page.
    #[test]
    fn all_help_diagrams_parse() {
        let docs = include_str!("docs.md");
        let mut n = 0;
        let mut cur: Option<String> = None;
        for l in docs.lines() {
            match (&mut cur, l.trim()) {
                (None, "```mermaid") => cur = Some(String::new()),
                (Some(s), "```") => { parse(s).unwrap_or_else(|e| panic!("{e}\n{s}")); n += 1; cur = None; }
                (Some(s), _) => { s.push_str(l); s.push('\n'); }
                _ => {}
            }
        }
        assert!(n >= 5, "only {n} diagrams in docs.md");
    }
}
