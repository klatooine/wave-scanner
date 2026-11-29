//! Every recording the app made, in one list: airband/voice transmissions (radio scanner
//! auto-record), manual radio recordings, satellite passes (FM audio / 48 kHz IQ) and Meteor
//! baseband. Tags, stars and notes live in `<data dir>/recordings.json`, keyed by the path
//! relative to the data dir. Playback runs on its own thread (cpal), independent of the radio.
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Airband,
    Voice,
    Satellite,
    Meteor,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Airband, Kind::Voice, Kind::Satellite, Kind::Meteor];
    pub fn name(self) -> &'static str {
        match self { Kind::Airband => "Airband", Kind::Voice => "Voice", Kind::Satellite => "Satellite", Kind::Meteor => "Meteor" }
    }
}

#[derive(Clone, Debug)]
pub struct Rec {
    pub path: PathBuf,
    /// path relative to the data dir (the key for tags)
    pub rel: String,
    pub time: DateTime<Local>,
    pub freq_mhz: Option<f64>,
    /// demodulator ("AM", "NFM") or satellite name
    pub label: String,
    pub secs: f32,
    pub bytes: u64,
    pub kind: Kind,
    /// the channel IQ twin of an audio file (`…_iq48k.wav`)
    pub iq: Option<PathBuf>,
    /// can be played (mono audio WAV)
    pub audio: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub tags: BTreeSet<String>,
    pub star: bool,
    pub note: String,
}

pub const QUICK_TAGS: [&str; 8] = ["ATC", "pilot", "ATIS", "ham", "interesting", "emergency", "noise", "keep"];

fn is_airband(mhz: f64) -> bool { (108.0..137.0).contains(&mhz) || (225.0..400.0).contains(&mhz) }

/// Parse a recording's file name. Known shapes:
/// - `radio/transmissions/2026-11-28/111551_120.0000MHz_AM.wav`
/// - `radio/20261128_111551_120.0000MHz_AM.wav`
/// - `satellites/20261128_221502_SO-50_436.795MHz.wav` (+ `_iq48k.wav`)
/// - `meteor/20261128_221502_METEOR-M2-3_137.900MHz_256000sps.cs16`
pub fn parse_name(path: &Path) -> Option<(DateTime<Local>, Option<f64>, String)> {
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let stem = stem.strip_suffix("_iq48k").unwrap_or(&stem).to_string();
    let toks: Vec<&str> = stem.split('_').collect();
    let digits = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_digit());
    let (dt, rest) = if toks.len() >= 2 && digits(toks[0], 8) && digits(toks[1], 6) {
        (NaiveDateTime::parse_from_str(&format!("{}{}", toks[0], toks[1]), "%Y%m%d%H%M%S").ok()?, &toks[2..])
    } else if !toks.is_empty() && digits(toks[0], 6) {
        let day = path.parent()?.file_name()?.to_string_lossy().to_string();
        let d = NaiveDate::parse_from_str(&day, "%Y-%m-%d").ok()?;
        (d.and_time(chrono::NaiveTime::parse_from_str(toks[0], "%H%M%S").ok()?), &toks[1..])
    } else {
        return None;
    };
    let time = Local.from_local_datetime(&dt).earliest()?;
    let fi = rest.iter().position(|t| t.ends_with("MHz"));
    let freq = fi.and_then(|i| rest[i].trim_end_matches("MHz").parse::<f64>().ok());
    let label = match fi {
        Some(i) if i > 0 => rest[..i].join(" ").replace('-', " "),
        Some(i) => rest.get(i + 1).map(|s| s.to_string()).unwrap_or_default(),
        None => rest.join(" "),
    };
    let label = label.trim_end_matches("sps").to_string();
    Some((time, freq, label))
}

fn wav_info(p: &Path) -> Option<(f32, u16)> {
    let r = hound::WavReader::open(p).ok()?;
    let sp = r.spec();
    Some((r.duration() as f32 / sp.sample_rate.max(1) as f32, sp.channels))
}

/// Scans the data dir. Keeps a cache of durations so rescans only open new files.
#[derive(Default)]
pub struct Index {
    pub recs: Vec<Rec>,
    pub meta: BTreeMap<String, Meta>,
    cache: HashMap<PathBuf, (u64, f32, u16)>,
    pub scanned: Option<std::time::Instant>,
    root: PathBuf,
}

impl Index {
    pub fn new(data_dir: &Path) -> Self {
        let mut ix = Self { root: data_dir.to_path_buf(), ..Default::default() };
        ix.load_meta();
        ix
    }

