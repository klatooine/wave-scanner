//! Vector basemap for the ADS-B radar from OpenFreeMap (OpenMapTiles schema, MVT/protobuf).
//! OpenFreeMap serves vector tiles only, so tiles are decoded here and drawn as wireframe
//! lines: coastlines/water, rivers, main roads, rail, borders, runways, city + airport labels.
//! Tiles are cached on disk (~/wave-scanner-data/tiles) and fetched by background threads.
use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, Vec2};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const ATTRIBUTION: &str = "© OpenFreeMap © OpenMapTiles © OpenStreetMap contributors";

// ------------------------------------------------------------------ tile model

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Water,
    Waterway,
    /// 1 motorway, 2 trunk, 3 primary, 4 secondary, 5 tertiary
    Road(u8),
    Rail,
    /// admin level (2 = country, 4 = region)
    Boundary(u8),
    Runway,
}

#[derive(Clone, Debug)]
pub struct Path {
    pub kind: Kind,
    /// tile-normalized coordinates (0..1 inside the tile, may exceed into the buffer)
    pub pts: Vec<[f32; 2]>,
    pub closed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LabelKind {
    City,
    Town,
    Village,
    Airport,
}

#[derive(Clone, Debug)]
pub struct Label {
    pub kind: LabelKind,
    pub text: String,
    pub rank: u32,
    pub pos: [f32; 2],
}

#[derive(Default, Debug)]
pub struct TileData {
    pub paths: Vec<Path>,
    pub labels: Vec<Label>,
}

// ------------------------------------------------------------------ minimal protobuf / MVT decoder

struct Pb<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Pb<'a> {
    fn new(b: &'a [u8]) -> Self { Self { b, i: 0 } }
    fn done(&self) -> bool { self.i >= self.b.len() }
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        let mut shift = 0;
        loop {
            let byte = *self.b.get(self.i)?;
            self.i += 1;
            v |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 { return Some(v); }
            shift += 7;
            if shift > 63 { return None; }
        }
    }
    fn key(&mut self) -> Option<(u32, u8)> {
        let k = self.varint()?;
        Some(((k >> 3) as u32, (k & 7) as u8))
    }
    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.varint()? as usize;
        let s = self.b.get(self.i..self.i + n)?;
        self.i += n;
        Some(s)
    }
    fn fixed<const N: usize>(&mut self) -> Option<[u8; N]> {
        let s = self.b.get(self.i..self.i + N)?;
        self.i += N;
        s.try_into().ok()
    }
    fn skip(&mut self, wt: u8) -> Option<()> {
        match wt {
            0 => { self.varint()?; }
            1 => { self.fixed::<8>()?; }
            2 => { self.bytes()?; }
            5 => { self.fixed::<4>()?; }
            _ => return None,
        }
        Some(())
    }
    /// packed (wt 2) or single (wt 0) repeated uint32
    fn uints(&mut self, wt: u8, out: &mut Vec<u32>) -> Option<()> {
        if wt == 2 {
            let mut p = Pb::new(self.bytes()?);
            while !p.done() { out.push(p.varint()? as u32); }
        } else {
            out.push(self.varint()? as u32);
        }
        Some(())
    }
}

#[derive(Clone, Debug)]
enum Val {
    Str(String),
    Num(f64),
    Bool(bool),
}

impl Val {
    fn as_str(&self) -> Option<&str> { if let Val::Str(s) = self { Some(s) } else { None } }
    fn as_num(&self) -> Option<f64> { match self { Val::Num(n) => Some(*n), Val::Bool(b) => Some(*b as u8 as f64), Val::Str(s) => s.parse().ok() } }
}

fn decode_value(b: &[u8]) -> Option<Val> {
    let mut p = Pb::new(b);
    let mut v = Val::Bool(false);
    while !p.done() {
        let (f, wt) = p.key()?;
        v = match (f, wt) {
            (1, 2) => Val::Str(String::from_utf8_lossy(p.bytes()?).into_owned()),
            (2, 5) => Val::Num(f32::from_le_bytes(p.fixed::<4>()?) as f64),
            (3, 1) => Val::Num(f64::from_le_bytes(p.fixed::<8>()?)),
            (4, 0) | (5, 0) => Val::Num(p.varint()? as i64 as f64),
            (6, 0) => { let n = p.varint()?; Val::Num(((n >> 1) as i64 ^ -((n & 1) as i64)) as f64) }
            (7, 0) => Val::Bool(p.varint()? != 0),
            _ => { p.skip(wt)?; continue; }
        };
    }
    Some(v)
}

