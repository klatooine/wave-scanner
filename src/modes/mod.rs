//! Mode workers. Exactly one runs at a time, since there is a single antenna/dongle.
pub mod acdb;
pub mod adsb;
pub mod adsb_codec;
pub mod adsb_info;
pub mod apt;
pub mod atc;
pub mod data;
pub mod discover;
pub mod ism;
pub mod radio;
pub mod satrec;
pub mod scanplan;
pub mod spectrum;
pub mod sweep;
pub mod tv;
pub mod weather;
#[cfg(test)]
pub mod testutil;

use crate::config::Config;
use crate::state::{ActiveInfo, ModeKind, Shared};
use crossbeam_channel::Receiver;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Demod {
    Wfm,
    Nfm,
    Am,
}

impl Demod {
    pub fn name(self) -> &'static str {
        match self { Demod::Wfm => "WFM", Demod::Nfm => "NFM", Demod::Am => "AM" }
    }
}

#[derive(Clone, Debug)]
pub struct ScanCfg {
    pub start_hz: f64,
    pub end_hz: f64,
    pub step_hz: f64,
    /// skip channels whose signal is digital (DMR, dPMR, data) — only stop for voice
    pub voice_only: bool,
}

/// Spectrum analyzer listening mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listen {
    Off,
    /// pick WFM / AM / NFM from the band and measured bandwidth
    Auto,
    Fixed(Demod),
}

/// Live commands from the UI to the running worker.
#[derive(Clone, Debug)]
pub enum Cmd {
    Tune(f64),
    Gain(Option<f32>),
    Demod(Demod),
    Squelch(f32),
    Volume(f32),
    Scan(Option<ScanCfg>),
    /// Spectrum analyzer: inspect the carrier at this frequency (None = close)
    Inspect(Option<f64>),
    /// Spectrum: automatically cycle the analyzer over broadcast FM carriers to read RDS names
    AutoId(bool),
    /// Band sweep: pause between full sweeps (seconds)
    Interval(f32),
    /// Spectrum analyzer: listen to the inspected signal
    Listen(Listen),
    /// TV: play this service in the external player (None = stop)
    TvPlay(Option<u16>),
    /// TV: record this service to a .ts file (None = stop)
    TvRecord(Option<u16>),
    /// TV: show this service inside the app (None = stop)
    TvView(Option<u16>),
    /// Radio: record what you hear to a WAV file
    Record(bool),
    /// Radio scanner: leave the current channel now (lockout = never stop here again this session)
    ScanSkip { lockout: bool },
    /// Radio scanner: continue from where it was paused (tuning by hand pauses it)
    ScanResume,
}

#[derive(Clone, Debug)]
pub enum StartParams {
    Spectrum(spectrum::Params),
    Sweep(sweep::Params),
    Adsb,
    Weather(weather::Params),
    Radio(radio::Params),
    Ism(ism::Params),
    Data(data::Params),
    Tv(tv::Params),
    Discover(discover::Params),
}

impl StartParams {
    pub fn kind(&self) -> ModeKind {
        match self {
            StartParams::Spectrum(_) => ModeKind::Spectrum,
            StartParams::Sweep(_) => ModeKind::Sweep,
            StartParams::Adsb => ModeKind::Adsb,
            StartParams::Weather(_) => ModeKind::Weather,
            StartParams::Radio(_) => ModeKind::Radio,
            StartParams::Ism(_) => ModeKind::Ism,
            StartParams::Data(_) => ModeKind::Data,
            StartParams::Tv(_) => ModeKind::Tv,
            StartParams::Discover(_) => ModeKind::Spectrum,
        }
    }
}

pub struct Ctx {
    pub shared: Arc<Mutex<Shared>>,
    pub stop: Arc<AtomicBool>,
    pub rx: Receiver<Cmd>,
    pub cfg: Config,
    pub orbit: Arc<Mutex<crate::engine::OrbitState>>,
}

impl Ctx {
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    pub fn set_active(&self, kind: ModeKind, center: f64, rate: f64, source: String, detail: String) {
        self.shared.lock().active = Some(ActiveInfo { kind, started: Instant::now(), center_hz: center, sample_rate: rate, source, detail });
    }
    pub fn update_active(&self, f: impl FnOnce(&mut ActiveInfo)) {
        if let Some(a) = self.shared.lock().active.as_mut() {
            f(a);
        }
    }
    pub fn publish_spectrum(&self, row: Vec<f32>, center: f64, span: f64) {
        let row = crate::dsp::decimate_row(&row, 2048);
        self.shared.lock().spectrum.push(row, center, span);
    }
}

/// Spawn an external tool, killing it when the worker stops. Lines of stdout go to `on_line`.
pub fn run_child(
    ctx: &Ctx,
    src: &str,
    mut cmd: std::process::Command,
    mut on_line: impl FnMut(&str),
) -> anyhow::Result<()> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::sdr::die_with_parent(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("cannot start {src}: {e}"))?;
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let srcs = src.to_string();
    let tail = crate::diag::Tail::default();
    let t2 = tail.clone();
    crate::info!(src, "running {:?}", cmd);
    std::thread::spawn(move || {
        for l in BufReader::new(err).lines().map_while(Result::ok) {
            let l = l.trim().to_string();
            if !l.is_empty() {
                t2.push(&l);
                crate::log::log(crate::log::Level::Debug, &srcs, l);
            }
        }
    });
    let (tx, rx) = crossbeam_channel::unbounded::<String>();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    loop {
        if ctx.stopped() {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(());
        }
        match rx.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(l) => on_line(&l),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if let Ok(Some(st)) = child.try_wait() {
                    while let Ok(l) = rx.try_recv() {
                        on_line(&l);
                    }
                    if st.success() {
                        return Ok(());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    anyhow::bail!("{}", crate::diag::failure(src, &st.to_string(), &tail));
                }
            }
            Err(_) => {
                let st = child.wait()?;
                if !st.success() && !ctx.stopped() {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    anyhow::bail!("{}", crate::diag::failure(src, &st.to_string(), &tail));
                }
                return Ok(());
            }
        }
    }
}