    fn meta_path(&self) -> PathBuf { self.root.join("recordings.json") }

    fn load_meta(&mut self) {
        if let Some(m) = std::fs::read_to_string(self.meta_path()).ok().and_then(|s| serde_json::from_str(&s).ok()) { self.meta = m; }
    }

    pub fn save_meta(&self) {
        let m: BTreeMap<&String, &Meta> = self.meta.iter().filter(|(_, m)| m.star || !m.tags.is_empty() || !m.note.is_empty()).collect();
        if let Ok(j) = serde_json::to_string_pretty(&m) { let _ = std::fs::write(self.meta_path(), j); }
    }

    pub fn meta(&self, r: &Rec) -> Meta { self.meta.get(&r.rel).cloned().unwrap_or_default() }

    pub fn meta_mut(&mut self, rel: &str) -> &mut Meta { self.meta.entry(rel.to_string()).or_default() }

    pub fn all_tags(&self) -> BTreeSet<String> {
        let mut t: BTreeSet<String> = QUICK_TAGS.iter().map(|s| s.to_string()).collect();
        for m in self.meta.values() { t.extend(m.tags.iter().cloned()); }
        t
    }

    /// Rescan at most every `secs` seconds.
    pub fn refresh(&mut self, secs: u64) {
        if self.scanned.map(|t| t.elapsed().as_secs() < secs).unwrap_or(false) { return; }
        self.rescan();
    }

    pub fn rescan(&mut self) {
        let mut files = vec![];
        walk(&self.root.join("radio"), 3, &mut files);
        walk(&self.root.join("satellites"), 1, &mut files);
        walk(&self.root.join("meteor"), 1, &mut files);
        let set: BTreeSet<PathBuf> = files.iter().cloned().collect();
        let mut recs = vec![];
        for p in &files {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if ext != "wav" && ext != "cs16" { continue; }
            let is_iq = name.ends_with("_iq48k.wav");
            let twin = PathBuf::from(p.to_string_lossy().replace("_iq48k.wav", ".wav"));
            // an IQ file with an audio twin is listed under the audio file
            if is_iq && set.contains(&twin) { continue; }
            let Some((time, freq, label)) = parse_name(p) else { continue };
            let bytes = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            let (secs, channels) = if ext == "cs16" {
                (bytes as f32 / 4.0 / crate::modes::weather::BB_RATE as f32, 2)
            } else {
                match self.cache.get(p) {
                    Some((b, s, c)) if *b == bytes => (*s, *c),
                    _ => {
                        let (s, c) = wav_info(p).unwrap_or((0.0, 1));
                        self.cache.insert(p.clone(), (bytes, s, c));
                        (s, c)
                    }
                }
            };
            let rel = p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().to_string();
            let kind = if rel.starts_with("meteor") { Kind::Meteor } else if rel.starts_with("satellites") { Kind::Satellite } else if freq.is_some_and(is_airband) { Kind::Airband } else { Kind::Voice };
            let iq_twin = PathBuf::from(p.to_string_lossy().replace(".wav", "_iq48k.wav"));
            recs.push(Rec {
                path: p.clone(), rel, time, freq_mhz: freq, label, secs, bytes, kind,
                iq: (!is_iq && set.contains(&iq_twin)).then_some(iq_twin).or(is_iq.then(|| p.clone())),
                audio: ext == "wav" && !is_iq && channels == 1,
            });
        }
        recs.sort_by(|a, b| b.time.cmp(&a.time));
        self.recs = recs;
        self.scanned = Some(std::time::Instant::now());
    }

    /// Delete recordings (by `rel`): their files, audio and IQ twins included, go to the desktop
    /// trash, so a mistake can be undone from the file manager. Returns how many files went.
    pub fn delete(&mut self, rels: &[String]) -> usize {
        let mut n = 0;
        for rel in rels {
            let Some(r) = self.recs.iter().find(|r| &r.rel == rel).cloned() else { continue };
            for f in r.files() {
                match trash(&f) {
                    Ok(()) => { n += 1; self.cache.remove(&f); }
                    Err(e) => crate::warn!("recs", "could not delete {}: {e}", f.display()),
                }
            }
            self.meta.remove(rel);
        }
        self.save_meta();
        let gone: BTreeSet<&String> = rels.iter().collect();
        self.recs.retain(|r| !gone.contains(&r.rel));
        crate::info!("recs", "{} recording(s) moved to the trash ({n} file(s))", rels.len());
        n
    }