fn zigzag(n: u32) -> i32 { ((n >> 1) as i32) ^ -((n & 1) as i32) }

/// Decode MVT geometry commands into rings/lines/points (in tile units).
fn decode_geom(g: &[u32]) -> Vec<(Vec<[i32; 2]>, bool)> {
    let mut out: Vec<(Vec<[i32; 2]>, bool)> = vec![];
    let (mut x, mut y) = (0i32, 0i32);
    let mut i = 0;
    while i < g.len() {
        let cmd = g[i] & 7;
        let count = (g[i] >> 3) as usize;
        i += 1;
        match cmd {
            1 => {
                for _ in 0..count {
                    let (Some(dx), Some(dy)) = (g.get(i), g.get(i + 1)) else { return out };
                    x += zigzag(*dx);
                    y += zigzag(*dy);
                    i += 2;
                    out.push((vec![[x, y]], false));
                }
            }
            2 => {
                for _ in 0..count {
                    let (Some(dx), Some(dy)) = (g.get(i), g.get(i + 1)) else { return out };
                    x += zigzag(*dx);
                    y += zigzag(*dy);
                    i += 2;
                    if let Some(l) = out.last_mut() { l.0.push([x, y]); }
                }
            }
            7 => { if let Some(l) = out.last_mut() { l.1 = true; } }
            _ => return out,
        }
    }
    out
}

pub fn decode_tile(buf: &[u8]) -> Option<TileData> {
    let mut data = TileData::default();
    let mut p = Pb::new(buf);
    while !p.done() {
        let (f, wt) = p.key()?;
        if f == 3 && wt == 2 {
            decode_layer(p.bytes()?, &mut data);
        } else {
            p.skip(wt)?;
        }
    }
    Some(data)
}

fn decode_layer(b: &[u8], out: &mut TileData) -> Option<()> {
    let mut p = Pb::new(b);
    let mut name = String::new();
    let mut feats: Vec<&[u8]> = vec![];
    let mut keys: Vec<String> = vec![];
    let mut vals: Vec<Val> = vec![];
    let mut extent = 4096u32;
    while !p.done() {
        let (f, wt) = p.key()?;
        match (f, wt) {
            (1, 2) => name = String::from_utf8_lossy(p.bytes()?).into_owned(),
            (2, 2) => feats.push(p.bytes()?),
            (3, 2) => keys.push(String::from_utf8_lossy(p.bytes()?).into_owned()),
            (4, 2) => vals.push(decode_value(p.bytes()?)?),
            (5, 0) => extent = p.varint()? as u32,
            _ => p.skip(wt)?,
        }
    }
    let wanted = matches!(name.as_str(), "water" | "waterway" | "transportation" | "boundary" | "aeroway" | "place" | "aerodrome_label");
    if !wanted { return Some(()); }
    let ext = extent.max(1) as f32;
    for fb in feats {
        let mut fp = Pb::new(fb);
        let mut tags = vec![];
        let mut geom = vec![];
        let mut gtype = 0u64;
        while !fp.done() {
            let (f, wt) = fp.key()?;
            match f {
                2 => fp.uints(wt, &mut tags)?,
                3 => gtype = fp.varint()?,
                4 => fp.uints(wt, &mut geom)?,
                _ => fp.skip(wt)?,
            }
        }
        let mut props: HashMap<&str, &Val> = HashMap::new();
        for t in tags.chunks_exact(2) {
            if let (Some(k), Some(v)) = (keys.get(t[0] as usize), vals.get(t[1] as usize)) {
                props.insert(k.as_str(), v);
            }
        }
        let s = |k: &str| props.get(k).and_then(|v| v.as_str()).unwrap_or("");
        let n = |k: &str| props.get(k).and_then(|v| v.as_num());
        let norm = |r: Vec<[i32; 2]>| -> Vec<[f32; 2]> { r.into_iter().map(|[x, y]| [x as f32 / ext, y as f32 / ext]).collect() };

        // point layers → labels
        if name == "place" || name == "aerodrome_label" {
            if gtype != 1 { continue; }
            let kind = if name == "aerodrome_label" {
                LabelKind::Airport
            } else {
                match s("class") { "city" | "capital" => LabelKind::City, "town" => LabelKind::Town, "village" => LabelKind::Village, _ => continue }
            };
            let text = if kind == LabelKind::Airport {
                let icao = s("icao");
                if icao.is_empty() { s("iata").to_string() } else { icao.to_string() }
            } else {
                let latin = s("name:latin");
                if latin.is_empty() { s("name").to_string() } else { latin.to_string() }
            };
            if text.is_empty() { continue; }
            let rank = n("rank").unwrap_or(99.0) as u32;
            for (pts, _) in decode_geom(&geom) {
                if let Some(pt) = norm(pts).first() {
                    out.labels.push(Label { kind: kind.clone(), text: text.clone(), rank, pos: *pt });
                }
            }
            continue;
        }

        let kind = match name.as_str() {
            "water" => Kind::Water,
            "waterway" => match s("class") { "river" | "canal" => Kind::Waterway, _ => continue },
            "boundary" => {
                let lvl = n("admin_level").unwrap_or(99.0) as u8;
                if n("maritime").unwrap_or(0.0) > 0.0 || lvl > 4 { continue; }
                Kind::Boundary(lvl)
            }
            "aeroway" => match s("class") { "runway" => Kind::Runway, _ => continue },
            "transportation" => match s("class") {
                "motorway" => Kind::Road(1),
                "trunk" => Kind::Road(2),
                "primary" => Kind::Road(3),
                "secondary" => Kind::Road(4),
                "tertiary" => Kind::Road(5),
                "rail" => if s("brunnel") == "tunnel" { continue } else { Kind::Rail },
                _ => continue,
            },
            _ => continue,
        };
        if gtype != 2 && gtype != 3 { continue; }
        for (pts, closed) in decode_geom(&geom) {
            if pts.len() < 2 { continue; }
            out.paths.push(Path { kind, pts: norm(pts), closed: closed || gtype == 3 });
        }
    }
    Some(())
}

