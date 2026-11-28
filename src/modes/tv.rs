//! DVB-T TV: scan UHF channels for multiplexes, list their channels (SDT/NIT/EIT) and
//! watch one by piping its transport stream to mpv / ffplay / VLC.
use super::{Cmd, Ctx};
use crate::state::{ModeKind, TvLive, TvMux};
use crate::tv::rtl::{self, Status};
use crate::tv::ts::{self, Demux, ProgramFilter, Service};
use anyhow::Result;
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::time::{Duration, Instant};

const SRC: &str = "tv";

#[derive(Clone, Debug)]
pub enum Action {
    /// scan UHF channels from..=to
    Scan { from: u32, to: u32 },
    /// stay on one channel; optionally view (in app), play (external) or record a service right away
    Watch { ch: u32, view: Option<u16>, play: Option<u16>, rec: Option<u16> },
}

#[derive(Clone, Debug)]
pub struct Params {
    pub action: Action,
}

trait Front {
    fn tune(&mut self, hz: u32) -> Result<()>;
    fn status(&mut self) -> Result<Status>;
    fn read(&mut self, buf: &mut [u8]) -> Result<usize>;
    fn snapshot(&self) -> String { String::new() }
    fn next_ts_variant(&mut self) -> Option<String> { None }
    /// called once tuned for watching (not while scanning)
    fn prepare_watch(&mut self) {}
}

impl Front for rtl::Tv {
    fn tune(&mut self, hz: u32) -> Result<()> { rtl::Tv::tune(self, hz) }
    fn status(&mut self) -> Result<Status> { rtl::Tv::status(self) }
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> { rtl::Tv::read(self, buf) }
    fn snapshot(&self) -> String { rtl::Tv::snapshot(self) }
    fn next_ts_variant(&mut self) -> Option<String> { rtl::Tv::next_ts_variant(self) }
}

pub fn run(ctx: Ctx, p: Params) -> Result<()> {
    let (mut fe, src): (Box<dyn Front>, String) = if ctx.cfg.simulate {
        (Box::new(SimTv::new(ctx.cfg.store_dir())), "simulator".into())
    } else {
        crate::sdr::rtltcp::kill_stale(&ctx.cfg);
        let tv = rtl::Tv::open(ctx.cfg.device_index, ctx.cfg.gain_db)?;
        let s = format!("{} · {} · DVB-T", tv.name, tv.tuner);
        (Box::new(tv), s)
    };
    crate::okay!(SRC, "demodulator in DVB-T mode ({src})");
    match p.action {
        Action::Scan { from, to } => scan(&ctx, fe.as_mut(), &src, from, to),
        Action::Watch { ch, view, play, rec } => watch(&ctx, fe.as_mut(), &src, ch, view, play, rec),
    }
}

fn wait_lock(ctx: &Ctx, fe: &mut dyn Front, max: Duration) -> Result<Status> {
    let t0 = Instant::now();
    let mut best = Status::default();
    while t0.elapsed() < max && !ctx.stopped() {
        let st = fe.status()?;
        if st.locked { return Ok(st); }
        if st.fsm >= best.fsm { best = st; }
        std::thread::sleep(Duration::from_millis(60));
    }
    Ok(best)
}