    /// Calls recorded per frequency (kHz) since `since` — the "heard here" counts for the ATC picker.
    pub fn heard_khz(&self, since: DateTime<Local>) -> HashMap<u64, u32> {
        let mut m = HashMap::new();
        for r in self.recs.iter().filter(|r| r.time >= since && matches!(r.kind, Kind::Airband)) {
            if let Some(f) = r.freq_mhz { *m.entry((f * 1e3).round() as u64).or_insert(0) += 1; }
        }
        m
    }
}

impl Rec {
    /// Every file this recording is made of (the audio WAV and its IQ twin).
    pub fn files(&self) -> Vec<PathBuf> {
        let mut v = vec![self.path.clone()];
        if let Some(q) = &self.iq { if *q != self.path { v.push(q.clone()); } }
        v.retain(|p| p.exists());
        v
    }
}

/// Move a file to the freedesktop trash (`~/.local/share/Trash`); remove it outright when the
/// trash is on another file system.
pub fn trash(p: &Path) -> std::io::Result<()> {
    let p = std::fs::canonicalize(p)?;
    let root = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .map(|d| d.join("Trash"));
    if let Some(root) = root {
        let (files, info) = (root.join("files"), root.join("info"));
        if std::fs::create_dir_all(&files).is_ok() && std::fs::create_dir_all(&info).is_ok() {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "recording".into());
            let mut dest = name.clone();
            let mut i = 1;
            while files.join(&dest).exists() || info.join(format!("{dest}.trashinfo")).exists() {
                dest = format!("{name}.{i}");
                i += 1;
            }
            let enc: String = p.to_string_lossy().bytes().map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            }).collect();
            let ti = format!("[Trash Info]\nPath={enc}\nDeletionDate={}\n", Local::now().format("%Y-%m-%dT%H:%M:%S"));
            let info_file = info.join(format!("{dest}.trashinfo"));
            std::fs::write(&info_file, ti)?;
            match std::fs::rename(&p, files.join(&dest)) {
                Ok(()) => return Ok(()),
                Err(_) => { let _ = std::fs::remove_file(&info_file); }
            }
        }
    }
    std::fs::remove_file(&p)
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 { walk(&p, depth - 1, out); }
        } else {
            out.push(p);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub text: String,
    pub kind: Option<Kind>,
    /// 0 all, 1 today, 2 since yesterday 18:00 (last night), 3 last 7 days
    pub when: u8,
    pub min_secs: f32,
    pub tag: Option<String>,
    pub starred: bool,
}

impl Filter {
    pub fn matches(&self, r: &Rec, m: &Meta, now: DateTime<Local>) -> bool {
        if self.kind.is_some_and(|k| k != r.kind) { return false; }
        if self.starred && !m.star { return false; }
        if r.secs < self.min_secs { return false; }
        if let Some(t) = &self.tag { if !m.tags.contains(t) { return false; } }
        let since = match self.when {
            1 => now.date_naive().and_hms_opt(0, 0, 0).and_then(|d| Local.from_local_datetime(&d).earliest()),
            2 => (now.date_naive() - chrono::Duration::days(1)).and_hms_opt(18, 0, 0).and_then(|d| Local.from_local_datetime(&d).earliest()),
            3 => Some(now - chrono::Duration::days(7)),
            _ => None,
        };
        if since.is_some_and(|s| r.time < s) { return false; }
        let q = self.text.trim().to_lowercase();
        if !q.is_empty() {
            let hay = format!("{} {} {} {} {} {}", r.rel, r.label, r.freq_mhz.map(|f| format!("{f:.4}")).unwrap_or_default(), r.kind.name(), m.note, m.tags.iter().cloned().collect::<Vec<_>>().join(" ")).to_lowercase();
            if !q.split_whitespace().all(|w| hay.contains(w)) { return false; }
        }
        true
    }
}

/// Plays one WAV at a time on the default audio output.
#[derive(Default)]
pub struct Player {
    pub playing: Option<PathBuf>,
    stop: Arc<AtomicBool>,
    /// samples played so far / total samples
    pub pos: Arc<AtomicU64>,
    pub total: u64,
    pub rate: u32,
    pub error: Option<String>,
}

impl Player {
    pub fn is_playing(&self, p: &Path) -> bool { self.playing.as_deref() == Some(p) && !self.stop.load(Ordering::Relaxed) }