// ------------------------------------------------------------------ fetching + cache

enum TileState {
    Loading,
    Ready(Arc<TileData>),
    Failed(Instant),
}

pub struct MapTiles {
    tiles: Arc<Mutex<HashMap<(u8, u32, u32), TileState>>>,
    tx: Sender<(u8, u32, u32)>,
    pub rev: Arc<AtomicU64>,
    pub last_error: Arc<Mutex<Option<String>>>,
    dir: PathBuf,
    url: String,
    template: Arc<Mutex<Option<String>>>,
    pub prefetch: Arc<Mutex<Option<Arc<Prefetch>>>>,
}

/// Offline map pack download progress.
#[derive(Default)]
pub struct Prefetch {
    pub name: String,
    pub total: usize,
    pub done: std::sync::atomic::AtomicUsize,
    pub failed: std::sync::atomic::AtomicUsize,
    pub bytes: AtomicU64,
    pub cancel: std::sync::atomic::AtomicBool,
    pub finished: std::sync::atomic::AtomicBool,
}

/// Named offline areas: (name, lat0, lat1, lon0, lon1, max zoom, note)
pub const PACKS: [(&str, f64, f64, f64, f64, u8, &str); 4] = [
    ("around me (400 km)", 0.0, 0.0, 0.0, 0.0, 11, "full radar detail down to ~10 km range"),
    ("Spain + Portugal", 35.8, 43.9, -9.6, 4.4, 10, "radar detail down to ~25 km range"),
    ("Canary Islands", 27.5, 29.5, -18.3, -13.3, 11, ""),
    ("Europe (overview)", 34.0, 71.0, -25.0, 45.0, 7, "only coarse detail (ranges > 200 km)"),
];

/// All tiles covering a lat/lon box at zoom 3..=zmax.
pub fn tiles_in(lat0: f64, lat1: f64, lon0: f64, lon1: f64, zmax: u8) -> Vec<(u8, u32, u32)> {
    let mut v = vec![];
    for z in 3..=zmax {
        let (x0, y1) = lonlat_to_tile(lon0, lat0, z);
        let (x1, y0) = lonlat_to_tile(lon1, lat1, z);
        let n = (1u32 << z) - 1;
        for x in (x0.floor() as u32).min(n)..=(x1.floor() as u32).min(n) {
            for y in (y0.floor() as u32).min(n)..=(y1.floor() as u32).min(n) {
                v.push((z, x, y));
            }
        }
    }
    v
}

/// Box of ±radius_km around a point.
pub fn bbox_around(lat: f64, lon: f64, radius_km: f64) -> (f64, f64, f64, f64) {
    let dlat = radius_km / 111.0;
    let dlon = radius_km / (111.0 * lat.to_radians().cos().max(0.1));
    (lat - dlat, lat + dlat, lon - dlon, lon + dlon)
}

