//! System tray icon (StatusNotifierItem: waybar, KDE, GNOME with the AppIndicator extension)
//! and the background ticker.
//!
//! The icon is a small satellite: green while auto-capture is armed or the overnight scheduler
//! runs, grey otherwise. Its tooltip says what is armed and the next pass; its menu shows the
//! window, disarms, stops the scheduler or quits.
//!
//! Closing the window while something is armed (or the scheduler or a capture runs) keeps the
//! app in the tray: the window's `on_exit` hands the engine over through `HANDOFF`, `main`
//! keeps ticking it here without a window, and "Show" (or a left click on the icon) opens a
//! new window on the same engine. "Quit" in the tray menu really quits.
//!
//! The ticker: the engine's tick (which starts armed captures at AOS and drives the scheduler)
//! normally runs from the interface's frame. A window on a hidden workspace or minimised gets
//! no frames on Wayland, so armed passes would be missed. This thread ticks the engine whenever
//! the interface hasn't done so for a while. Both sides take `frame_lock` while they touch the
//! engine, so they never touch it at the same time.
use crate::engine::Engine;
use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Show,
    DisarmAll,
    StopScheduler,
    Quit,
}

/// What the tray asks `main` to do while there is no window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Exit {
    Show,
    Quit,
}

/// The engine, on its way from a closed window back to `main` (kept running in the tray).
pub static HANDOFF: Mutex<Option<Box<Engine>>> = Mutex::new(None);
/// "Quit" was chosen in the tray: closing the window must not keep the app in the tray.
static QUIT: AtomicBool = AtomicBool::new(false);
pub fn quit_requested() -> bool { QUIT.load(Ordering::Relaxed) }

#[derive(Clone, Debug, Default, PartialEq)]
struct Status {
    /// armed or the scheduler runs: the icon is green
    on: bool,
    sched: bool,
    armed: bool,
    lines: Vec<String>,
}

fn status_of(eng: &Engine) -> Status {
    let mut lines = vec![];
    let sched = eng.sched.is_some();
    if let Some(s) = &eng.sched {
        lines.push(format!("Overnight scheduler: {}", s.status));
    }
    let armed = eng.arm.any();
    if armed {
        lines.push(format!("Armed: {}", eng.arm.describe()));
        if !sched {
            match eng.arm_next() {
                Some(p) if p.aos <= chrono::Utc::now() => lines.push(format!("Recording {} now", p.sat)),
                Some(p) => lines.push(format!("Next: {} at {} (max {:.0}°)", p.sat, p.aos.with_timezone(&chrono::Local).format("%a %H:%M"), p.max_el)),
                None => lines.push("No armed pass in the next 36 h".into()),
            }
        }
    }
    if !armed && !sched { lines.push("Nothing armed".into()); }
    Status { on: armed || sched, sched, armed, lines }
}

/// A 32×32 ARGB satellite: body, two solar panels, a dish.
pub fn satellite_icon(on: bool) -> ksni::Icon {
    const N: usize = 32;
    let (main, dark) = if on { ([61u8, 220, 151], [30u8, 130, 88]) } else { ([150u8, 158, 168], [90u8, 96, 104]) };
    let mut px = vec![[0u8; 4]; N * N];
    let mut put = |x: i32, y: i32, c: [u8; 3]| {
        if (0..N as i32).contains(&x) && (0..N as i32).contains(&y) { px[y as usize * N + x as usize] = [255, c[0], c[1], c[2]]; }
    };
    // rotated 45°: work in (u, v) along the satellite's axes
    for y in 0..N as i32 {
        for x in 0..N as i32 {
            let (fx, fy) = (x as f32 + 0.5 - 16.0, y as f32 + 0.5 - 16.0);
            let u = (fx + fy) * std::f32::consts::FRAC_1_SQRT_2;
            let v = (fx - fy) * std::f32::consts::FRAC_1_SQRT_2;
            let body = u.abs() <= 4.0 && v.abs() <= 4.0;
            let panel = (6.0..=15.5).contains(&u.abs()) && v.abs() <= 3.6;
            let strut = (4.0..6.0).contains(&u.abs()) && v.abs() <= 0.8;
            let panel_line = panel && ((u.abs() - 6.0) % 3.2 < 0.7 || v.abs() < 0.5);
            // dish on the body's top-right side, pointing away
            let dv = v - 6.5;
            let dish = (dv * dv + u * u * 0.6) <= 9.0 && dv >= 0.0 && (dv * dv + u * u * 0.6) >= 3.0;
            if body || strut || dish { put(x, y, main); }
            if panel { put(x, y, if panel_line { main } else { dark }); }
        }
    }
    ksni::Icon { width: N as i32, height: N as i32, data: px.into_iter().flatten().collect() }
}

