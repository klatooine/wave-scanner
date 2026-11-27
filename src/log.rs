//! Global in-memory log ring shown in the LOGS page and bottom bar.
use chrono::Local;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Ok,
    Warn,
    Error,
    Data,
}

impl Level {
    pub fn tag(self) -> &'static str {
        match self {
            Level::Debug => "DBG",
            Level::Info => "INF",
            Level::Ok => " OK",
            Level::Warn => "WRN",
            Level::Error => "ERR",
            Level::Data => "DAT",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub time: String,
    pub level: Level,
    pub source: String,
    pub msg: String,
}

const MAX: usize = 5000;

fn ring() -> &'static Mutex<(VecDeque<Entry>, u64)> {
    static R: OnceLock<Mutex<(VecDeque<Entry>, u64)>> = OnceLock::new();
    R.get_or_init(|| Mutex::new((VecDeque::with_capacity(MAX), 0)))
}

static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// Mirror every log line to a file (rotated: previous run kept as `.1`).
pub fn set_file(path: &std::path::Path) {
    if let Some(d) = path.parent() { let _ = std::fs::create_dir_all(d); }
    let _ = std::fs::rename(path, path.with_extension("log.1"));
    *FILE.lock() = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
}

static ECHO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Also print log lines to stderr (used by headless CLI commands).
pub fn set_echo(on: bool) {
    ECHO.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn log(level: Level, source: &str, msg: impl Into<String>) {
    let e = Entry {
        time: Local::now().format("%H:%M:%S%.3f").to_string(),
        level,
        source: source.to_string(),
        msg: msg.into(),
    };
    if ECHO.load(std::sync::atomic::Ordering::Relaxed) {
        eprintln!("[{}] {} {:<8} {}", e.time, e.level.tag(), e.source, e.msg);
    }
    if let Some(f) = FILE.lock().as_mut() {
        use std::io::Write;
        let _ = writeln!(f, "{} {} {:<8} {}", e.time, e.level.tag(), e.source, e.msg);
    }
    let mut g = ring().lock();
    if g.0.len() >= MAX {
        g.0.pop_front();
    }
    g.0.push_back(e);
    g.1 += 1;
}

/// Monotonic counter of entries ever logged (lets the UI detect new lines cheaply).
pub fn counter() -> u64 {
    ring().lock().1
}

pub fn snapshot() -> Vec<Entry> {
    ring().lock().0.iter().cloned().collect()
}

pub fn last() -> Option<Entry> {
    ring().lock().0.back().cloned()
}

pub fn clear() {
    ring().lock().0.clear();
}

#[macro_export]
macro_rules! info { ($src:expr, $($t:tt)*) => { $crate::log::log($crate::log::Level::Info, $src, format!($($t)*)) } }
#[macro_export]
macro_rules! okay { ($src:expr, $($t:tt)*) => { $crate::log::log($crate::log::Level::Ok, $src, format!($($t)*)) } }
#[macro_export]
macro_rules! warn { ($src:expr, $($t:tt)*) => { $crate::log::log($crate::log::Level::Warn, $src, format!($($t)*)) } }
#[macro_export]
macro_rules! error { ($src:expr, $($t:tt)*) => { $crate::log::log($crate::log::Level::Error, $src, format!($($t)*)) } }
#[macro_export]
macro_rules! data { ($src:expr, $($t:tt)*) => { $crate::log::log($crate::log::Level::Data, $src, format!($($t)*)) } }
#[macro_export]
macro_rules! debug { ($src:expr, $($t:tt)*) => { $crate::log::log($crate::log::Level::Debug, $src, format!($($t)*)) } }