/// Rough size estimate (vector tiles average ~25 KB at these zooms).
pub fn estimate_mb(tiles: usize) -> f64 {
    tiles as f64 * 25.0 / 1024.0
}

pub fn cache_size_mb(dir: &std::path::Path) -> f64 {
    fn walk(p: &std::path::Path) -> u64 {
        std::fs::read_dir(p).map(|d| d.filter_map(|e| e.ok()).map(|e| {
            let m = e.metadata();
            match m { Ok(m) if m.is_dir() => walk(&e.path()), Ok(m) => m.len(), _ => 0 }
        }).sum()).unwrap_or(0)
    }
    walk(dir) as f64 / 1e6
}

const UA: &str = concat!("wave-scanner/", env!("CARGO_PKG_VERSION"), " (RTL-SDR ADS-B radar)");

impl MapTiles {
    pub fn new(cache_dir: PathBuf, tilejson_url: String) -> Self {
        let (tx, rx) = unbounded::<(u8, u32, u32)>();
        let tiles = Arc::new(Mutex::new(HashMap::new()));
        let rev = Arc::new(AtomicU64::new(0));
        let last_error = Arc::new(Mutex::new(None));
        let template: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        for _ in 0..3 {
            let (rx, tiles, rev, err, tpl, dir, url): (Receiver<_>, _, _, _, _, _, _) =
                (rx.clone(), tiles.clone(), rev.clone(), last_error.clone(), template.clone(), cache_dir.clone(), tilejson_url.clone());
            std::thread::spawn(move || {
                for (z, x, y) in rx.iter() {
                    let res = load_tile(&dir, &url, &tpl, z, x, y);
                    let state = match res {
                        Ok(d) => TileState::Ready(Arc::new(d)),
                        Err(e) => {
                            let msg = format!("{e:#}");
                            let mut le = err.lock();
                            if le.as_deref() != Some(msg.as_str()) {
                                crate::warn!("map", "tile {z}/{x}/{y}: {msg}");
                            }
                            *le = Some(msg);
                            TileState::Failed(Instant::now())
                        }
                    };
                    tiles.lock().insert((z, x, y), state);
                    rev.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        Self { tiles, tx, rev, last_error, dir: cache_dir, url: tilejson_url, template, prefetch: Arc::default() }
    }

    pub fn cache_dir(&self) -> &std::path::Path { &self.dir }

    /// Download a set of tiles into the cache for offline use (skips tiles already cached).
    pub fn start_prefetch(&self, name: &str, list: Vec<(u8, u32, u32)>) -> Arc<Prefetch> {
        let pf = Arc::new(Prefetch { name: name.to_string(), total: list.len(), ..Default::default() });
        *self.prefetch.lock() = Some(pf.clone());
        crate::info!("map", "offline pack \"{name}\": {} tiles", list.len());
        let (qtx, qrx) = unbounded::<(u8, u32, u32)>();
        for t in list { let _ = qtx.send(t); }
        drop(qtx);
        let left = Arc::new(std::sync::atomic::AtomicUsize::new(4));
        for _ in 0..4 {
            let (qrx, pf, dir, url, tpl, left) = (qrx.clone(), pf.clone(), self.dir.clone(), self.url.clone(), self.template.clone(), left.clone());
            std::thread::spawn(move || {
                for (z, x, y) in qrx.iter() {
                    if pf.cancel.load(Ordering::Relaxed) { break; }
                    let path = dir.join(z.to_string()).join(x.to_string()).join(format!("{y}.pbf"));
                    if !path.exists() {
                        let r = resolve_template(&dir, &url, &tpl).and_then(|t| {
                            let u = t.replace("{z}", &z.to_string()).replace("{x}", &x.to_string()).replace("{y}", &y.to_string());
                            http_get(&u)
                        });
                        match r {
                            Ok(b) => {
                                if let Some(p) = path.parent() { let _ = std::fs::create_dir_all(p); }
                                pf.bytes.fetch_add(b.len() as u64, Ordering::Relaxed);
                                let _ = std::fs::write(&path, &b);
                            }
                            Err(_) => { pf.failed.fetch_add(1, Ordering::Relaxed); }
                        }
                    }
                    pf.done.fetch_add(1, Ordering::Relaxed);
                }
                if left.fetch_sub(1, Ordering::Relaxed) == 1 {
                    pf.finished.store(true, Ordering::Relaxed);
                    crate::okay!("map", "offline pack \"{}\" done: {} tiles, {:.1} MB downloaded, {} failed", pf.name, pf.done.load(Ordering::Relaxed),
                        pf.bytes.load(Ordering::Relaxed) as f64 / 1e6, pf.failed.load(Ordering::Relaxed));
                }
            });
        }
        pf
    }

    /// Get a decoded tile, queueing a fetch if needed.
    pub fn get(&self, z: u8, x: u32, y: u32) -> Option<Arc<TileData>> {
        let mut t = self.tiles.lock();
        match t.get(&(z, x, y)) {
            Some(TileState::Ready(d)) => Some(d.clone()),
            Some(TileState::Loading) => None,
            Some(TileState::Failed(at)) if at.elapsed() < Duration::from_secs(60) => None,
            _ => {
                t.insert((z, x, y), TileState::Loading);
                let _ = self.tx.send((z, x, y));
                None
            }
        }
    }
}

fn http_get(url: &str) -> anyhow::Result<Vec<u8>> {
    let mut resp = ureq::get(url).header("User-Agent", UA).call()?;
    let mut v = Vec::new();
    resp.body_mut().as_reader().read_to_end(&mut v)?;
    Ok(v)
}

fn gunzip_if_needed(b: Vec<u8>) -> Vec<u8> {
    if b.len() > 2 && b[0] == 0x1f && b[1] == 0x8b {
        let mut out = Vec::new();
        if flate2::read::GzDecoder::new(&b[..]).read_to_end(&mut out).is_ok() {
            return out;
        }
    }
    b
}

fn resolve_template(dir: &std::path::Path, url: &str, tpl: &Mutex<Option<String>>) -> anyhow::Result<String> {
    if let Some(t) = tpl.lock().clone() {
        return Ok(t);
    }
    if url.contains("{z}") {
        *tpl.lock() = Some(url.to_string());
        return Ok(url.to_string());
    }
    let cache = dir.join("tilejson.json");
    let fresh = std::fs::metadata(&cache).and_then(|m| m.modified()).map(|t| t.elapsed().map(|e| e.as_secs() < 86_400).unwrap_or(false)).unwrap_or(false);
    let body = if fresh {
        std::fs::read(&cache)?
    } else {
        match http_get(url) {
            Ok(b) => {
                let _ = std::fs::create_dir_all(dir);
                let _ = std::fs::write(&cache, &b);
                b
            }
            Err(e) => std::fs::read(&cache).map_err(|_| anyhow::anyhow!("TileJSON {url}: {e}"))?,
        }
    };
    let v: serde_json::Value = serde_json::from_slice(&gunzip_if_needed(body))?;
    let t = v["tiles"][0].as_str().ok_or_else(|| anyhow::anyhow!("TileJSON has no tiles[]"))?.to_string();
    crate::okay!("map", "basemap tiles: {t}");
    *tpl.lock() = Some(t.clone());
    Ok(t)
}

fn load_tile(dir: &std::path::Path, url: &str, tpl: &Mutex<Option<String>>, z: u8, x: u32, y: u32) -> anyhow::Result<TileData> {
    let path = dir.join(z.to_string()).join(x.to_string()).join(format!("{y}.pbf"));
    let fresh = std::fs::metadata(&path).and_then(|m| m.modified()).map(|t| t.elapsed().map(|e| e.as_secs() < 180 * 86_400).unwrap_or(false)).unwrap_or(false);
    let raw = if fresh {
        std::fs::read(&path)?
    } else {
        let t = resolve_template(dir, url, tpl)?;
        let u = t.replace("{z}", &z.to_string()).replace("{x}", &x.to_string()).replace("{y}", &y.to_string());
        match http_get(&u) {
            Ok(b) => {
                if let Some(p) = path.parent() { let _ = std::fs::create_dir_all(p); }
                let _ = std::fs::write(&path, &b);
                b
            }
            Err(e) => std::fs::read(&path).map_err(|_| anyhow::anyhow!("{e}"))?,
        }
    };
    decode_tile(&gunzip_if_needed(raw)).ok_or_else(|| anyhow::anyhow!("corrupt vector tile"))
}

// ------------------------------------------------------------------ projection + drawing

fn tile_to_lonlat(z: u8, x: u32, y: u32, u: f32, v: f32) -> (f64, f64) {
    let n = (1u64 << z) as f64;
    let gx = (x as f64 + u as f64) / n;
    let gy = (y as f64 + v as f64) / n;
    let lon = gx * 360.0 - 180.0;
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * gy)).sinh().atan().to_degrees();
    (lon, lat)
}

fn lonlat_to_tile(lon: f64, lat: f64, z: u8) -> (f64, f64) {
    let n = (1u64 << z) as f64;
    let x = (lon + 180.0) / 360.0 * n;
    let lr = lat.clamp(-85.05, 85.05).to_radians();
    let y = (1.0 - (lr.tan() + 1.0 / lr.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    (x, y)
}

/// Zoom level giving roughly one tile per radar radius.
pub fn zoom_for(range_km: f32, lat: f64) -> u8 {
    let z = (40_075.0 * lat.to_radians().cos() / range_km.max(1.0) as f64).log2();
    (z.round() as i32).clamp(3, 14) as u8
}

pub type LabelDraw = (Pos2, String, Color32, f32);

#[derive(Default)]
pub struct ShapeCache {
    key: Option<(u64, [i32; 4], u32, u32, bool, u8, i64, i64)>,
    shapes: Vec<Shape>,
    labels: Vec<LabelDraw>,
    pub tiles_total: usize,
    pub tiles_ready: usize,
}

fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Build (cached) basemap shapes for a station-centered radar of `rad` px = `range_km`.
#[allow(clippy::too_many_arguments)]
pub fn shapes(
    tiles: &MapTiles,
    cache: &mut ShapeCache,
    rect: Rect,
    rad: f32,
    slat: f64,
    slon: f64,
    range_km: f32,
    opacity: f32,
    labels: bool,
) -> (Vec<Shape>, Vec<LabelDraw>) {
    let z = zoom_for(range_km, slat);
    let key = (
        tiles.rev.load(Ordering::Relaxed),
        [rect.min.x as i32, rect.min.y as i32, rect.max.x as i32, rect.max.y as i32],
        range_km.to_bits(),
        opacity.to_bits(),
        labels,
        z,
        (slat * 1e5) as i64,
        (slon * 1e5) as i64,
    );
    if cache.key == Some(key) {
        return (cache.shapes.clone(), cache.labels.clone());
    }
    let c = rect.center();
    let kmpp = range_km / rad; // km per pixel
    let coslat = slat.to_radians().cos();
    let proj = |lon: f64, lat: f64| -> Pos2 {
        let dx = (lon - slon) * 111.32 * coslat;
        let dy = (lat - slat) * 110.57;
        c + Vec2::new(dx as f32, -dy as f32) / kmpp
    };
    // tile range covering the radar square
    let half_km = (rect.width().max(rect.height()) / 2.0 * kmpp) as f64;
    let dlat = half_km / 110.57;
    let dlon = half_km / (111.32 * coslat);
    let (x0, y0) = lonlat_to_tile(slon - dlon, slat + dlat, z);
    let (x1, y1) = lonlat_to_tile(slon + dlon, slat - dlat, z);
    let n = 1u32 << z;
    let mut list = vec![];
    for ty in (y0.floor() as i64).max(0)..=(y1.floor() as i64).min(n as i64 - 1) {
        for tx in x0.floor() as i64..=x1.floor() as i64 {
            list.push((tx.rem_euclid(n as i64) as u32, ty as u32));
        }
    }
    list.truncate(36);
    let mut out: Vec<Shape> = vec![];
    let mut lbls: Vec<(Pos2, String, Color32, f32, u32)> = vec![];
    cache.tiles_total = list.len();
    cache.tiles_ready = 0;
    let o = opacity;
    for (tx, ty) in list {
        let Some(t) = tiles.get(z, tx, ty) else { continue };
        cache.tiles_ready += 1;
        for p in &t.paths {
            let (col, w) = match p.kind {
                Kind::Water => (with_alpha(super_cyan(), 0.55 * o), 1.0),
                Kind::Waterway => (with_alpha(super_cyan(), 0.30 * o), 1.0),
                Kind::Boundary(l) => (with_alpha(Color32::from_rgb(255, 0, 170), if l <= 2 { 0.65 * o } else { 0.35 * o }), if l <= 2 { 1.4 } else { 1.0 }),
                Kind::Road(r) => match r {
                    1 | 2 => (with_alpha(Color32::from_rgb(255, 176, 0), 0.45 * o), 1.2),
                    3 => (with_alpha(Color32::from_rgb(57, 255, 110), 0.30 * o), 1.0),
                    _ => (with_alpha(Color32::from_rgb(57, 255, 110), 0.16 * o), 1.0),
                },
                Kind::Rail => (with_alpha(Color32::from_rgb(140, 170, 150), 0.25 * o), 1.0),
                Kind::Runway => (with_alpha(Color32::WHITE, 0.85 * o), 2.0),
            };
            // skip minor roads when zoomed out
            if let Kind::Road(r) = p.kind { if (z < 8 && r > 3) || (z < 10 && r > 4) { continue; } }
            let stroke = Stroke::new(w, col);
            // split into runs, dropping segments in the tile buffer (they duplicate neighbours
            // and polygon clip edges would show up as straight seams)
            let mut run: Vec<Pos2> = vec![];
            let n_pts = p.pts.len();
            let segs = if p.closed { n_pts } else { n_pts - 1 };
            let outside = |a: [f32; 2], b: [f32; 2]| -> bool {
                (a[0] <= 0.0 && b[0] <= 0.0) || (a[0] >= 1.0 && b[0] >= 1.0) || (a[1] <= 0.0 && b[1] <= 0.0) || (a[1] >= 1.0 && b[1] >= 1.0)
            };
            for i in 0..segs {
                let a = p.pts[i];
                let b = p.pts[(i + 1) % n_pts];
                if outside(a, b) {
                    if run.len() > 1 { out.push(Shape::line(std::mem::take(&mut run), stroke)); }
                    run.clear();
                    continue;
                }
                if run.is_empty() {
                    let (lo, la) = tile_to_lonlat(z, tx, ty, a[0], a[1]);
                    run.push(proj(lo, la));
                }
                let (lo, la) = tile_to_lonlat(z, tx, ty, b[0], b[1]);
                run.push(proj(lo, la));
            }
            if run.len() > 1 { out.push(Shape::line(run, stroke)); }
        }
        if labels {
            for l in &t.labels {
                if l.pos[0] < 0.0 || l.pos[0] >= 1.0 || l.pos[1] < 0.0 || l.pos[1] >= 1.0 { continue; }
                let show = match l.kind {
                    LabelKind::City => true,
                    LabelKind::Town => z >= 8,
                    LabelKind::Village => z >= 11,
                    LabelKind::Airport => z >= 7,
                };
                if !show { continue; }
                let (lo, la) = tile_to_lonlat(z, tx, ty, l.pos[0], l.pos[1]);
                let (col, size, pri) = match l.kind {
                    LabelKind::Airport => (with_alpha(Color32::from_rgb(0, 229, 255), 0.85 * o), 10.0, 0),
                    LabelKind::City => (with_alpha(Color32::from_rgb(210, 255, 220), 0.75 * o), 11.0, 1 + l.rank),
                    _ => (with_alpha(Color32::from_rgb(57, 255, 110), 0.55 * o), 9.5, 50 + l.rank),
                };
                let txt = if l.kind == LabelKind::Airport { l.text.clone() } else { l.text.to_uppercase() };
                lbls.push((proj(lo, la), txt, col, size, pri));
            }
        }
    }
    // declutter labels (airports first, then by rank)
    lbls.sort_by_key(|l| l.4);
    let mut taken: Vec<Rect> = vec![];
    let mut drawn: Vec<LabelDraw> = vec![];
    for (pos, txt, col, size, _) in lbls {
        if !rect.contains(pos) { continue; }
        let w = txt.chars().count() as f32 * size * 0.62;
        let r = Rect::from_min_size(pos + Vec2::new(4.0, -size * 0.6), Vec2::new(w, size * 1.2));
        if taken.iter().any(|t| t.intersects(r)) { continue; }
        taken.push(r.expand(3.0));
        if col.r() == 0 && col.g() == 229 {
            // airport: small square marker
            out.push(Shape::rect_stroke(Rect::from_center_size(pos, Vec2::splat(5.0)), 0.0, Stroke::new(1.0, col), egui::StrokeKind::Middle));
        } else {
            out.push(Shape::circle_filled(pos, 1.5, col));
        }
        drawn.push((pos + Vec2::new(4.0, 0.0), txt, col, size));
    }
    cache.key = Some(key);
    cache.shapes = out.clone();
    cache.labels = drawn.clone();
    (out, drawn)
}

pub fn paint_labels(p: &egui::Painter, labels: &[LabelDraw]) {
    for (pos, txt, col, size) in labels {
        p.text(*pos, Align2::LEFT_CENTER, txt, FontId::monospace(*size), *col);
    }
}

fn super_cyan() -> Color32 { Color32::from_rgb(0, 229, 255) }

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, o: &mut Vec<u8>) { loop { let b = (v & 0x7f) as u8; v >>= 7; if v == 0 { o.push(b); break } o.push(b | 0x80); } }
    fn field_bytes(f: u32, b: &[u8], o: &mut Vec<u8>) { varint(((f << 3) | 2) as u64, o); varint(b.len() as u64, o); o.extend_from_slice(b); }
    fn field_var(f: u32, v: u64, o: &mut Vec<u8>) { varint((f << 3) as u64, o); varint(v, o); }
    fn packed(f: u32, vals: &[u32], o: &mut Vec<u8>) { let mut b = vec![]; for v in vals { varint(*v as u64, &mut b); } field_bytes(f, &b, o); }
    fn zz(n: i32) -> u32 { ((n << 1) ^ (n >> 31)) as u32 }
    fn sval(s: &str) -> Vec<u8> { let mut v = vec![]; field_bytes(1, s.as_bytes(), &mut v); v }
    fn ival(n: u64) -> Vec<u8> { let mut v = vec![]; field_var(5, n, &mut v); v }

    fn layer(name: &str, keys: &[&str], vals: &[Vec<u8>], feats: &[(Vec<u32>, u64, Vec<u32>)]) -> Vec<u8> {
        let mut l = vec![];
        field_var(15, 2, &mut l);
        field_bytes(1, name.as_bytes(), &mut l);
        for (tags, gt, geom) in feats {
            let mut f = vec![];
            packed(2, tags, &mut f);
            field_var(3, *gt, &mut f);
            packed(4, geom, &mut f);
            field_bytes(2, &f, &mut l);
        }
        for k in keys { field_bytes(3, k.as_bytes(), &mut l); }
        for v in vals { field_bytes(4, v, &mut l); }
        field_var(5, 4096, &mut l);
        l
    }

    #[test]
    fn decodes_mvt() {
        let mut tile = vec![];
        // motorway line (0,0)->(4096,4096)
        let road = layer("transportation", &["class"], &[sval("motorway")], &[(vec![0, 0], 2, vec![9, zz(0), zz(0), 10, zz(4096), zz(4096)])]);
        // water square polygon with ClosePath
        let water = layer("water", &["class"], &[sval("lake")], &[(vec![0, 0], 3, vec![9, zz(100), zz(100), 26, zz(200), 0, 0, zz(200), zz(-200), 0, 15])]);
        // city label point
        let place = layer("place", &["class", "name", "rank"], &[sval("city"), sval("Madrid"), ival(1)], &[(vec![0, 0, 1, 1, 2, 2], 1, vec![9, zz(2048), zz(1024)])]);
        // a layer we ignore
        let bld = layer("building", &[], &[], &[(vec![], 3, vec![9, 2, 2, 10, 4, 4, 15])]);
        for l in [road, water, place, bld] { field_bytes(3, &l, &mut tile); }
        let d = decode_tile(&tile).unwrap();
        assert_eq!(d.paths.len(), 2);
        assert_eq!(d.paths[0].kind, Kind::Road(1));
        assert_eq!(d.paths[0].pts, vec![[0.0, 0.0], [1.0, 1.0]]);
        assert_eq!(d.paths[1].kind, Kind::Water);
        assert!(d.paths[1].closed);
        assert_eq!(d.paths[1].pts.len(), 4);
        assert_eq!(d.labels.len(), 1);
        assert_eq!(d.labels[0].text, "Madrid");
        assert_eq!(d.labels[0].kind, LabelKind::City);
        assert_eq!(d.labels[0].pos, [0.5, 0.25]);
    }

    #[test]
    fn tile_math_roundtrip() {
        let (x, y) = lonlat_to_tile(-3.7038, 40.4168, 10);
        assert_eq!((x as u32, y as u32), (501, 386)); // Madrid @ z10
        let (lon, lat) = tile_to_lonlat(10, x as u32, y as u32, x.fract() as f32, y.fract() as f32);
        assert!((lon + 3.7038).abs() < 1e-3 && (lat - 40.4168).abs() < 1e-3);
        assert_eq!(zoom_for(250.0, 40.4), 7);
    }
}