struct Tray {
    status: Status,
    tx: Sender<Action>,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String { "wave-scanner".into() }
    fn title(&self) -> String { "wave-scanner".into() }
    fn category(&self) -> ksni::Category { ksni::Category::ApplicationStatus }
    fn status(&self) -> ksni::Status { if self.status.on { ksni::Status::Active } else { ksni::Status::Passive } }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> { vec![satellite_icon(self.status.on)] }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: "wave-scanner".into(), description: self.status.lines.join("\n"), ..Default::default() }
    }
    fn activate(&mut self, _x: i32, _y: i32) { let _ = self.tx.send(Action::Show); }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let mut v: Vec<ksni::MenuItem<Self>> = self.status.lines.iter().map(|l| StandardItem { label: l.clone(), enabled: false, ..Default::default() }.into()).collect();
        v.push(MenuItem::Separator);
        v.push(StandardItem { label: "Show wave-scanner".into(), activate: Box::new(|t: &mut Self| { let _ = t.tx.send(Action::Show); }), ..Default::default() }.into());
        if self.status.armed {
            v.push(StandardItem { label: "Disarm all satellites".into(), activate: Box::new(|t: &mut Self| { let _ = t.tx.send(Action::DisarmAll); }), ..Default::default() }.into());
        }
        if self.status.sched {
            v.push(StandardItem { label: "Stop overnight scheduler".into(), activate: Box::new(|t: &mut Self| { let _ = t.tx.send(Action::StopScheduler); }), ..Default::default() }.into());
        }
        v.push(MenuItem::Separator);
        v.push(StandardItem { label: "Quit".into(), icon_name: "application-exit".into(), activate: Box::new(|t: &mut Self| { let _ = t.tx.send(Action::Quit); }), ..Default::default() }.into());
        v
    }
}

fn show(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

/// The engine pointer handed to the ticker thread.
struct EnginePtr(*mut Engine);
// SAFETY: the engine is only touched with `frame_lock` held (by the interface and by the
// ticker), and the ticker is stopped before the engine is dropped (`Background::shutdown`).
unsafe impl Send for EnginePtr {}

pub struct Background {
    /// held by whoever touches the engine
    pub frame_lock: Arc<Mutex<()>>,
    /// when the interface last ticked the engine
    pub ui_tick: Arc<Mutex<Instant>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    /// the icon is up (a StatusNotifierItem host took it)
    tray_ok: Arc<AtomicBool>,
    /// Show / Quit from the tray when there is no window (`ctx` was None)
    pub exit_rx: Receiver<Exit>,
}

impl Background {
    /// Start the ticker and the tray icon. `engine` must stay where it is (boxed) until
    /// `shutdown` has returned. `ctx`: the window, or None when running in the tray only.
    pub fn start(engine: &mut Engine, ctx: Option<egui::Context>, tray: bool) -> Self {
        let frame_lock = Arc::new(Mutex::new(()));
        let ui_tick = Arc::new(Mutex::new(Instant::now()));
        let stop = Arc::new(AtomicBool::new(false));
        let ptr = EnginePtr(engine as *mut Engine);
        let (tx, rx) = unbounded();
        let (exit_tx, exit_rx) = unbounded();
        let tray_ok = Arc::new(AtomicBool::new(false));
        let (fl, ut, st, ok) = (frame_lock.clone(), ui_tick.clone(), stop.clone(), tray_ok.clone());
        let handle = std::thread::Builder::new().name("ticker".into()).spawn(move || {
            let ptr = ptr;
            run(ptr, fl, ut, st, ctx, tx, rx, tray, ok, exit_tx);
        }).ok();
        Self { frame_lock, ui_tick, stop, handle, tray_ok, exit_rx }
    }

    pub fn tray_ok(&self) -> bool { self.tray_ok.load(Ordering::Relaxed) }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() { let _ = h.join(); }
    }
}