fn scan(ctx: &Ctx, fe: &mut dyn Front, src: &str, from: u32, to: u32) -> Result<()> {
    let chans: Vec<u32> = (from..=to).collect();
    let n = chans.len();
    let (lo, hi) = (rtl::uhf_hz(from) as f64 - 4e6, rtl::uhf_hz(to) as f64 + 4e6);
    ctx.set_active(ModeKind::Tv, (lo + hi) / 2.0, hi - lo, src.to_string(), format!("scanning UHF {from}–{to}"));
    ctx.shared.lock().tv.probe.clear();
    crate::info!(SRC, "scanning UHF channels {from}–{to} ({:.0}–{:.0} MHz)", lo / 1e6, hi / 1e6);
    let mut found = 0;
    let mut buf = vec![0u8; 128 * 1024];
    for (i, &ch) in chans.iter().enumerate() {
        if ctx.stopped() { break; }
        let hz = rtl::uhf_hz(ch);
        ctx.shared.lock().tv.scanning = Some((ch, i, n));
        ctx.update_active(|a| a.detail = format!("scan ch {ch} ({:.0} MHz) · {}/{n} · {found} found", hz as f64 / 1e6, i + 1));
        fe.tune(hz)?;
        let st = wait_lock(ctx, fe, Duration::from_millis(1800))?;
        let probe = {
            let mut s = ctx.shared.lock();
            s.tv.probe.insert(ch, (st.fsm, st.strength));
            s.tv.probe.clone()
        };
        publish_probe(ctx, &probe, from, to, lo, hi);
        if !st.locked {
            if let Some(m) = ctx.shared.lock().tv.muxes.get_mut(&ch) { m.locked = false; }
            crate::debug!(SRC, "ch {ch}: no lock (stage {}, strength {:.0}%)", st.fsm, st.strength * 100.0);
            continue;
        }
        // locked: read the tables
        let mut dmx = Demux::default();
        let t0 = Instant::now();
        let mut last = st.clone();
        let mut raw_bytes = 0usize;
        let mut reads = 0usize;
        let mut tried = 0usize;
        let mut dump: Vec<u8> = vec![];
        while t0.elapsed() < Duration::from_secs(10) && !ctx.stopped() {
            let k = fe.read(&mut buf)?;
            reads += 1;
            raw_bytes += k;
            if dump.len() < 512 * 1024 { dump.extend_from_slice(&buf[..k.min(512 * 1024 - dump.len())]); }
            dmx.feed(&buf[..k], |_| {});
            // locked but silent: try the next TS routing variant (once per variant, ~1.2 s each)
            if raw_bytes == 0 && t0.elapsed() > Duration::from_millis(1200 * (tried + 1) as u64) {
                match fe.next_ts_variant() {
                    Some(d) => { tried += 1; crate::info!(SRC, "ch {ch}: no TS data yet — trying {d}"); }
                    None => if tried < 99 { tried = 99; crate::warn!(SRC, "ch {ch}: all TS output variants tried, still no data"); },
                }
            } else if raw_bytes > 0 && tried > 0 && tried < 99 {
                crate::okay!(SRC, "TS data flowing after variant #{tried} — please send this log line to the developer");
                tried = 99;
            }
            // NIT (LCNs) and EIT can lag the PAT/SDT a bit
            // the NIT (network name + channel numbers) only repeats every few seconds
            if dmx.complete() && t0.elapsed() > Duration::from_millis(2500) && (dmx.network.is_some() || t0.elapsed() > Duration::from_secs(8)) { break; }
        }
        if let Ok(s2) = fe.status() { if s2.locked { last = s2; } }
        found += 1;
        let mux = TvMux {
            ch,
            freq_hz: hz,
            last_seen: chrono::Utc::now().timestamp(),
            locked: true,
            strength: last.strength,
            cnr_db: last.cnr_db,
            params: last.params.clone(),
            network: dmx.network.clone(),
            tsid: dmx.tsid,
            services: dmx.service_list(),
        };
        let names: Vec<String> = mux.services.iter().filter(|s| !s.name.is_empty()).map(|s| s.name.clone()).collect();
        crate::okay!(SRC, "ch {ch} {:.0} MHz LOCKED · {} · {} · {} services: {}", hz as f64 / 1e6, last.cnr_db.map(|c| format!("CNR {c:.1} dB")).unwrap_or_default(),
            mux.network.clone().unwrap_or_else(|| "?".into()), mux.services.len(), names.join(", "));
        let head: Vec<String> = dump.iter().take(24).map(|b| format!("{b:02x}")).collect();
        crate::debug!(SRC, "ch {ch}: {raw_bytes} bytes in {reads} USB reads, {} TS packets, {} resyncs, {} TEI, {} PIDs · first bytes {}",
            dmx.packets, dmx.resyncs, dmx.tei, dmx.pids.len(), head.join(" "));
        if !dmx.complete() {
            if raw_bytes == 0 {
                crate::warn!(SRC, "ch {ch}: locked but the dongle sent no transport-stream data over USB");
                crate::debug!(SRC, "regs: {}", fe.snapshot());
            } else if dmx.packets == 0 {
                crate::warn!(SRC, "ch {ch}: {raw_bytes} bytes received but no MPEG-TS sync (0x47) found — not a transport stream");
            } else {
                crate::warn!(SRC, "ch {ch}: tables incomplete ({} packets, {} uncorrectable)", dmx.packets, dmx.tei);
            }
            // keep a raw sample for diagnosis
            if !dump.is_empty() {
                let p = ctx.cfg.data_dir.join("logs").join(format!("tv_raw_ch{ch}.bin"));
                if std::fs::write(&p, &dump).is_ok() { crate::debug!(SRC, "raw sample saved to {}", p.display()); }
            }
        }
        let mut s = ctx.shared.lock();
        s.tv.muxes.insert(ch, mux);
        if !ctx.cfg.simulate { s.tv.save(&ctx.cfg.data_dir); }
    }
    ctx.shared.lock().tv.scanning = None;
    crate::okay!(SRC, "scan done: {found} multiplex(es) found on UHF {from}–{to}");
    Ok(())
}

fn publish_probe(ctx: &Ctx, probe: &std::collections::BTreeMap<u32, (u32, f32)>, from: u32, to: u32, lo: f64, hi: f64) {
    // a coarse "spectrum" of channel strengths for the status bar sparkline
    let n = ((to - from + 1) * 8) as usize;
    let mut row = vec![-90.0f32; n];
    for (ch, (fsm, s)) in probe {
        let base = ((ch - from) * 8) as usize;
        let db = if *fsm == 11 { -20.0 - (1.0 - s) * 20.0 } else { -75.0 + s * 20.0 };
        for v in row.iter_mut().skip(base + 1).take(6) { *v = db; }
    }
    let row = crate::dsp::decimate_row(&row, 2048);
    ctx.shared.lock().spectrum.push(row, (lo + hi) / 2.0, hi - lo);
}

struct Player {
    child: std::process::Child,
    tx: crossbeam_channel::Sender<Vec<u8>>,
    filter: ProgramFilter,
    sid: u16,
    out: Vec<u8>,
    dropped: u64,
}

pub fn find_player() -> Option<(&'static str, std::path::PathBuf)> {
    ["mpv", "ffplay", "vlc", "celluloid"].iter().find_map(|n| crate::sdr::which(n).map(|p| (*n, p)))
}