    pub fn progress(&self) -> f32 { if self.total == 0 { 0.0 } else { self.pos.load(Ordering::Relaxed) as f32 / self.total as f32 } }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.playing = None;
    }

    pub fn play(&mut self, path: &Path, volume: f32) {
        self.stop();
        self.error = None;
        let reader = match hound::WavReader::open(path) {
            Ok(r) => r,
            Err(e) => { self.error = Some(format!("cannot open: {e}")); return; }
        };
        let spec = reader.spec();
        self.total = reader.duration() as u64;
        self.rate = spec.sample_rate;
        let stop = Arc::new(AtomicBool::new(false));
        let pos = Arc::new(AtomicU64::new(0));
        self.stop = stop.clone();
        self.pos = pos.clone();
        self.playing = Some(path.to_path_buf());
        let p = path.to_path_buf();
        std::thread::spawn(move || {
            if let Err(e) = play_thread(reader, &stop, &pos, volume) {
                crate::warn!("player", "{}: {e}", p.display());
                external_play(&p);
            }
            stop.store(true, Ordering::Relaxed);
        });
    }
}

fn play_thread(r: hound::WavReader<std::io::BufReader<std::fs::File>>, stop: &AtomicBool, pos: &AtomicU64, volume: f32) -> anyhow::Result<()> {
    let spec = r.spec();
    let out = crate::audio::AudioOut::open(false, 800)?;
    let ch = spec.channels.max(1) as usize;
    let step = spec.sample_rate as f64 / crate::audio::AUDIO_RATE as f64;
    let scale = 1.0 / (1u32 << (spec.bits_per_sample.saturating_sub(1)).min(31)) as f32;
    let mut it = r.into_samples::<i32>();
    let mut frame = |it: &mut hound::WavIntoSamples<_, i32>| -> Option<f32> {
        let mut acc = 0.0;
        for _ in 0..ch { acc += it.next()?.ok()? as f32 * scale; }
        Some(acc / ch as f32)
    };
    let (mut t, mut n, mut cur) = (0.0f64, 0u64, frame(&mut it));
    let mut buf = Vec::with_capacity(4800);
    while let Some(c) = cur {
        if stop.load(Ordering::Relaxed) { return Ok(()); }
        // nearest-sample resampling to 48 kHz (recordings are 48 kHz already)
        buf.push(c * volume);
        t += step;
        while t >= 1.0 { t -= 1.0; cur = frame(&mut it); n += 1; }
        if buf.len() >= 4800 {
            out.push(&buf);
            buf.clear();
            pos.store(n, Ordering::Relaxed);
            while out.queued_secs() > 0.4 && !stop.load(Ordering::Relaxed) { std::thread::sleep(std::time::Duration::from_millis(20)); }
        }
    }
    out.push(&buf);
    while out.queued_secs() > 0.01 && !stop.load(Ordering::Relaxed) { std::thread::sleep(std::time::Duration::from_millis(20)); }
    pos.store(n, Ordering::Relaxed);
    Ok(())
}

/// No audio device in-app: hand the file to a desktop player.
pub fn external_play(p: &Path) {
    for (bin, args) in [("mpv", &["--no-video", "--really-quiet"][..]), ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"][..]), ("xdg-open", &[][..])] {
        if crate::sdr::which(bin).is_some() {
            if std::process::Command::new(bin).args(args).arg(p).spawn().is_ok() { return; }
        }
    }
}

