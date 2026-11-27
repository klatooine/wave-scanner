//! Test harness: runs a mode's `run()` against the built-in RF simulator, the same way the
//! engine does, so tests exercise the real worker loops end to end without a dongle.
use super::{Cmd, Ctx};
use crate::state::Shared;
use crossbeam_channel::{unbounded, Sender};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Harness {
    pub shared: Arc<Mutex<Shared>>,
    pub stop: Arc<AtomicBool>,
    pub tx: Sender<Cmd>,
    pub dir: PathBuf,
    handle: Option<std::thread::JoinHandle<anyhow::Result<()>>>,
}

/// A fresh, empty data directory for one test.
pub fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ws-test-{tag}-{}-{:?}", std::process::id(), Instant::now()));
    let dir = PathBuf::from(dir.to_string_lossy().replace([' ', '{', '}', ':', ','], ""));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

impl Harness {
    /// Start `run` on its own thread with a simulator config. `prep` can seed the shared state first.
    pub fn start(tag: &str, prep: impl FnOnce(&mut Shared), run: impl FnOnce(Ctx) -> anyhow::Result<()> + Send + 'static) -> Self {
        let dir = temp_dir(tag);
        let cfg = crate::config::Config { simulate: true, data_dir: dir.clone(), ..Default::default() };
        let shared = Arc::new(Mutex::new(Shared::default()));
        prep(&mut shared.lock());
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = unbounded();
        let ctx = Ctx { shared: shared.clone(), stop: stop.clone(), rx, cfg, orbit: Default::default() };
        let handle = Some(std::thread::spawn(move || run(ctx)));
        Self { shared, stop, tx, dir, handle }
    }

    /// Poll the shared state until `cond` holds (true) or `secs` pass (false). Fails fast if the
    /// worker exits early with an error.
    pub fn wait_for(&mut self, secs: u64, cond: impl Fn(&Shared) -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            if cond(&self.shared.lock()) { return true; }
            if self.handle.as_ref().is_some_and(|h| h.is_finished()) {
                let r = self.handle.take().unwrap().join().expect("worker panicked");
                panic!("worker stopped early: {r:?}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Stop the worker the way the STOP button does and return its result. The data directory
    /// stays until the harness is dropped, so tests can inspect what was saved.
    pub fn finish(&mut self) -> anyhow::Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        self.handle.take().map(|h| h.join().expect("worker panicked")).unwrap_or(Ok(()))
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() { let _ = h.join(); }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