fn start_player(tsid: u16, sv: &Service) -> Result<Player> {
    use std::process::{Command, Stdio};
    let (name, bin) = find_player().ok_or_else(|| anyhow::anyhow!("no video player found — install mpv (Arch: `sudo pacman -S mpv`) or record to a .ts file instead"))?;
    let title = format!("{} — wave-scanner TV", sv.label());
    let mut cmd = Command::new(bin);
    match name {
        "mpv" => {
            cmd.args(["--force-window=immediate", "--cache=yes", "--demuxer-max-bytes=64MiB", "--demuxer-lavf-format=mpegts",
                "--demuxer-lavf-probesize=2000000", "--msg-level=all=warn", "--quiet", "--input-terminal=no", "--target-colorspace-hint=no"]).arg(format!("--title={title}")).arg("-");
        }
        "ffplay" => { cmd.args(["-loglevel", "warning", "-f", "mpegts", "-window_title", &title, "-i", "-"]); }
        _ => { cmd.args(["--demux=ts", "--meta-title", &title, "fd://0"]); }
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    crate::sdr::die_with_parent(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("cannot start {name}: {e}"))?;
    let mut stdin = child.stdin.take().unwrap();
    // the player's own messages go to the log (decoder errors explain black screens)
    if let Some(err) = child.stderr.take() {
        let pname = name.to_string();
        std::thread::spawn(move || {
            use std::io::BufRead;
            let mut seen: std::collections::HashMap<String, u32> = Default::default();
            for l in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                let l = l.trim().to_string();
                if l.is_empty() { continue; }
                // h264 complains until the first keyframe — log each distinct line only a few times
                let n = seen.entry(l.clone()).or_default();
                *n += 1;
                if *n > 2 || seen.len() > 200 { continue; }
                crate::warn!("player", "{pname}: {l}");
            }
        });
    }
    let (tx, rx) = crossbeam_channel::bounded::<Vec<u8>>(2048);
    let pname = name.to_string();
    std::thread::spawn(move || {
        let mut sent = 0u64;
        for chunk in rx {
            if let Err(e) = stdin.write_all(&chunk) {
                crate::debug!("player", "{pname} stopped reading after {:.1} MB ({e})", sent as f64 / 1e6);
                break;
            }
            sent += chunk.len() as u64;
        }
    });
    crate::okay!(SRC, "playing \"{}\" in {name}", sv.label());
    Ok(Player { child, tx, filter: ProgramFilter::new(tsid, sv), sid: sv.id, out: vec![], dropped: 0 })
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Recorder {
    file: std::io::BufWriter<std::fs::File>,
    filter: ProgramFilter,
    sid: u16,
    path: std::path::PathBuf,
    bytes: u64,
    out: Vec<u8>,
}

fn watch(ctx: &Ctx, fe: &mut dyn Front, src: &str, ch: u32, mut want_view: Option<u16>, mut want_play: Option<u16>, mut want_rec: Option<u16>) -> Result<()> {
    let hz = rtl::uhf_hz(ch);
    ctx.set_active(ModeKind::Tv, hz as f64, 8e6, src.to_string(), format!("UHF ch {ch} · tuning…"));
    fe.tune(hz)?;
    fe.prepare_watch();
    crate::info!(SRC, "tuned to UHF ch {ch} ({:.0} MHz)", hz as f64 / 1e6);
    {
        let mut s = ctx.shared.lock();
        s.tv.live = Some(TvLive { ch, ..Default::default() });
        s.tv.player = find_player().map(|(n, _)| n.to_string());
    }
    let mut dmx = Demux::default();
    let mut buf = vec![0u8; 128 * 1024];
    let mut player: Option<Player> = None;
    let mut viewer: Option<Viewer> = None;
    let mut volume = 0.8f32;
    let mut rec: Option<Recorder> = None;
    let mut last_ui = Instant::now();
    let mut last_bytes = 0u64;
    let mut hist: VecDeque<f32> = VecDeque::new();
    let mut saved = false;
    let mut was_locked = false;
    loop {
        if ctx.stopped() { break; }
        while let Ok(c) = ctx.rx.try_recv() {
            match c {
                Cmd::TvPlay(sid) => { player = None; want_play = sid; }
                Cmd::TvView(sid) => { viewer = None; want_view = sid; ctx.shared.lock().tv.frame = None; }
                Cmd::Volume(v) => { volume = v; if let Some(vw) = &viewer { vw.set_volume(v); } }
                Cmd::TvRecord(sid) => {
                    if let Some(r) = rec.take() { finish_recording(ctx, r); }
                    want_rec = sid;
                }
                _ => {}
            }
        }
        let k = fe.read(&mut buf)?;
        if k == 0 { std::thread::sleep(Duration::from_millis(20)); }
        dmx.feed(&buf[..k], |p| {
            if let Some(pl) = player.as_mut() { pl.filter.push(p, &mut pl.out); }
            if let Some(v) = viewer.as_mut() { v.filter.push(p, &mut v.out); }
            if let Some(r) = rec.as_mut() { r.filter.push(p, &mut r.out); }
        });
        // flush outputs
        if let Some(pl) = player.as_mut() {
            if !pl.out.is_empty() {
                let chunk = std::mem::take(&mut pl.out);
                if pl.tx.try_send(chunk).is_err() {
                    pl.dropped += 1;
                    if pl.dropped == 1 { crate::warn!(SRC, "player is not keeping up — dropping data"); }
                }
            }
            if let Ok(Some(_)) = pl.child.try_wait() {
                crate::info!(SRC, "player closed");
                player = None;
                want_play = None;
            }
        }
        if let Some(v) = viewer.as_mut() {
            if !v.flush() {
                crate::warn!(SRC, "in-app viewer stopped (decoder exited)");
                viewer = None;
                want_view = None;
            }
        }
        if let Some(r) = rec.as_mut() {
            if !r.out.is_empty() {
                r.file.write_all(&r.out)?;
                r.bytes += r.out.len() as u64;
                r.out.clear();
            }
        }
        // start pending player / recorder once the program's PMT is known
        let tsid = dmx.tsid.unwrap_or(1);
        if let Some(sid) = want_play.filter(|_| player.is_none()) {
            if let Some(sv) = dmx.services.get(&sid).filter(|s| !s.streams.is_empty() && (dmx.sdt_seen || dmx.packets > 60_000)) {
                crate::info!(SRC, "starting player for \"{}\": {} (PIDs {:?})", sv.label(), sv.codecs(), sv.pids());
                match start_player(tsid, sv) {
                    Ok(p) => player = Some(p),
                    Err(e) => { crate::error!(SRC, "{e}"); ctx.shared.lock().last_error = Some(format!("{e}")); want_play = None; }
                }
            }
        }
        if let Some(sid) = want_view.filter(|_| viewer.is_none()) {
            if let Some(sv) = dmx.services.get(&sid).filter(|s| !s.streams.is_empty() && (dmx.sdt_seen || dmx.packets > 60_000)) {
                match Viewer::start(ctx, tsid, sv, volume) {
                    Ok(v) => viewer = Some(v),
                    Err(e) => { crate::error!(SRC, "{e}"); ctx.shared.lock().last_error = Some(format!("{e}")); want_view = None; }
                }
            }
        }
        if let Some(sid) = want_rec.filter(|_| rec.is_none()) {
            if let Some(sv) = dmx.services.get(&sid).filter(|s| !s.streams.is_empty()) {
                let name: String = sv.label().chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
                let path = ctx.cfg.subdir("tv").join(format!("{}_ch{ch}_{name}.ts", chrono::Local::now().format("%Y%m%d_%H%M%S")));
                let f = std::fs::File::create(&path)?;
                crate::okay!(SRC, "recording \"{}\" → {}", sv.label(), path.display());
                rec = Some(Recorder { file: std::io::BufWriter::with_capacity(1 << 20, f), filter: ProgramFilter::new(tsid, sv), sid, path, bytes: 0, out: vec![] });
            }
        }
        if last_ui.elapsed() >= Duration::from_millis(500) {
            let dt = last_ui.elapsed().as_secs_f64();
            last_ui = Instant::now();
            if let Some(r) = rec.as_mut() { r.file.flush()?; }
            let st = fe.status()?;
            if st.locked != was_locked {
                if st.locked { crate::okay!(SRC, "ch {ch} locked · {}", st.params.clone().unwrap_or_default()); } else { crate::warn!(SRC, "ch {ch}: lock lost (stage {})", st.fsm); }
                was_locked = st.locked;
            }
            if let Some(c) = st.cnr_db { hist.push_back(c); if hist.len() > 240 { hist.pop_front(); } }
            let mbps = (dmx.bytes - last_bytes) as f64 * 8.0 / dt / 1e6;
            last_bytes = dmx.bytes;
            let services = dmx.service_list();
            let playing = player.as_ref().map(|p| p.sid);
            let pname = playing.and_then(|sid| dmx.services.get(&sid)).map(|s| s.label());
            let detail = format!("UHF ch {ch} · {} · {:.1} Mbit/s{}", if st.locked { st.cnr_db.map(|c| format!("CNR {c:.1} dB")).unwrap_or("locked".into()) } else { "NO LOCK".into() }, mbps,
                pname.map(|n| format!(" · ▶ {n}")).unwrap_or_default());
            ctx.update_active(|a| a.detail = detail);
            let mut s = ctx.shared.lock();
            s.tv.playing = playing;
            s.tv.viewing = viewer.as_ref().map(|v| v.sid);
            s.tv.recording = rec.as_ref().map(|r| (r.sid, r.path.clone(), r.bytes));
            s.tv.live = Some(TvLive { ch, status: st.clone(), mbps, packets: dmx.packets, tei: dmx.tei, cc_errors: dmx.cc_errors, services: services.clone(), network: dmx.network.clone(), cnr_hist: hist.clone() });
            if dmx.complete() && st.locked {
                let m = s.tv.muxes.entry(ch).or_default();
                m.ch = ch;
                m.freq_hz = hz;
                m.last_seen = chrono::Utc::now().timestamp();
                m.locked = true;
                m.strength = st.strength;
                m.cnr_db = st.cnr_db;
                m.params = st.params.clone();
                m.network = dmx.network.clone();
                m.tsid = dmx.tsid;
                m.services = services;
                if !saved { if !ctx.cfg.simulate { s.tv.save(&ctx.cfg.data_dir); } saved = true; }
            }
        }
    }
    if let Some(r) = rec.take() {
        finish_recording(ctx, r);
    }
    drop(viewer);
    if let Some(p) = player.take() {
        if p.dropped > 0 { crate::debug!(SRC, "player was slow: {} chunks dropped", p.dropped); }
    }
    let mut s = ctx.shared.lock();
    if !ctx.cfg.simulate { s.tv.save(&ctx.cfg.data_dir); }
    s.tv.playing = None;
    s.tv.viewing = None;
    s.tv.frame = None;
    s.tv.recording = None;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Simulator: a few Madrid-like multiplexes.

struct SimTv {
    muxes: HashMap<u32, (Vec<u8>, f32, f32)>,
    /// per channel: transport stream id + services (id, name, type, LCN), to build real content
    defs: HashMap<u32, (u16, Vec<(u16, String, u8, u16)>)>,
    /// where generated test streams are cached
    dir: std::path::PathBuf,
    /// channels already given real pictures/sound (or that failed)
    upgraded: std::collections::HashSet<u32>,
    cur: Option<u32>,
    tuned_at: Instant,
    pos: usize,
    cc: HashMap<u16, u8>,
}

/// The simulator's TV channels carry real (generated) pictures and sound when ffmpeg is
/// installed: a test card and a tone per TV service, a tone per radio service. The elementary
/// streams are encoded once per multiplex (cached) and interleaved with the simulator's own
/// tables, so channel names, numbers and the guide stay the same.
fn sim_content(dir: &std::path::Path, ch: u32, tsid: u16, services: &[(u16, String, u8, u16)]) -> Result<Vec<u8>> {
    const SECS: u32 = 30;
    let path = dir.join(format!("sim_tv_ch{ch}.ts"));
    let es = match std::fs::read(&path) {
        Ok(b) if b.len() > ts::PKT * 1000 => b,
        _ => {
            let ff = crate::sdr::which("ffmpeg").ok_or_else(|| anyhow::anyhow!("ffmpeg not installed"))?;
            let _ = std::fs::create_dir_all(dir);
            let patterns = ["testsrc2", "smptebars", "rgbtestsrc", "pal75bars", "testsrc", "smptehdbars"];
            let mut c = std::process::Command::new(ff);
            c.args(["-hide_banner", "-loglevel", "error", "-y"]);
            let mut maps: Vec<String> = vec![];
            let mut ids: Vec<String> = vec![];
            let mut out_idx = 0;
            let mut input = 0;
            for (i, (_, _, st, _)) in services.iter().enumerate() {
                let pmt = 0x100 + i as u16 * 0x10;
                if *st != 2 {
                    let pat = patterns[(ch as usize + i) % patterns.len()];
                    c.args(["-f", "lavfi", "-i", &format!("{pat}=size=640x360:rate=25")]);
                    maps.extend(["-map".into(), format!("{input}:v")]);
                    ids.extend(["-streamid".into(), format!("{out_idx}:{}", pmt + 1)]);
                    input += 1;
                    out_idx += 1;
                }
                let tone = 330.0 + 110.0 * ((ch as usize * 3 + i) % 7) as f32;
                c.args(["-f", "lavfi", "-i", &format!("sine=frequency={tone}:sample_rate=48000")]);
                maps.extend(["-map".into(), format!("{input}:a")]);
                ids.extend(["-streamid".into(), format!("{out_idx}:{}", pmt + 2)]);
                input += 1;
                out_idx += 1;
            }
            c.args(&maps).args(&ids).args(["-t", &SECS.to_string(), "-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency",
                "-g", "25", "-b:v", "600k", "-pix_fmt", "yuv420p", "-c:a", "ac3", "-b:a", "96k", "-f", "mpegts"]).arg(&path);
            crate::info!(SRC, "simulator: making test pictures and sound for UHF {ch} (once, a few seconds)…");
            let st = c.status()?;
            if !st.success() { anyhow::bail!("ffmpeg failed ({st})"); }
            std::fs::read(&path)?
        }
    };
    // keep only the audio/video packets (our tables replace ffmpeg's)
    let es_pids: std::collections::HashSet<u16> = (0..services.len()).flat_map(|i| { let p = 0x100 + i as u16 * 0x10; [p + 1, p + 2] }).collect();
    let pkts: Vec<&[u8]> = es.chunks_exact(ts::PKT).filter(|p| p[0] == 0x47 && es_pids.contains(&(u16::from_be_bytes([p[1] & 0x1f, p[2]])))).collect();
    if pkts.is_empty() { anyhow::bail!("no audio/video in generated stream"); }
    let svc: Vec<(u16, &str, u8, u16)> = services.iter().map(|(a, b, c, d)| (*a, b.as_str(), *c, *d)).collect();
    let psi = ts::sample_mux(tsid, &svc);
    let mut null = [0xffu8; ts::PKT];
    null[..4].copy_from_slice(&[0x47, 0x1f, 0xff, 0x10]);
    // pace like a ~20 Mbit/s multiplex: SECS seconds of packets in total, tables every ~100 ms
    let total = (20_000_000 / 8 / ts::PKT) * SECS as usize;
    let blocks = (SECS * 10) as usize;
    let per_block = total / blocks;
    let mut out = Vec::with_capacity(total * ts::PKT);
    let mut k = 0;
    for b in 0..blocks {
        out.extend_from_slice(&psi);
        let mut n = psi.len() / ts::PKT;
        let end = pkts.len() * (b + 1) / blocks;
        while k < end { out.extend_from_slice(pkts[k]); k += 1; n += 1; }
        while n < per_block { out.extend_from_slice(&null); n += 1; }
    }
    Ok(out)
}

impl SimTv {
    fn new(dir: std::path::PathBuf) -> Self {
        let defs: &[(u32, u16, &[(u16, &str, u8, u16)], f32, f32)] = &[
            (23, 0x044d, &[(0x0201, "La 1 HD", 0x19, 1), (0x0202, "La 2 HD", 0x19, 2), (0x0203, "Clan HD", 0x19, 23), (0x0204, "24h HD", 0x19, 24), (0x0210, "RNE Radio Nacional", 0x02, 0)], 26.5, 0.72),
            (30, 0x0450, &[(0x0301, "Antena 3 HD", 0x19, 3), (0x0302, "laSexta HD", 0x19, 6), (0x0303, "Neox", 0x16, 9), (0x0304, "Nova", 0x16, 10)], 23.1, 0.64),
            (33, 0x0452, &[(0x0401, "Telecinco HD", 0x19, 5), (0x0402, "Cuatro HD", 0x19, 4), (0x0403, "FDF", 0x16, 12), (0x0404, "Boing", 0x16, 15)], 21.8, 0.58),
            (38, 0x0460, &[(0x0501, "Telemadrid HD", 0x19, 7), (0x0502, "La Otra", 0x16, 8), (0x0510, "Onda Madrid", 0x02, 0)], 18.4, 0.47),
            (44, 0x0455, &[(0x0601, "TRECE", 0x16, 13), (0x0602, "DMAX", 0x16, 17), (0x0603, "Paramount Network", 0x16, 18)], 14.2, 0.36),
        ];
        let muxes = defs.iter().map(|(ch, tsid, sv, cnr, s)| {
            let mut m = ts::sample_mux(*tsid, sv);
            // pad with null packets so the PSI repeats like a real ~20 Mbit/s mux
            let mut null = [0xffu8; ts::PKT];
            null[..4].copy_from_slice(&[0x47, 0x1f, 0xff, 0x10]);
            for _ in 0..400 { m.extend_from_slice(&null); }
            (*ch, (m, *cnr, *s))
        }).collect();
        let mut muxes: HashMap<u32, (Vec<u8>, f32, f32)> = muxes;
        // developer hook: serve a real transport stream file on UHF 30
        if let Ok(f) = std::env::var("WS_SIM_TS") {
            if let Ok(b) = std::fs::read(&f) {
                let b = b[..b.len() / ts::PKT * ts::PKT].to_vec();
                muxes.insert(30, (b, 24.0, 0.7));
            }
        }
        let defs_map = defs.iter().map(|(ch, tsid, sv, ..)| (*ch, (*tsid, sv.iter().map(|(a, b, c, d)| (*a, b.to_string(), *c, *d)).collect()))).collect();
        let mut upgraded = std::collections::HashSet::new();
        if std::env::var("WS_SIM_TS").is_ok() { upgraded.insert(30); }
        Self { muxes, defs: defs_map, dir, upgraded, cur: None, tuned_at: Instant::now(), pos: 0, cc: HashMap::new() }
    }
}

impl Front for SimTv {
    fn tune(&mut self, hz: u32) -> Result<()> {
        let ch = (hz / 1_000_000 - 306) / 8;
        self.cur = Some(ch);
        self.tuned_at = Instant::now();
        self.pos = 0;
        Ok(())
    }
    fn status(&mut self) -> Result<Status> {
        self.status_inner()
    }
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        self.read_inner(buf)
    }
    fn prepare_watch(&mut self) {
        if let Some(ch) = self.cur { self.upgrade(ch); }
    }
}

impl SimTv {
    /// Swap a channel's table-only stream for one with real pictures and sound (first read).
    fn upgrade(&mut self, ch: u32) {
        if !self.upgraded.insert(ch) { return; }
        let Some((tsid, sv)) = self.defs.get(&ch).cloned() else { return };
        match sim_content(&self.dir, ch, tsid, &sv) {
            Ok(m) => {
                if let Some(e) = self.muxes.get_mut(&ch) { e.0 = m; }
                self.pos = 0;
            }
            Err(e) => crate::info!(SRC, "simulator: UHF {ch} has channel lists only, no picture or sound ({e})"),
        }
    }

    fn status_inner(&mut self) -> Result<Status> {
        let t = self.tuned_at.elapsed().as_secs_f32();
        let Some(ch) = self.cur else { return Ok(Status::default()) };
        let jitter = ((t * 3.1).sin() * 0.6) as f32;
        Ok(match self.muxes.get(&ch) {
            Some((_, cnr, s)) if t > 0.5 => Status { fsm: 11, locked: true, signal: true, strength: *s, cnr_db: Some(cnr + jitter), ber: Some(if *cnr < 16.0 { 40 } else { 0 }), params: Some("64-QAM · FEC 2/3 · 8k · GI 1/4".into()) },
            Some((_, _, s)) => Status { fsm: if t > 0.25 { 10 } else { 4 }, signal: t > 0.25, strength: *s, ..Default::default() },
            None => Status { fsm: 2, strength: 0.08 + (ch % 5) as f32 * 0.02, ..Default::default() },
        })
    }
    fn read_inner(&mut self, buf: &mut [u8]) -> Result<usize> {
        std::thread::sleep(Duration::from_millis(15));
        let Some((m, ..)) = self.cur.and_then(|c| self.muxes.get(&c)).filter(|_| self.tuned_at.elapsed().as_secs_f32() > 0.5) else { return Ok(0) };
        let want = (buf.len() / ts::PKT).min(200);
        for i in 0..want {
            let p = &m[self.pos..self.pos + ts::PKT];
            let o = &mut buf[i * ts::PKT..(i + 1) * ts::PKT];
            o.copy_from_slice(p);
            // keep continuity counters running across loops (only payload packets count)
            let pid = u16::from_be_bytes([o[1] & 0x1f, o[2]]);
            let cc = self.cc.entry(pid).or_insert(0);
            if o[3] & 0x10 != 0 {
                o[3] = (o[3] & 0xf0) | *cc;
                *cc = (*cc + 1) & 0x0f;
            } else {
                o[3] = (o[3] & 0xf0) | (cc.wrapping_sub(1) & 0x0f);
            }
            self.pos = (self.pos + ts::PKT) % m.len();
        }
        Ok(want * ts::PKT)
    }
}

// ---------------------------------------------------------------------------------------
// In-app viewer: two `ffmpeg` processes decode the program (video → RGBA frames, audio →
// 48 kHz mono float). Frames go to the UI through the shared state, audio to our output.

const VW: usize = 960;
const VH: usize = 540;

struct Viewer {
    sid: u16,
    filter: ProgramFilter,
    out: Vec<u8>,
    vtx: Option<crossbeam_channel::Sender<Vec<u8>>>,
    atx: Option<crossbeam_channel::Sender<Vec<u8>>>,
    vchild: Option<std::process::Child>,
    achild: Option<std::process::Child>,
    volume: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

fn ff_spawn(ff: &std::path::Path, pre: &[&str], args: &[String], tag: &'static str) -> Result<(std::process::Child, crossbeam_channel::Sender<Vec<u8>>)> {
    use std::process::{Command, Stdio};
    let mut c = Command::new(ff);
    c.args(["-hide_banner", "-loglevel", "error", "-fflags", "+genpts", "-probesize", "3000000", "-analyzeduration", "1500000"])
        .args(pre)
        .args(["-f", "mpegts", "-i", "pipe:0"])
        .args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::sdr::die_with_parent(&mut c);
    let mut child = c.spawn().map_err(|e| anyhow::anyhow!("cannot start ffmpeg: {e}"))?;
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            use std::io::BufRead;
            for (n, l) in std::io::BufReader::new(err).lines().map_while(Result::ok).enumerate() {
                if n < 8 { crate::debug!("viewer", "{tag}: {}", l.trim()); }
            }
        });
    }
    let mut stdin = child.stdin.take().unwrap();
    let (tx, rx) = crossbeam_channel::bounded::<Vec<u8>>(1024);
    std::thread::spawn(move || { for c in rx { if stdin.write_all(&c).is_err() { break; } } });
    Ok((child, tx))
}

