//! Owns the single active worker (one dongle = one mode at a time) and orbit data.
use crate::config::Config;
use crate::modes::{self, Cmd, Ctx, StartParams};
use crate::orbit::{self, Observer, Pass, Sat};
use crate::state::{ModeKind, Shared};
use crossbeam_channel::{unbounded, Sender};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct OrbitState {
    pub sats: Vec<Arc<Sat>>,
    pub passes: Vec<Pass>,
    pub computed_at: Option<Instant>,
    pub loading: bool,
}

struct Worker {
    kind: ModeKind,
    stop: Arc<AtomicBool>,
    tx: Sender<Cmd>,
    handle: Option<JoinHandle<()>>,
}

pub struct Engine {
    pub shared: Arc<Mutex<Shared>>,
    pub orbit: Arc<Mutex<OrbitState>>,
    pub cfg: Config,
    worker: Option<Worker>,
    /// Auto-capture: which satellites' passes to record by themselves (saved in armed.json).
    pub arm: crate::arm::ArmConfig,
    pub arm_run: crate::arm::ArmRun,
    /// write `arm` to armed.json when it changes (the interface; not the command line)
    arm_persist: bool,
    /// a placeholder left behind when the real engine moves on (window closed to the tray):
    /// dropping it must not stop or save anything
    inert: bool,
    /// Overnight scheduler (satellite passes + airband), when running.
    pub sched: Option<crate::sched::Scheduler>,
}

impl Engine {
    pub fn new(cfg: Config) -> Self {
        let mut sh = Shared::default();
        sh.load_stations(&cfg.store_dir());
        sh.tv.load(&cfg.data_dir);
        sh.discoveries.load(&cfg.store_dir());
        sh.ism.load_stations(&cfg.store_dir());
        let e = Self {
            shared: Arc::new(Mutex::new(sh)),
            orbit: Arc::new(Mutex::new(OrbitState::default())),
            cfg,
            worker: None,
            arm: Default::default(),
            arm_run: Default::default(),
            arm_persist: false,
            inert: false,
            sched: None,
        };
        e.reload_orbits(true);
        e
    }

    pub fn reload_orbits(&self, net: bool) {
        let orbit = self.orbit.clone();
        let cfg = self.cfg.clone();
        orbit.lock().loading = true;
        std::thread::spawn(move || {
            let dir = cfg.subdir("tle");
            let mut sats = vec![];
            for info in orbit::SATS {
                match orbit::load_sat(info, &dir, net) {
                    Ok(s) => sats.push(Arc::new(s)),
                    Err(e) => crate::warn!("orbit", "{}: {e}", info.name),
                }
            }
            let obs = Observer { lat: cfg.station_lat, lon: cfg.station_lon, alt_m: cfg.station_alt_m };
            let mut passes: Vec<Pass> = sats.iter().flat_map(|s| s.passes(&obs, chrono::Utc::now() - chrono::Duration::minutes(15), 36, 5.0)).collect();
            passes.sort_by_key(|p| p.aos);
            crate::okay!("orbit", "{} satellite passes predicted (next 36 h, >5° elevation)", passes.len());
            let mut o = orbit.lock();
            o.sats = sats;
            o.passes = passes;
            o.computed_at = Some(Instant::now());
            o.loading = false;
        });
    }

    pub fn active_kind(&self) -> Option<ModeKind> {
        self.worker.as_ref().map(|w| w.kind)
    }

    pub fn is_running(&self, k: ModeKind) -> bool {
        self.active_kind() == Some(k)
    }

    pub fn start(&mut self, p: StartParams) {
        self.stop();
        let kind = p.kind();
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = unbounded();
        let ctx = Ctx { shared: self.shared.clone(), stop: stop.clone(), rx, cfg: self.cfg.clone(), orbit: self.orbit.clone() };
        let shared = self.shared.clone();
        {
            let mut s = shared.lock();
            s.last_error = None;
            s.spectrum.clear();
        }
        crate::info!("engine", "starting {}", kind.name());
        let handle = std::thread::Builder::new()
            .name(format!("mode-{}", kind.name()))
            .spawn(move || {
                let res = match p {
                    StartParams::Spectrum(p) => modes::spectrum::run(ctx, p),
                    StartParams::Sweep(p) => modes::sweep::run(ctx, p),
                    StartParams::Adsb => modes::adsb::run(ctx),
                    StartParams::Weather(p) => modes::weather::run(ctx, p),
                    StartParams::Radio(p) => modes::radio::run(ctx, p),
                    StartParams::Ism(p) => modes::ism::run(ctx, p),
                    StartParams::Data(p) => modes::data::run(ctx, p),
                    StartParams::Tv(p) => modes::tv::run(ctx, p),
                    StartParams::Discover(p) => modes::discover::run(ctx, p),
                };
                let mut s = shared.lock();
                if let Err(e) = res {
                    for (i, line) in format!("{e:#}").lines().enumerate() {
                        if i == 0 { crate::error!("engine", "{} failed: {line}", kind.name()); } else { crate::error!("engine", "{}", line.trim()); }
                    }
                    s.last_error = Some(format!("{e:#}"));
                } else {
                    crate::info!("engine", "{} stopped", kind.name());
                }
                s.active = None;
            })
            .expect("spawn worker");
        self.worker = Some(Worker { kind, stop, tx, handle: Some(handle) });
    }

    pub fn stop(&mut self) {
        if let Some(mut w) = self.worker.take() {
            w.stop.store(true, Ordering::Relaxed);
            if let Some(h) = w.handle.take() {
                let t0 = Instant::now();
                while !h.is_finished() && t0.elapsed() < Duration::from_secs(4) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if h.is_finished() {
                    let _ = h.join();
                } else {
                    crate::warn!("engine", "worker slow to stop; detaching");
                }
            }
        }
    }

