//! wave-scanner — RTL-SDR multi-mode receiver with a hacker-terminal GUI.
#![allow(dead_code)]
#[macro_use]
mod log;
mod map;
mod audio;
mod config;
mod diag;
mod dsp;
mod decoders;
mod engine;
mod modes;
mod msglog;
mod recordings;
mod arm;
mod sched;
mod orbit;
mod sdr;
mod state;
mod survey;
mod tv;
mod ui;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "wave-scanner", version, about = "RTL-SDR multi-mode scanner: spectrum, ADS-B, Meteor-M LRPT, radio, ISM sensors")]
struct Cli {
    /// Use the built-in RF simulator instead of the dongle
    #[arg(long, global = true)]
    sim: bool,
    /// Override station latitude
    #[arg(long, global = true)]
    lat: Option<f64>,
    /// Override station longitude
    #[arg(long, global = true)]
    lon: Option<f64>,
    #[command(subcommand)]
    cmd: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Launch the graphical interface (default)
    Gui {
        /// Open this page: spectrum, scan, inspect, adsb, meteor, radio, ism, data, tv, logs, settings
        #[arg(long)]
        page: Option<String>,
        /// Immediately START the mode of that page
        #[arg(long)]
        start: bool,
        /// Tune here first (MHz); with --page inspect opens Inspect on this signal
        #[arg(long)]
        freq: Option<f64>,
    },
    /// Headless ADS-B: print an aircraft table every 2 s
    Adsb {
        /// Stop after N seconds (0 = run forever)
        #[arg(long, default_value_t = 0)]
        seconds: u64,
    },
    /// Headless DVB-T scan: list the TV multiplexes and channels you receive
    TvScan {
        #[arg(long, default_value_t = 21)]
        from: u32,
        #[arg(long, default_value_t = 48)]
        to: u32,
    },
    /// Predict satellite passes (Meteor, ISS, amateur sats) for your station
    Passes {
        #[arg(long, default_value_t = 24)]
        hours: i64,
        #[arg(long, default_value_t = 10.0)]
        min_el: f64,
    },
    /// Decode an APT .wav recording into a PNG
    AptDecode { input: PathBuf, output: PathBuf },
    /// Run SatDump on a recorded Meteor baseband (.cs16)
    MeteorDecode {
        input: PathBuf,
        #[arg(long, default_value_t = 72000)]
        baud: u32,
    },
    /// Check external tools and try opening the dongle
    Check,
    /// Wait for the next pass(es) of a satellite, record them (Doppler-corrected) and decode
    /// Meteor with SatDump — the headless version of the Satellites page's arm button
    RecordPass {
        /// satellite name as in `passes`, e.g. "METEOR-M2 3", ISS, SO-50
        sat: String,
        /// downlink in MHz (default: the satellite's first frequency)
        #[arg(long)]
        freq: Option<f64>,
        /// only passes at least this high (degrees)
        #[arg(long, default_value_t = 15.0)]
        min_el: f64,
        /// how many passes to record before exiting
        #[arg(long, default_value_t = 1)]
        count: u32,
        /// fixed tuner gain in dB for the recording (default: the configured gain)
        #[arg(long)]
        gain: Option<f32>,
    },
    /// Overnight scheduler: record every good satellite pass, scan + record the airband in between.
    /// Leave it running (or install it as a systemd user service); Ctrl-C stops it cleanly.
    Schedule {
        /// stop at this local time ("07:00"), after a duration ("8h", "90m"), or never (default)
        #[arg(long)]
        until: Option<String>,
        /// satellites, comma separated (default: the saved list, e.g. "METEOR-M2 3,METEOR-M2 4,ISS,SO-50")
        #[arg(long, value_delimiter = ',')]
        sats: Option<Vec<String>>,
        /// only passes at least this high (degrees)
        #[arg(long)]
        min_el: Option<f64>,
        /// don't scan the airband between passes
        #[arg(long)]
        no_airband: bool,
        /// fixed tuner gain in dB (default 40)
        #[arg(long)]
        gain: Option<f32>,
        /// airband scanner volume 0–1 (default 0 = silent)
        #[arg(long)]
        volume: Option<f32>,
        /// only print the plan for the next 12 h (or until --until) and exit
        #[arg(long)]
        dry_run: bool,
        /// also save these options as the defaults (used by the Recordings page too)
        #[arg(long)]
        save: bool,
    },
    /// Record raw IQ from the dongle (.cu8 + .json metadata + .txt report + .png spectrum)
    Capture(sdr::capture::CaptureArgs),
    /// Unattended tour of the Madrid bands (aircraft, airband, PMR, ham, data, sensors, FM) → report.md
    Survey(survey::SurveyArgs),
    /// Analyse a raw IQ capture (.cu8): levels, clipping, noise floor, carriers, verdict
    IqAnalyse {
        input: PathBuf,
        /// centre frequency in MHz (only needed without the .json sidecar)
        #[arg(long)]
        freq: Option<f64>,
        /// sample rate in MS/s (only needed without the .json sidecar)
        #[arg(long)]
        rate: Option<f64>,
        /// also demodulate this frequency (MHz) to a WAV next to the capture
        #[arg(long)]
        listen: Option<f64>,
        /// demodulator for --listen: wfm, nfm or am (add +nr for noise reduction, e.g. am+nr)
        #[arg(long, default_value = "nfm")]
        demod: String,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let mut cfg = config::Config::load();
    if cli.sim { cfg.simulate = true; }
    if let Some(v) = cli.lat { cfg.station_lat = v; }
    if let Some(v) = cli.lon { cfg.station_lon = v; }
    let _ = std::fs::create_dir_all(&cfg.data_dir);
    log::set_file(&cfg.data_dir.join("logs").join("latest.log"));

    match cli.cmd.unwrap_or(Command::Gui { page: None, start: false, freq: None }) {
        Command::Gui { page, start, freq } => {
            let opts = eframe::NativeOptions {
                viewport: eframe::egui::ViewportBuilder::default()
                    .with_title("WAVE//SCANNER")
                    .with_app_id("wave-scanner")
                    .with_inner_size([1480.0, 920.0])
                    .with_min_inner_size([1100.0, 700.0]),
                ..Default::default()
            };
            // Closing the window while something is armed keeps the app in the tray (see
            // ui/tray.rs): the engine comes back here, runs without a window until the tray
            // says Show (a new window on the same engine) or Quit.
            let mut engine: Option<Box<engine::Engine>> = None;
            let mut first = true;
            loop {
                let (cfg, page, e, opts) = (cfg.clone(), page.clone(), engine.take(), opts.clone());
                eframe::run_native("wave-scanner", opts, Box::new(move |cc| {
                    let mut app = ui::app::App::new(cc, cfg, e);
                    if first { app.open(page.as_deref(), start, freq); }
                    Ok(Box::new(app))
                }))
                .map_err(|e| anyhow::anyhow!("GUI error: {e}"))?;
                first = false;
                let Some(mut eng) = ui::tray::HANDOFF.lock().take() else { break };
                let mut bg = ui::tray::Background::start(&mut eng, None, true);
                let exit = bg.exit_rx.recv();
                bg.shutdown();
                match exit {
                    Ok(ui::tray::Exit::Show) => engine = Some(eng),
                    _ => { crate::okay!("tray", "quit"); break; }
                }
            }
        }
        Command::Adsb { seconds } => {
            log::set_echo(true);
            let mut eng = engine::Engine::new(cfg.clone());
            eng.start(modes::StartParams::Adsb);
            let t0 = std::time::Instant::now();
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                eng.tick();
                if eng.active_kind().is_none() { anyhow::bail!("ADS-B worker stopped (see errors above)"); }
                let s = eng.shared.lock();
                let mut v: Vec<_> = s.adsb.aircraft.values().collect();
                v.sort_by_key(|a| a.icao);
                println!("\n── {} aircraft  {:.0} msg/s ───────────────────────────────────────", v.len(), s.adsb.rate_msgs);
                println!("{:<7} {:<8} {:>6} {:>4} {:>4} {:>6} {:>10} {:>10} {:>6}", "ICAO", "CALL", "ALT", "GS", "TRK", "V/S", "LAT", "LON", "DIST");
                for a in v {
                    println!(
                        "{:06X}  {:<8} {:>6} {:>4} {:>4} {:>6} {:>10} {:>10} {:>6}",
                        a.icao, a.callsign,
                        a.alt_ft.map(|x| x.to_string()).unwrap_or_default(),
                        a.gs_kt.map(|x| format!("{x:.0}")).unwrap_or_default(),
                        a.track.map(|x| format!("{x:.0}")).unwrap_or_default(),
                        a.vrate.map(|x| x.to_string()).unwrap_or_default(),
                        a.lat.map(|x| format!("{x:.4}")).unwrap_or_default(),
                        a.lon.map(|x| format!("{x:.4}")).unwrap_or_default(),
                        a.dist_km.map(|x| format!("{x:.0}km")).unwrap_or_default(),
                    );
                }
                drop(s);
                if seconds > 0 && t0.elapsed().as_secs() >= seconds { break; }
            }
            eng.stop();
        }
        Command::TvScan { from, to } => {
            log::set_echo(true);
            let mut eng = engine::Engine::new(cfg.clone());
            eng.start(modes::StartParams::Tv(modes::tv::Params { action: modes::tv::Action::Scan { from, to } }));
            // wait for the worker thread itself to finish (opening a real dongle takes ~1 s)
            while eng.active_kind().is_some() {
                std::thread::sleep(std::time::Duration::from_millis(250));
                eng.tick();
            }
            eng.stop();
            let s = eng.shared.lock();
            if let Some(e) = &s.last_error { anyhow::bail!("{e}"); }
            for m in s.tv.muxes.values().filter(|m| m.locked && (from..=to).contains(&m.ch)) {
                println!("\nUHF {} · {:.0} MHz · {} · {} · {}", m.ch, m.freq_hz as f64 / 1e6, m.cnr_db.map(|c| format!("CNR {c:.1} dB")).unwrap_or_default(),
                    m.params.clone().unwrap_or_default(), m.network.clone().unwrap_or_default());
                for sv in &m.services {
                    println!("  {:>4}  {:<24} {:<16} {:<22} {}", sv.lcn.map(|l| l.to_string()).unwrap_or_default(), sv.label(), sv.type_name(), sv.codecs(),
                        sv.now.as_ref().map(|e| e.name.clone()).unwrap_or_default());
                }
            }
        }
        Command::Passes { hours, min_el } => {
            log::set_echo(true);
            let obs = orbit::Observer { lat: cfg.station_lat, lon: cfg.station_lon, alt_m: cfg.station_alt_m };
            let mut all = vec![];
            for info in orbit::SATS {
                match orbit::load_sat(info, &cfg.subdir("tle"), true) {
                    Ok(sat) => all.extend(sat.passes(&obs, chrono::Utc::now(), hours, min_el)),
                    Err(e) => eprintln!("{}: {e}", info.name),
                }
            }
            all.sort_by_key(|p| p.aos);
            println!("Satellite passes for {:.4}, {:.4} (next {hours} h, ≥{min_el}°):", obs.lat, obs.lon);
            println!("{:<12} {:<20} {:<10} {:>6} {:>9}", "SAT", "AOS (local)", "LOS", "MAX", "DIR");
            for p in all {
                println!(
                    "{:<12} {:<20} {:<10} {:>5.0}° {:>4}→{:<4}",
                    p.sat.replace("METEOR-", ""),
                    p.aos.with_timezone(&chrono::Local).format("%a %d %H:%M:%S"),
                    p.los.with_timezone(&chrono::Local).format("%H:%M:%S"),
                    p.max_el, orbit::compass(p.aos_az), orbit::compass(p.los_az)
                );
            }
        }
        Command::AptDecode { input, output } => {
            let (w, h) = modes::apt::decode_wav(&input, &output)?;
            println!("decoded {w}×{h} → {}", output.display());
        }
        Command::MeteorDecode { input, baud } => {
            log::set_echo(true);
            let shared = std::sync::Arc::new(parking_lot::Mutex::new(state::Shared::default()));
            modes::weather::spawn_satdump(&cfg, &shared, &input, baud);
            std::thread::sleep(std::time::Duration::from_millis(300));
            while shared.lock().weather.decoding {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
        Command::Capture(a) => {
            log::set_echo(true);
            for p in sdr::capture::run(&cfg, &a)? {
                print!("\n{}\n{}", p.display(), std::fs::read_to_string(p.with_extension("txt")).unwrap_or_default());
            }
        }
        Command::Survey(a) => {
            log::set_echo(true);
            let p = survey::run(&cfg, &a)?;
            if !a.list { print!("\n{}", std::fs::read_to_string(&p).unwrap_or_default()); }
        }
        Command::IqAnalyse { input, freq, rate, listen, demod } => {
            print!("{}", sdr::capture::analyse(&input, freq, rate)?);
            if let Some(f) = listen {
                let (wav, note) = sdr::capture::listen(&input, f, &demod)?;
                println!("listen {f:.4} MHz {demod}: {note}\n  → {}", wav.display());
            }
        }
        Command::RecordPass { sat, freq, min_el, count, gain } => {
            log::set_echo(true);
            let norm = |x: &str| x.to_lowercase().replace([' ', '-'], "");
            let i = orbit::SATS.iter().position(|s| norm(s.name) == norm(&sat))
                .ok_or_else(|| anyhow::anyhow!("unknown satellite {sat:?}; known: {}", orbit::SATS.iter().map(|s| s.name).collect::<Vec<_>>().join(", ")))?;
            let info = &orbit::SATS[i];
            let mut cfg = cfg.clone();
            if gain.is_some() { cfg.gain_db = gain; }
            let mut eng = engine::Engine::new(cfg.clone());
            // the engine's auto-capture does the waiting: AOS → record → LOS, `count` times
            eng.arm = arm::ArmConfig { sats: vec![info.name.to_string()], min_el, max_passes: count, ..Default::default() };
            if let Some(f) = freq { eng.arm.freqs.insert(info.name.to_string(), f); }
            let mut last_note = std::time::Instant::now() - std::time::Duration::from_secs(3600);
            let mut was_running = false;
            let mut done = 0;
            loop {
                if let Some(p) = eng.arm_next() {
                    if last_note.elapsed().as_secs() >= 600 {
                        last_note = std::time::Instant::now();
                        println!("next {} pass: {} → {} (max {:.0}°)", info.name, p.aos.with_timezone(&chrono::Local).format("%H:%M:%S"), p.los.with_timezone(&chrono::Local).format("%H:%M:%S"), p.max_el);
                    }
                }
                eng.tick();
                let running = eng.is_running(state::ModeKind::Weather);
                if was_running && !running {
                    done += 1;
                    if let Some(e) = &eng.shared.lock().last_error { eprintln!("capture failed: {e}"); }
                }
                was_running = running;
                // the engine disarms itself after `count` passes
                if !eng.arm.any() || done >= count { break; }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            eng.arm = Default::default();
            // let SatDump finish
            std::thread::sleep(std::time::Duration::from_secs(2));
            while eng.shared.lock().weather.decoding { std::thread::sleep(std::time::Duration::from_secs(1)); }
            println!("done: {done} pass(es) recorded");
        }
        Command::Schedule { until, sats, min_el, no_airband, gain, volume, dry_run, save } => {
            log::set_echo(true);
            let mut sc = cfg.schedule.clone();
            if let Some(v) = sats {
                for n in &v {
                    if sched::sat_index(n).is_none() {
                        anyhow::bail!("unknown satellite {n:?}; known: {}", orbit::SATS.iter().map(|s| s.name).collect::<Vec<_>>().join(", "));
                    }
                }
                sc.sats = v;
            }
            if let Some(v) = min_el { sc.min_el = v; }
            if no_airband { sc.airband = false; }
            if let Some(v) = gain { sc.gain_db = v; }
            if let Some(v) = volume { sc.volume = v.clamp(0.0, 1.0); }
            if save {
                let mut c = config::Config::load();
                c.schedule = sc.clone();
                c.save()?;
                println!("saved as defaults in {}", config::Config::path().display());
            }
            let end = match until.as_deref() {
                Some(u) => Some(sched::parse_until(u, chrono::Local::now()).ok_or_else(|| anyhow::anyhow!("--until: use 07:00, 8h, 90m or an RFC 3339 time"))?),
                None => None,
            };
            let mut eng = engine::Engine::new(cfg.clone());
            let t0 = std::time::Instant::now();
            while eng.orbit.lock().loading && t0.elapsed().as_secs() < 60 { std::thread::sleep(std::time::Duration::from_millis(200)); }
            let now = chrono::Utc::now();
            let plan_end = end.unwrap_or(now + chrono::Duration::hours(12)).min(now + chrono::Duration::hours(36));
            println!("satellites {} · min {:.0}° · airband {} · gain {:.0} dB", sc.sats.join(", "), sc.min_el, if sc.airband { format!("{:.0}–{:.0} MHz", sc.airband_start_mhz, sc.airband_end_mhz) } else { "off".into() }, sc.gain_db);
            println!("plan until {}:", plan_end.with_timezone(&chrono::Local).format("%a %H:%M"));
            for st in sched::timeline(now, plan_end, &eng.orbit.lock().passes, &sc) { println!("  {}", st.describe()); }
            if dry_run { return Ok(()); }
            static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            extern "C" fn on_signal(_: libc::c_int) { STOP.store(true, std::sync::atomic::Ordering::Relaxed); }
            unsafe {
                libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
                libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
            }
            println!("running — recordings go to {} (Ctrl-C to stop)", cfg.data_dir.display());
            eng.start_schedule(sc, end);
            let mut last = String::new();
            let mut last_print = std::time::Instant::now();
            while eng.sched.is_some() && !STOP.load(std::sync::atomic::Ordering::Relaxed) {
                eng.tick();
                if let Some(s) = &eng.sched {
                    let changed = s.status.split(" · ").next() != last.split(" · ").next();
                    if changed || last_print.elapsed().as_secs() >= 600 {
                        println!("{} {}", chrono::Local::now().format("%H:%M:%S"), s.status);
                        last = s.status.clone();
                        last_print = std::time::Instant::now();
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            eng.stop_schedule();
            // let SatDump finish a Meteor decode that is still running
            while eng.shared.lock().weather.decoding { std::thread::sleep(std::time::Duration::from_secs(1)); }
        }
        Command::Check => {
            log::set_echo(true);
            for (n, what, p, hint) in ui::app::check_tools(&cfg) {
                match p {
                    Some(p) => println!("[ OK ] {n:<10} {} ({what})", p.display()),
                    None => println!("[MISS] {n:<10} {what} → {hint}"),
                }
            }
            println!("\n{}", diag::report());
            println!("opening source…");
            match sdr::open(&cfg, 100_000_000, 2_048_000) {
                Ok(mut s) => {
                    let mut b = vec![];
                    s.read(&mut b, 262_144)?;
                    println!("[ OK ] {} — read {} samples, power {:.1} dBFS", s.describe(), b.len(), dsp::power_db(&b));
                }
                Err(e) => println!("[FAIL] {e:#}"),
            }
        }
    }
    Ok(())
}