/// Open the folder holding `p` in the file manager.
pub fn open_folder(p: &Path) {
    if let Some(d) = p.parent() { let _ = std::process::Command::new("xdg-open").arg(d).spawn(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(p: &Path, ch: u16, secs: f32) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let spec = hound::WavSpec { channels: ch, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(p, spec).unwrap();
        for i in 0..(48_000.0 * secs) as usize * ch as usize { w.write_sample(((i % 100) as i16 - 50) * 100).unwrap(); }
        w.finalize().unwrap();
    }

    #[test]
    fn parses_every_file_name_shape() {
        let (t, f, l) = parse_name(Path::new("/d/radio/transmissions/2026-11-28/111551_120.0000MHz_AM.wav")).unwrap();
        assert_eq!(t.format("%Y-%m-%d %H:%M:%S").to_string(), "2026-11-28 11:15:51");
        assert_eq!((f, l.as_str()), (Some(120.0), "AM"));
        let (_, f, l) = parse_name(Path::new("/d/radio/20261128_111551_446.0062MHz_NFM.wav")).unwrap();
        assert_eq!((f, l.as_str()), (Some(446.0062), "NFM"));
        let (_, f, l) = parse_name(Path::new("/d/satellites/20261128_221502_SO-50_436.795MHz_iq48k.wav")).unwrap();
        assert_eq!((f, l.as_str()), (Some(436.795), "SO 50"));
        let (_, f, l) = parse_name(Path::new("/d/meteor/20261128_221502_METEOR-M2-3_137.900MHz_256000sps.cs16")).unwrap();
        assert_eq!((f, l.as_str()), (Some(137.9), "METEOR M2 3"));
        assert!(parse_name(Path::new("/d/radio/notes.wav")).is_none());
    }

    #[test]
    fn index_lists_tags_and_filters_recordings() {
        let dir = crate::modes::testutil::temp_dir("recs");
        let day = chrono::Local::now().format("%Y-%m-%d").to_string();
        let tx = dir.join("radio/transmissions").join(&day);
        wav(&tx.join("221500_127.5000MHz_AM.wav"), 1, 2.0);
        wav(&tx.join("221500_127.5000MHz_AM_iq48k.wav"), 2, 2.0);
        wav(&tx.join("221700_446.0062MHz_NFM.wav"), 1, 0.5);
        wav(&dir.join("satellites/20261128_230000_ISS_145.800MHz_iq48k.wav"), 2, 1.0);
        let mut ix = Index::new(&dir);
        ix.rescan();
        assert_eq!(ix.recs.len(), 3, "{:?}", ix.recs.iter().map(|r| &r.rel).collect::<Vec<_>>());
        let air = ix.recs.iter().find(|r| r.kind == Kind::Airband).unwrap().clone();
        assert!(air.iq.is_some() && air.audio);
        assert!((air.secs - 2.0).abs() < 0.01);
        let sat = ix.recs.iter().find(|r| r.kind == Kind::Satellite).unwrap();
        assert!(!sat.audio, "IQ-only files can't be played as audio");
        ix.meta_mut(&air.rel).tags.insert("ATC".into());
        ix.meta_mut(&air.rel).star = true;
        ix.save_meta();
        let ix2 = { let mut i = Index::new(&dir); i.rescan(); i };
        let now = chrono::Local::now();
        let f = Filter { tag: Some("ATC".into()), ..Default::default() };
        assert_eq!(ix2.recs.iter().filter(|r| f.matches(r, &ix2.meta(r), now)).count(), 1);
        let f = Filter { kind: Some(Kind::Voice), min_secs: 1.0, ..Default::default() };
        assert_eq!(ix2.recs.iter().filter(|r| f.matches(r, &ix2.meta(r), now)).count(), 0);
        let f = Filter { text: "127.5 am".into(), when: 1, ..Default::default() };
        assert_eq!(ix2.recs.iter().filter(|r| f.matches(r, &ix2.meta(r), now)).count(), 1);
        assert_eq!(ix2.heard_khz(now - chrono::Duration::days(1)).get(&127_500), Some(&1));
    }

    #[test]
    fn delete_moves_audio_and_iq_to_the_trash() {
        let dir = crate::modes::testutil::temp_dir("recs_del");
        // only this test sets XDG_DATA_HOME; trash() reads it at call time
        std::env::set_var("XDG_DATA_HOME", dir.join("share"));
        wav(&dir.join("satellites/20261128_221502_SO-50_436.795MHz.wav"), 1, 0.1);
        wav(&dir.join("satellites/20261128_221502_SO-50_436.795MHz_iq48k.wav"), 2, 0.1);
        wav(&dir.join("satellites/20261128_231502_ISS_145.800MHz.wav"), 1, 0.1);
        let mut ix = Index::new(&dir);
        ix.rescan();
        assert_eq!(ix.recs.len(), 2);
        let so50 = ix.recs.iter().find(|r| r.label.contains("SO")).unwrap().rel.clone();
        ix.meta_mut(&so50).star = true;
        assert_eq!(ix.delete(&[so50.clone()]), 2);
        assert_eq!(ix.recs.len(), 1);
        assert!(!ix.meta.contains_key(&so50));
        assert!(!dir.join("satellites/20261128_221502_SO-50_436.795MHz_iq48k.wav").exists());
        let trash = dir.join("share/Trash");
        assert!(trash.join("files/20261128_221502_SO-50_436.795MHz_iq48k.wav").exists());
        let info = std::fs::read_to_string(trash.join("info/20261128_221502_SO-50_436.795MHz.wav.trashinfo")).unwrap();
        assert!(info.contains("Path=/") && info.contains("SO-50_436.795MHz.wav"), "{info}");
        ix.rescan();
        assert_eq!(ix.recs.len(), 1, "gone after a rescan too");
    }
}