impl Drop for Background {
    fn drop(&mut self) { self.shutdown(); }
}

#[allow(clippy::too_many_arguments)]
fn run(ptr: EnginePtr, frame_lock: Arc<Mutex<()>>, ui_tick: Arc<Mutex<Instant>>, stop: Arc<AtomicBool>, ctx: Option<egui::Context>, tx: Sender<Action>, rx: Receiver<Action>, tray: bool, tray_ok: Arc<AtomicBool>, exit_tx: Sender<Exit>) {
    use ksni::blocking::TrayMethods;
    let mut handle = None;
    let mut last = Status::default();
    if tray {
        let st = { let _g = frame_lock.lock(); status_of(unsafe { &*ptr.0 }) };
        match (Tray { status: st.clone(), tx: tx.clone() }).spawn() {
            Ok(h) => { handle = Some(h); last = st; tray_ok.store(true, Ordering::Relaxed); }
            Err(e) => crate::warn!("tray", "no tray icon: {e} (needs a StatusNotifierItem host, e.g. waybar's tray)"),
        }
    }
    let mut quit_at: Option<Instant> = None;
    let mut n = 0u64;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(250));
        n += 1;
        let _g = frame_lock.lock();
        // SAFETY: see EnginePtr
        let eng = unsafe { &mut *ptr.0 };
        while let Ok(a) = rx.try_recv() {
            match (a, &ctx) {
                (Action::DisarmAll, _) => { eng.disarm_all(); crate::info!("tray", "auto-capture disarmed"); }
                (Action::StopScheduler, _) => eng.stop_schedule(),
                (Action::Show, Some(ctx)) => show(ctx),
                (Action::Quit, Some(ctx)) => {
                    QUIT.store(true, Ordering::Relaxed);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    quit_at = Some(Instant::now());
                }
                (Action::Show, None) => { let _ = exit_tx.send(Exit::Show); }
                (Action::Quit, None) => { QUIT.store(true, Ordering::Relaxed); let _ = exit_tx.send(Exit::Quit); }
            }
            if let Some(c) = &ctx { c.request_repaint(); }
        }
        // the window got no frame to close itself in (hidden on Wayland): tidy up and exit
        if quit_at.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) {
            eng.stop_schedule();
            eng.stop();
            eng.shared.lock().discoveries.save(&eng.cfg.store_dir());
            std::process::exit(0);
        }
        if ui_tick.lock().elapsed() > Duration::from_millis(1500) { eng.tick(); }
        if n % 4 == 0 {
            if let Some(h) = &handle {
                let st = status_of(eng);
                if st != last {
                    last = st.clone();
                    h.update(|t: &mut Tray| t.status = st);
                }
            }
        }
    }
    if let Some(h) = handle { h.shutdown().wait(); }
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_is_32_square_and_changes_colour() {
        let on = super::satellite_icon(true);
        let off = super::satellite_icon(false);
        assert_eq!(on.data.len(), 32 * 32 * 4);
        assert_ne!(on.data, off.data);
        let opaque = on.data.chunks(4).filter(|p| p[0] == 255).count();
        assert!(opaque > 150 && opaque < 900, "{opaque}");
    }
}