    pub fn send(&self, c: Cmd) {
        if let Some(w) = &self.worker {
            let _ = w.tx.send(c);
        }
    }

    /// Housekeeping, call regularly: reap crashed workers, auto-arm pass capture, refresh passes.
    pub fn tick(&mut self) {
        self.shared.lock().discoveries.autosave(&self.cfg.store_dir());
        if let Some(w) = &self.worker {
            if w.handle.as_ref().map(|h| h.is_finished()).unwrap_or(true) {
                self.worker = None;
            }
        }
        // refresh pass predictions every 30 min
        let stale = {
            let o = self.orbit.lock();
            !o.loading && o.computed_at.map(|t| t.elapsed() > Duration::from_secs(1800)).unwrap_or(false)
        };
        if stale {
            self.reload_orbits(true);
        }
        self.tick_arm();
        if let Some(mut s) = self.sched.take() {
            if s.tick(self) { self.sched = Some(s); }
        }
    }

    /// Armed passes: start the capture at AOS (the capture stops itself at LOS), count it when
    /// it ends, disarm after `max_passes`. Paused while the overnight scheduler runs.
    fn tick_arm(&mut self) {
        let active = self.arm.any() && self.sched.is_none();
        self.shared.lock().weather.armed = active;
        if !active { return; }
        if let Some(cur) = self.arm_run.current.clone() {
            if self.is_running(ModeKind::Weather) { return; }
            self.arm_run.current = None;
            self.arm_run.done += 1;
            crate::okay!("sat", "{} pass done ({} recorded while armed)", cur.sat, self.arm_run.done);
            if self.arm.max_passes > 0 && self.arm_run.done >= self.arm.max_passes {
                crate::okay!("sat", "{} pass(es) recorded — auto-capture disarmed", self.arm_run.done);
                self.disarm_all();
                return;
            }
        }
        // a capture started by hand on the Satellites page is left alone
        if self.is_running(ModeKind::Weather) { return; }
        let now = chrono::Utc::now();
        let passes = self.orbit.lock().passes.clone();
        let Some(p) = self.arm_run.due(&self.arm, &passes, now) else { return };
        self.arm_run.started.insert(crate::arm::ArmRun::key(&p));
        let Some(i) = crate::sched::sat_index(&p.sat) else { return };
        crate::okay!("sat", "AOS {} — auto capture (max el {:.0}°, LOS {})", p.sat, p.max_el, p.los.with_timezone(&chrono::Local).format("%H:%M:%S"));
        let params = self.arm.params(i, p.los + chrono::Duration::seconds(10));
        self.arm_run.current = Some(p);
        self.start(StartParams::Weather(params));
    }

    /// Arm what was armed when the app last ran (the interface does this; the command line doesn't).
    pub fn load_arm(&mut self) {
        self.arm_persist = true;
        self.arm = crate::arm::ArmConfig::load(&self.cfg.store_dir());
        if self.arm.any() { crate::okay!("sat", "auto-capture still armed: {}", self.arm.describe()); }
    }

    /// Keep the auto-capture choice for the next start of the app.
    pub fn save_arm(&self) { if self.arm_persist { self.arm.save(&self.cfg.store_dir()); } }

    pub fn set_armed(&mut self, sat: &str, on: bool) {
        self.arm.set(sat, on);
        if on { crate::okay!("sat", "auto-capture armed: {}", self.arm.describe()); } else { crate::info!("sat", "{sat} disarmed"); }
        self.save_arm();
    }

    pub fn set_arm_all(&mut self, on: bool) {
        self.arm.all = on;
        if on {
            self.arm_run.done = 0;
            crate::okay!("sat", "auto-capture armed: {}", self.arm.describe());
        }
        self.save_arm();
    }

    pub fn disarm_all(&mut self) {
        self.arm.all = false;
        self.arm.sats.clear();
        self.arm_run.done = 0;
        self.save_arm();
    }

    /// The next pass auto-capture will record (or the one it records now).
    pub fn arm_next(&self) -> Option<Pass> {
        if !self.arm.any() { return None; }
        self.arm_run.next(&self.arm, &self.orbit.lock().passes, chrono::Utc::now())
    }

    /// Start the overnight scheduler (stops whatever runs now). Armed satellites wait until it ends.
    pub fn start_schedule(&mut self, cfg: crate::sched::SchedConfig, until: Option<chrono::DateTime<chrono::Utc>>) {
        self.stop_schedule();
        self.stop();
        let mut s = crate::sched::Scheduler::new(cfg, until, &self.cfg.store_dir());
        s.calls_before = self.shared.lock().radio.tx_saved.len();
        self.sched = Some(s);
    }

    pub fn stop_schedule(&mut self) {
        if let Some(mut s) = self.sched.take() { s.stop(self); }
    }
}

impl Engine {
    pub fn cfg_data_dir(&self) -> std::path::PathBuf { self.cfg.data_dir.clone() }
}

impl Engine {
    /// An empty engine that does nothing, not even on drop (see `inert`).
    pub fn placeholder(cfg: Config) -> Self {
        Self {
            shared: Arc::new(Mutex::new(Shared::default())), orbit: Arc::new(Mutex::new(OrbitState::default())), cfg,
            worker: None, arm: Default::default(), arm_run: Default::default(), arm_persist: false, inert: true, sched: None,
        }
    }

    /// Something would be lost by quitting: armed satellites, the scheduler, or a capture.
    pub fn busy_in_background(&self) -> bool {
        self.arm.any() || self.sched.is_some() || self.is_running(ModeKind::Weather)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if self.inert { return; }
        self.stop_schedule();
        self.shared.lock().discoveries.save(&self.cfg.store_dir());
        self.stop();
    }
}