impl Viewer {
    fn start(ctx: &Ctx, tsid: u16, sv: &Service, volume: f32) -> Result<Self> {
        let ff = crate::sdr::which("ffmpeg").ok_or_else(|| anyhow::anyhow!("in-app TV needs ffmpeg (Arch: `sudo pacman -S ffmpeg`, usually already installed with mpv)"))?;
        let has_video = sv.streams.iter().any(|s| matches!(s.stype, 0x01 | 0x02 | 0x10 | 0x1b | 0x24));
        let has_audio = sv.streams.iter().any(|s| matches!(s.stype, 0x03 | 0x04 | 0x0f | 0x11 | 0x81) || matches!(s.kind.as_str(), "AC-3" | "E-AC-3" | "AAC"));
        let vol = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(volume.to_bits()));
        let st = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        // video (radio channels have none: the UI shows an audio spectrum instead)
        let vf = format!("yadif=mode=0:parity=-1:deint=1,scale={VW}:{VH}:force_original_aspect_ratio=decrease,pad={VW}:{VH}:(ow-iw)/2:(oh-ih)/2,format=rgba");
        let audio_q = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (vchild, vtx) = if has_video {
            // constant 25 fps out (Spanish TV is 1080i25/576i25 → 25 progressive frames after yadif)
            let vargs = st(&["-map", "0:v:0", "-an", "-vf", &vf, "-fps_mode", "cfr", "-r", "25", "-f", "rawvideo", "pipe:1"]);
            // GPU decoding when available (NVDEC / VAAPI / VDPAU); ffmpeg falls back to CPU by itself
            let (mut vchild, vtx) = ff_spawn(&ff, &["-hwaccel", "auto"], &vargs, "video")?;
            let mut vout = vchild.stdout.take().unwrap();
            // decoded frames arrive in bursts (they follow the USB reads); a pacer releases them one
            // every 40 ms, keeping the video queue about as long as the audio queue (lip sync)
            let queue: std::sync::Arc<parking_lot::Mutex<VecDeque<std::sync::Arc<(usize, usize, Vec<u8>)>>>> = Default::default();
            let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            {
                let (q, alive) = (queue.clone(), alive.clone());
                std::thread::spawn(move || {
                    let mut buf = vec![0u8; VW * VH * 4];
                    while std::io::Read::read_exact(&mut vout, &mut buf).is_ok() {
                        let mut q = q.lock();
                        q.push_back(std::sync::Arc::new((VW, VH, buf.clone())));
                        // never let it grow without bound (decoder far ahead): keep the newest ~2 s
                        while q.len() > 50 { q.pop_front(); }
                    }
                    alive.store(false, std::sync::atomic::Ordering::Relaxed);
                });
            }
            {
                let (q, shared, audio_q, alive) = (queue.clone(), ctx.shared.clone(), audio_q.clone(), alive.clone());
                let with_audio = has_audio;
                std::thread::spawn(move || {
                    let t0 = Instant::now();
                    let mut shown = 0u64;
                    let mut next = Instant::now();
                    let mut primed = false;
                    while alive.load(std::sync::atomic::Ordering::Relaxed) {
                        let qlen = q.lock().len();
                        // video delay we aim for = audio delay (+ a frame), or 4 frames without audio
                        let target = if with_audio { f32::from_bits(audio_q.load(std::sync::atomic::Ordering::Relaxed)) * 25.0 + 1.0 } else { 4.0 };
                        if !primed {
                            if (qlen as f32) < target.max(2.0) { std::thread::sleep(Duration::from_millis(10)); continue; }
                            primed = true;
                            next = Instant::now();
                        }
                        let now = Instant::now();
                        if now < next { std::thread::sleep(next - now); }
                        let f = q.lock().pop_front();
                        match f {
                            Some(f) => {
                                shown += 1;
                                let mut s = shared.lock();
                                s.tv.frame = Some(f);
                                s.tv.frame_seq += 1;
                                s.tv.fps = shown as f32 / t0.elapsed().as_secs_f32().max(0.1);
                            }
                            None => { primed = false; continue; } // ran dry: re-buffer
                        }
                        // nudge the pace ±10 % to track the target queue length
                        let err = qlen as f32 - target;
                        let period = if err > 2.0 { 36 } else if err < -2.0 { 44 } else { 40 };
                        next += Duration::from_millis(period);
                        if next + Duration::from_millis(200) < Instant::now() { next = Instant::now(); }
                    }
                });
            }
            (Some(vchild), Some(vtx))
        } else {
            (None, None)
        };
        let (achild, atx) = if has_audio {
            let (mut a, atx) = ff_spawn(&ff, &[], &st(&["-map", "0:a:0", "-vn", "-ac", "2", "-ar", "48000", "-f", "f32le", "pipe:1"]), "audio")?;
            let mut aout = a.stdout.take().unwrap();
            let vol = vol.clone();
            let audio_q = audio_q.clone();
            let shared = ctx.shared.clone();
            std::thread::spawn(move || {
                // audio spectrum for the UI (radio channels): 2048-point FFT, 32 log bands
                let fft = rustfft::FftPlanner::<f32>::new().plan_fft_forward(2048);
                let win: Vec<f32> = (0..2048).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / 2047.0).cos()).collect();
                let edges: Vec<usize> = (0..=32).map(|k| ((40.0f32 * (16_000.0f32 / 40.0).powf(k as f32 / 32.0)) / 48_000.0 * 2048.0).round() as usize).collect();
                let mut mono: Vec<f32> = Vec::with_capacity(4096);
                // cpal streams are created on the thread that uses them; stereo, 1 s of slack
                // for the bursty input
                // without a sound device we keep decoding (the radio spectrum still works)
                let out = match crate::audio::AudioOut::open(true, 1000) {
                    Ok(o) => Some(o),
                    Err(e) => { crate::warn!("viewer", "no audio output: {e}"); None }
                };
                let mut b = vec![0u8; 4 * 2400];
                let mut carry: Vec<u8> = vec![];
                loop {
                    match std::io::Read::read(&mut aout, &mut b) {
                        Ok(0) | Err(_) => break,
                        Ok(k) => {
                            carry.extend_from_slice(&b[..k]);
                            let whole = carry.len() - carry.len() % 8;
                            let g = f32::from_bits(vol.load(std::sync::atomic::Ordering::Relaxed));
                            let s: Vec<f32> = carry[..whole].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]) * g).collect();
                            carry.drain(..whole);
                            if let Some(o) = &out { o.push(&s); }
                            mono.extend(s.chunks_exact(2).map(|c| (c[0] + c[1]) * 0.5));
                            if mono.len() >= 2048 {
                                let mut buf: Vec<num_complex::Complex32> = mono[mono.len() - 2048..].iter().zip(&win).map(|(v, w)| num_complex::Complex32::new(v * w, 0.0)).collect();
                                mono.clear();
                                fft.process(&mut buf);
                                let bands: Vec<f32> = edges.windows(2).map(|e| {
                                    let (a, b) = (e[0].max(1), e[1].max(e[0] + 1).min(1024));
                                    let p = buf[a..b].iter().map(|z| z.norm_sqr()).fold(0.0f32, f32::max);
                                    10.0 * (p + 1e-12).log10()
                                }).collect();
                                let mut sh = shared.lock();
                                sh.tv.audio_bands = bands;
                                sh.tv.audio_seq += 1;
                            }
                            if let Some(o) = &out { audio_q.store(o.queued_secs().to_bits(), std::sync::atomic::Ordering::Relaxed); }
                        }
                    }
                }
            });
            (Some(a), Some(atx))
        } else {
            (None, None)
        };
        crate::okay!(SRC, "showing \"{}\" in the app ({})", sv.label(), sv.codecs());
        Ok(Self { sid: sv.id, filter: ProgramFilter::new(tsid, sv), out: vec![], vtx, atx, vchild, achild, volume: vol })
    }

    fn set_volume(&self, v: f32) {
        self.volume.store(v.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    /// send buffered packets to the decoders; false when the decoders died
    fn flush(&mut self) -> bool {
        if !self.out.is_empty() {
            let chunk = std::mem::take(&mut self.out);
            if let Some(v) = &self.vtx { let _ = v.try_send(chunk.clone()); }
            if let Some(a) = &self.atx { let _ = a.try_send(chunk); }
        }
        let dead = |c: &mut Option<std::process::Child>| c.as_mut().map(|c| matches!(c.try_wait(), Ok(Some(_)))).unwrap_or(true);
        !(dead(&mut self.vchild) && dead(&mut self.achild))
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        if let Some(v) = self.vchild.as_mut() { let _ = v.kill(); let _ = v.wait(); }
        if let Some(a) = self.achild.as_mut() { let _ = a.kill(); let _ = a.wait(); }
    }
}

/// Close a recording; optionally convert it to H.265 in the background.
fn finish_recording(ctx: &Ctx, mut r: Recorder) {
    let _ = r.file.flush();
    crate::okay!(SRC, "recording saved: {} ({:.1} MB)", r.path.display(), r.bytes as f64 / 1e6);
    if ctx.cfg.tv_rec_h265 && r.bytes > 0 {
        convert_h265(ctx.shared.clone(), r.path.clone());
    }
}

/// Re-encode a .ts recording to H.265 (.mkv): NVIDIA GPU, then VAAPI GPU, then CPU (x265).
/// The .ts is deleted only after a successful conversion.
pub fn convert_h265(shared: std::sync::Arc<parking_lot::Mutex<crate::state::Shared>>, ts: std::path::PathBuf) {
    std::thread::spawn(move || {
        let Some(ff) = crate::sdr::which("ffmpeg") else {
            crate::warn!(SRC, "H.265 conversion needs ffmpeg — the .ts recording was kept");
            return;
        };
        let out = ts.with_extension("mkv");
        let encoders = std::process::Command::new(&ff).args(["-hide_banner", "-encoders"]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut tries: Vec<(&str, Vec<String>)> = vec![];
        if encoders.contains("hevc_nvenc") {
            tries.push(("NVIDIA GPU", v(&["-vf", "yadif=deint=1", "-c:v", "hevc_nvenc", "-preset", "p5", "-rc", "vbr", "-cq", "28"])));
        }
        if encoders.contains("hevc_vaapi") && std::path::Path::new("/dev/dri/renderD128").exists() {
            tries.push(("VAAPI GPU", v(&["-vaapi_device", "/dev/dri/renderD128", "-vf", "yadif=deint=1,format=nv12,hwupload", "-c:v", "hevc_vaapi", "-qp", "26"])));
        }
        if encoders.contains("libx265") {
            tries.push(("CPU x265", v(&["-vf", "yadif=deint=1", "-c:v", "libx265", "-preset", "fast", "-crf", "26"])));
        }
        if tries.is_empty() {
            crate::warn!(SRC, "ffmpeg has no H.265 encoder — the .ts recording was kept");
            return;
        }
        for (name, args) in tries {
            shared.lock().tv.converting = Some(format!("{} → H.265 ({name})…", ts.file_name().unwrap_or_default().to_string_lossy()));
            crate::info!(SRC, "converting {} to H.265 with {name}", ts.display());
            let st = std::process::Command::new(&ff)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-fflags", "+genpts+discardcorrupt", "-i"]).arg(&ts)
                .args(["-map", "0:v:0?", "-map", "0:a?"]).args(&args).args(["-c:a", "aac", "-b:a", "160k"]).arg(&out)
                .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
            if matches!(st, Ok(s) if s.success()) && std::fs::metadata(&out).map(|m| m.len() > 0).unwrap_or(false) {
                let a = std::fs::metadata(&ts).map(|m| m.len()).unwrap_or(0) as f64 / 1e6;
                let b = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) as f64 / 1e6;
                let _ = std::fs::remove_file(&ts);
                crate::okay!(SRC, "H.265 ready: {} ({a:.0} MB → {b:.0} MB)", out.display());
                shared.lock().tv.converting = None;
                return;
            }
            crate::warn!(SRC, "{name} H.265 encode failed, trying the next encoder");
        }
        let _ = std::fs::remove_file(&out);
        crate::warn!(SRC, "H.265 conversion failed — the .ts recording was kept");
        shared.lock().tv.converting = None;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulator channels get real audio/video packets on the PIDs their tables announce,
    /// for TV and radio services alike (skipped when ffmpeg isn't installed).
    #[test]
    fn sim_content_has_audio_and_video_where_announced() {
        if crate::sdr::which("ffmpeg").is_none() { return; }
        let dir = std::env::temp_dir().join(format!("ws_simtv_{}", std::process::id()));
        let services = vec![(0x0501, "Telemadrid HD".to_string(), 0x19, 7), (0x0510, "Onda Madrid".to_string(), 0x02, 0)];
        let m = sim_content(&dir, 38, 0x0460, &services).expect("generated");
        assert_eq!(m.len() % ts::PKT, 0);
        let count = |pid: u16| m.chunks_exact(ts::PKT).filter(|p| u16::from_be_bytes([p[1] & 0x1f, p[2]]) == pid).count();
        assert!(count(0x101) > 100, "TV video missing");
        assert!(count(0x102) > 100, "TV audio missing");
        assert!(count(0x112) > 100, "radio audio missing");
        assert_eq!(count(0x111), 0, "radio service must have no video");
        assert!(count(0) > 100, "tables (PAT) must repeat");
        // second call reuses the cached file
        assert!(dir.join("sim_tv_ch38.ts").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
