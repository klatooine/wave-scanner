//! Analog radio receiver: WFM (broadcast), NFM (PMR446, marine, ham), AM (airband) with
//! squelch, audio output and a squelch-driven frequency scanner.
use super::scanplan::{self, ChannelMeter, TxRecorder, Window};
use super::{Cmd, Ctx, Demod, ScanCfg};
use crate::audio::{AudioOut, AUDIO_RATE};
use crate::dsp::{self, Decim, DecimReal, DcBlock, Deemph, FmDemod, Nco, Spectrum};
use crate::sdr;
use crate::state::ModeKind;
use anyhow::Result;
use std::time::{Duration, Instant};

pub const RATE: u32 = 1_152_000; // 24 × 48k
const OFFSET: f64 = 250_000.0;
const STAGE1: usize = 4; // → 288 kHz
const STAGE2: usize = 6; // → 48 kHz
const MID: f32 = (RATE as usize / STAGE1) as f32;
/// fast scan: channels up to this far from the hardware centre are measured in one go
const SCAN_HALF: f64 = 420_000.0;
/// …but not closer than this (the RTL-SDR's DC spike)
const SCAN_DC_GAP: f64 = 15_000.0;

#[derive(Clone, Debug)]
pub struct Params {
    pub freq_hz: f64,
    pub demod: Demod,
    pub squelch_db: f32,
    pub volume: f32,
    pub scan: Option<ScanCfg>,
}

struct Chain {
    demod: Demod,
    stage2: Decim,
    fm: FmDemod,
    deemph: Deemph,
    audio_lp: DecimReal,
    dc: DcBlock,
    am_agc: f32,
}

/// one-sided channel filter width
fn channel_bw(d: Demod) -> f32 {
    // AM ±4 kHz: voice is ±3 kHz, and 8.33 kHz airband neighbours must stay out
    match d { Demod::Nfm => 6_500.0, Demod::Am => 4_000.0, Demod::Wfm => 100_000.0 }
}

/// Fast scanner state: the scan range split into ~1 MHz hardware windows.
struct Fast {
    chans: Vec<f64>,
    wins: Vec<Window>,
    win: usize,
    /// active channels found by the last measurement of this window, strongest first
    cands: std::collections::VecDeque<usize>,
    measure: bool,
    remeasures: u32,
    visits: usize,
    step: f64,
}

impl Fast {
    fn new(sc: &ScanCfg) -> Self {
        let chans = scanplan::channels(sc.start_hz, sc.end_hz, sc.step_hz);
        let wins = scanplan::plan(&chans, SCAN_HALF, SCAN_DC_GAP);
        Self { chans, wins, win: 0, cands: Default::default(), measure: true, remeasures: 0, visits: 0, step: scanplan::norm_step(sc.step_hz) }
    }
}

impl Chain {
    fn new(d: Demod) -> Self {
        let ch_bw = channel_bw(d);
        Self {
            demod: d,
            stage2: Decim::new(STAGE2, ch_bw / MID, 127),
            fm: match d {
                Demod::Wfm => FmDemod::new(75_000.0, MID),
                _ => FmDemod::new(5_000.0, AUDIO_RATE as f32),
            },
            deemph: Deemph::new(50e-6, MID),
            audio_lp: DecimReal::new(STAGE2, 15_000.0 / MID, 63),
            dc: DcBlock::new(),
            am_agc: 0.1,
        }
    }
}

pub fn run(ctx: Ctx, p: Params) -> Result<()> {
    let mut freq = p.freq_hz;
    let mut src = sdr::open(&ctx.cfg, (freq - OFFSET) as u32, RATE)?;
    ctx.set_active(ModeKind::Radio, freq, RATE as f64, src.describe(), p.demod.name().into());
    crate::okay!("radio", "{} {:.4} MHz", p.demod.name(), freq / 1e6);
    let audio = match AudioOut::new() {
        Ok(a) => Some(a),
        Err(e) => {
            crate::warn!("audio", "no audio output: {e} — signal meter only");
            None
        }
    };
    let mut center = (freq - OFFSET).round();
    let mut nco = Nco::new(center - freq, RATE as f64);
    let mut stage1 = Decim::new(STAGE1, 120_000.0 / RATE as f32, 63);
    let mut chain = Chain::new(p.demod);
    let mut squelch = p.squelch_db;
    let mut volume = p.volume;
    let mut scan = p.scan.clone();
    let mut spec = Spectrum::new(1024);
    let chunk = (RATE / 20) as usize;
    let (mut iq, mut mid, mut ch, mut af, mut af2) = (vec![], vec![], vec![], vec![], vec![]);
    let mut rds = crate::dsp::rds::RdsDecoder::new(MID);
    let mut rds_freq = freq;
    let mut closed_since = Instant::now();
    let mut opened_at: Option<Instant> = None;
    let mut settle = 0u32;
    // walkie-talkie extras (NFM): CTCSS tone + digital signalling decoders on the same channel
    let mut ctcss = dsp::ctcss::Ctcss::new();
    let mut tone: Option<f32> = None;
    let mut dmr = crate::decoders::dmr::DmrDecoder::new(48_000.0);
    let mut pocsag = crate::decoders::pocsag::PocsagDecoder::new(48_000.0);
    let mut decoded = vec![];
    // scanner: noise floor learned from the channels it passes, so a too-low squelch can't stall it
    let mut floor_hist: std::collections::VecDeque<f32> = Default::default();
    let mut manual_tick = 0u64;
    let mut lockouts: Vec<f64> = vec![];
    let mut force_hop = false;
    // manual tuning during a scan pauses it here; RESUME continues from this position
    let mut paused: Option<f64> = None;
    // blind voice/digital analysis of the current transmission (NFM)
    let mut probe = dsp::probe::Probe::default();
    let mut kind: Option<(String, bool)> = None; // (description, digital)
    let mut probe_at: Option<Instant> = None;
    let mut status = String::new();
    let meter = ChannelMeter::new(4096);
    let mut fast: Option<Fast> = None;
    let mut goto_window: Option<usize> = p.scan.as_ref().map(|_| 0);
    let mut tx_seen = false;
    // channels that held the scanner for 15 s (carriers, beacons, interference): skipped for 15 minutes
    let mut snoozed: Vec<(f64, Instant)> = vec![];
    let mut raw: Vec<num_complex::Complex32> = vec![];
    let mut txrec = TxRecorder::new(ctx.cfg.subdir("radio").join("transmissions"), AUDIO_RATE);
    let mut auto_rec = ctx.shared.lock().radio.auto_record;
    let mut nr = !ctx.shared.lock().radio.noise_reduction_off;
    let mut denoise = dsp::denoise::Denoise::new(AUDIO_RATE as f32);
    let mut wav: Option<(hound::WavWriter<std::io::BufWriter<std::fs::File>>, std::path::PathBuf, u64)> = None;
    let set_scan = |s: &mut crate::state::Shared, sc: &Option<ScanCfg>| {
        s.radio.scan_range = sc.as_ref().map(|c| (c.start_hz, c.end_hz, scanplan::norm_step(c.step_hz)));
        let n = sc.as_ref().map(|c| scanplan::channels(c.start_hz, c.end_hz, c.step_hz).len()).unwrap_or(0);
        s.radio.scan_levels = vec![f32::NAN; n];
    };
    set_scan(&mut ctx.shared.lock(), &scan);
    if let Some(sc) = &scan { fast = Some(Fast::new(sc)); }
    {
        let mut s = ctx.shared.lock();
        if chain.demod == Demod::Wfm {
            if rds.info.groups > 0 { s.radio.rds = Some(rds.info.clone()); }
            s.radio.stereo = rds.stereo;
            if let Some(n) = rds.info.label() { s.learn_station(freq, &n, &ctx.cfg.store_dir()); }
        } else {
            s.radio.rds = None;
            s.radio.stereo = false;
        }
        s.radio.freq_hz = freq;
        s.radio.audio_ok = audio.is_some();
        s.radio.scanning = scan.is_some();
    }
    // forget everything learned about the previous channel
    macro_rules! reset_channel {
        () => {{
            ctcss.reset();
            denoise.reset();
            probe = Default::default();
            kind = None;
            probe_at = None;
            tone = None;
            tx_seen = false;
        }};
    }
    while !ctx.stopped() {
        let mut retune = None;
        while let Ok(c) = ctx.rx.try_recv() {
            match c {
                Cmd::Tune(f) => {
                    if scan.is_some() && paused.is_none() {
                        paused = Some(freq);
                        crate::info!("radio", "scan paused at {:.4} MHz (tuned by hand)", freq / 1e6);
                    }
                    retune = Some(f);
                }
                Cmd::ScanResume => {
                    if let Some(p) = paused.take() {
                        crate::info!("radio", "scan resumed from {:.4} MHz", p / 1e6);
                        retune = Some(p);
                        force_hop = true;
                    }
                }
                Cmd::Gain(g) => src.set_gain(g)?,
                Cmd::Demod(d) => {
                    chain = Chain::new(d);
                    floor_hist.clear();
                    ctx.update_active(|a| a.detail = d.name().into());
                    crate::info!("radio", "demod → {}", d.name());
                }
                Cmd::Squelch(s) => squelch = s,
                Cmd::ScanSkip { lockout } => {
                    if lockout && !lockouts.iter().any(|f| (f - freq).abs() < 1.0) {
                        lockouts.push(freq);
                        crate::info!("radio", "locked out {:.4} MHz", freq / 1e6);
                    }
                    force_hop = true;
                }
                Cmd::Record(on) => {
                    if let Some((w, p, n)) = wav.take() {
                        let _ = w.finalize();
                        crate::okay!("radio", "recording saved: {} ({:.0} s)", p.display(), n as f64 / AUDIO_RATE as f64);
                    }
                    if on {
                        let name = format!("{}_{:.4}MHz_{}.wav", chrono::Local::now().format("%Y%m%d_%H%M%S"), freq / 1e6, chain.demod.name());
                        let p = ctx.cfg.subdir("radio").join(name);
                        let spec = hound::WavSpec { channels: 1, sample_rate: AUDIO_RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
                        match hound::WavWriter::create(&p, spec) {
                            Ok(w) => { crate::okay!("radio", "recording audio → {}", p.display()); wav = Some((w, p, 0)); }
                            Err(e) => crate::error!("radio", "cannot record: {e}"),
                        }
                    }
                }
                Cmd::Volume(v) => volume = v,
                Cmd::Scan(s) => {
                    if let Some(sc) = &s {
                        crate::info!("radio", "scanning {:.4}–{:.4} MHz step {:.1} kHz", sc.start_hz / 1e6, sc.end_hz / 1e6, sc.step_hz / 1e3);
                        fast = Some(Fast::new(sc));
                        goto_window = Some(0);
                    } else {
                        fast = None;
                        crate::info!("radio", "scan stopped at {:.4} MHz", freq / 1e6);
                    }
                    {
                        let mut sh = ctx.shared.lock();
                        sh.radio.scanning = s.is_some();
                        set_scan(&mut sh, &s);
                    }
                    scan = s;
                    paused = None;
                }
                _ => {}
            }
        }
        // fast scan: move the hardware to a new window and measure it
        if let (Some(w), Some(fs)) = (goto_window.take(), fast.as_mut()) {
            if paused.is_none() && retune.is_none() && !fs.wins.is_empty() {
                if let Some(sv) = txrec.finish() { report_saved(&ctx, &sv); }
                fs.win = w % fs.wins.len();
                fs.cands.clear();
                fs.measure = true;
                fs.remeasures = 0;
                fs.visits += 1;
                let win = &fs.wins[fs.win];
                let c = win.center;
                // park on a different channel of the window each visit (never a locked-out one), so
                // the display shows the scan moving even when one window covers the whole range
                let n = win.chans.len();
                let free = (0..n).map(|k| win.chans[(fs.visits + k) % n]).find(|&i| !lockouts.iter().any(|f| (f - fs.chans[i]).abs() < fs.step / 2.0));
                freq = fs.chans[free.unwrap_or(win.chans[0])];
                let moved = (c - center).abs() > 0.5;
                if moved { src.set_center(c as u32)?; center = c; }
                nco = Nco::new(center - freq, RATE as f64);
                // ~150 ms after a hardware hop: drop samples still in flight from the previous window
                settle = if moved { 3 } else { 0 };
                reset_channel!();
                opened_at = None;
                closed_since = Instant::now() - Duration::from_secs(10);
                ctx.update_active(|a| a.center_hz = freq);
                let mut sh = ctx.shared.lock();
                sh.radio.freq_hz = freq;
                sh.radio.squelch_open = false;
                sh.radio.scan_status = "SCANNING: checking ~1 MHz of channels at a time, stops when someone transmits".into();
            }
        }
        if let Some(f) = retune {
            if fast.is_none() || paused.is_some() { if (f - freq).abs() > 1e6 { floor_hist.clear(); } }
            reset_channel!();
            freq = f;
            center = (freq - OFFSET).round();
            src.set_center(center as u32)?;
            nco = Nco::new(center - freq, RATE as f64);
            settle = 2;
            ctx.update_active(|a| a.center_hz = f);
            ctx.shared.lock().radio.freq_hz = f;
        }
        src.read(&mut iq, chunk)?;
        let measuring = settle == 0 && paused.is_none() && fast.as_ref().map(|f| f.measure).unwrap_or(false);
        if measuring { raw.clear(); raw.extend_from_slice(&iq); }
        // listening by hand: learn the noise from empty-looking channels next to this one,
        // so the squelch can never sit below the noise (auto gain lifts it well above -45 dB)
        let manual = fast.is_none() || paused.is_some();
        if manual && settle == 0 && chain.demod != Demod::Wfm {
            manual_tick += 1;
            if manual_tick % 4 == 1 {
                let bw = channel_bw(chain.demod) as f64;
                let mut nb = vec![];
                for k in 1..=6 { for sgn in [-1.0, 1.0] {
                    let f = freq + sgn * k as f64 * 30_000.0;
                    if (f - center).abs() > SCAN_DC_GAP && (f - center).abs() < SCAN_HALF { nb.push(f); }
                } }
                let lv = meter.measure(&iq, RATE as f64, center, &nb, bw);
                let noise = scanplan::median(&lv);
                if noise.is_finite() {
                    floor_hist.push_back(noise);
                    if floor_hist.len() > 40 { floor_hist.pop_front(); }
                }
            }
        }
        nco.mix(&mut iq);
        stage1.process(&iq, &mut mid);
        spec.feed(&mid);
        if let Some(r) = spec.take_db() {
            ctx.publish_spectrum(r, freq, MID as f64);
        }
        if settle > 0 {
            settle -= 1;
            continue;
        }
        if measuring {
            // one FFT over the whole window: level of every channel in it, then jump to the active ones
            let fs = fast.as_mut().unwrap();
            fs.measure = false;
            let win = &fs.wins[fs.win];
            let freqs: Vec<f64> = win.chans.iter().map(|&i| fs.chans[i]).collect();
            let half_bw = (channel_bw(chain.demod) as f64).min(fs.step * 0.45);
            let lv = meter.measure(&raw, RATE as f64, center, &freqs, half_bw);
            let noise = scanplan::median(&lv);
            if noise.is_finite() {
                floor_hist.push_back(noise);
                if floor_hist.len() > 200 { floor_hist.pop_front(); }
            }
            snoozed.retain(|(_, t)| t.elapsed() < Duration::from_secs(900));
            let near = |a: f64, b: f64| (a - b).abs() < fs.step / 2.0;
            let mut c: Vec<(usize, f32)> = win.chans.iter().copied().zip(lv.iter().copied())
                .filter(|(i, p)| *p > noise + 6.0 && *p > squelch - 3.0
                    && !lockouts.iter().any(|f| near(*f, fs.chans[*i]))
                    && !snoozed.iter().any(|(f, _)| near(*f, fs.chans[*i])))
                .collect();
            c.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
            {
                let mut sh = ctx.shared.lock();
                for (&i, &p) in win.chans.iter().zip(&lv) {
                    // keep recent activity visible: decay 3 dB per pass instead of overwriting
                    if let Some(v) = sh.radio.scan_levels.get_mut(i) { *v = if v.is_finite() { (*v - 3.0).max(p) } else { p }; }
                }
            }
            fs.cands = c.into_iter().map(|x| x.0).collect();
            match fs.cands.pop_front() {
                Some(i) => {
                    freq = fs.chans[i];
                    nco = Nco::new(center - freq, RATE as f64);
                    reset_channel!();
                    opened_at = None;
                    closed_since = Instant::now() - Duration::from_secs(10);
                    ctx.update_active(|a| a.center_hz = freq);
                }
                None => goto_window = Some(fs.win + 1),
            }
            status = "SCANNING: checking ~1 MHz of channels at a time, stops when someone transmits".into();
            continue; // this block was mixed for the previous channel
        }
        // demodulate
        let sig;
        match chain.demod {
            Demod::Wfm => {
                sig = dsp::power_db(&mid);
                chain.fm.process(&mid, &mut af);
                if (rds_freq - freq).abs() > 1.0 {
                    rds = crate::dsp::rds::RdsDecoder::new(MID);
                    rds_freq = freq;
                    let mut s = ctx.shared.lock();
                    s.radio.rds = None;
                    s.radio.stereo = false;
                }
                rds.process(&af);
                chain.deemph.process(&mut af);
                chain.audio_lp.process(&af, &mut af2);
            }
            Demod::Nfm => {
                chain.stage2.process(&mid, &mut ch);
                sig = dsp::power_db(&ch);
                chain.fm.process(&ch, &mut af2);
                if sig > squelch {
                    if let Some(r) = ctcss.push(&af2) {
                        if r != tone {
                            if let Some(t) = r {
                                let code = dsp::ctcss::pmr_code(t).map(|c| format!(" (walkie privacy code {c})")).unwrap_or_default();
                                crate::data!("radio", "{:.5} MHz CTCSS tone {t:.1} Hz{code}", freq / 1e6);
                            }
                            tone = r;
                        }
                    }
                } else {
                    ctcss.reset();
                }
                // classify the transmission ~1.2 s after the squelch opens
                if sig > squelch {
                    probe.push(&ch, 0.0);
                    let t = *probe_at.get_or_insert_with(Instant::now);
                    if kind.is_none() && t.elapsed() > Duration::from_millis(1200) {
                        let r = probe.analyze("");
                        let digital = r.levels >= 2;
                        crate::debug!("radio", "{:.4} MHz looks like: {}", freq / 1e6, r.kind);
                        kind = Some((format!("{}{}", r.kind, r.baud.map(|b| format!(" · {b:.0} sym/s")).unwrap_or_default()), digital));
                        if let Some((k, _)) = &kind { ctx.shared.lock().discoveries.record(freq, 12_500.0, sig, 0.0, "radio", k); }
                    }
                } else if probe_at.map(|t| t.elapsed() > Duration::from_secs(3)).unwrap_or(false) {
                    probe = Default::default();
                    probe_at = None;
                    kind = None;
                }
                decoded.clear();
                dmr.process(&ch, &mut decoded);
                pocsag.process(&ch, &mut decoded);
                if !decoded.is_empty() {
                    let mut sh = ctx.shared.lock();
                    for d in decoded.drain(..) {
                        crate::data!(d.proto, "{:.5} MHz {} {}", freq / 1e6, d.from, d.summary);
                        sh.radio.digital.push_front((chrono::Local::now().format("%H:%M:%S").to_string(), d.proto.to_string(), format!("{} {}", d.from, d.summary)));
                        sh.radio.digital_at = Some(Instant::now());
                    }
                    sh.radio.digital.truncate(60);
                }
                af2.iter_mut().for_each(|v| *v *= 0.6);
            }
            Demod::Am => {
                chain.stage2.process(&mid, &mut ch);
                sig = dsp::power_db(&ch);
                af2.clear();
                af2.extend(ch.iter().map(|c| c.norm()));
                let mean = af2.iter().sum::<f32>() / af2.len().max(1) as f32;
                chain.am_agc += (mean - chain.am_agc) * 0.2;
                chain.dc.process(&mut af2);
                let g = 0.5 / chain.am_agc.max(1e-4);
                af2.iter_mut().for_each(|v| *v *= g);
            }
        }
        // voice noise reduction (AM / NFM): voice band + spectral subtraction of the hiss
        if nr && chain.demod != Demod::Wfm { denoise.process(&mut af2); }
        // while scanning, the squelch is at least 8 dB above the learned noise floor
        let floor = if floor_hist.len() >= if fast.is_none() || paused.is_some() { 3 } else { 8 } {
            let mut v: Vec<f32> = floor_hist.iter().copied().collect();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            Some(v[v.len() / 4])
        } else { None };
        let thresh = match (&scan, floor) {
            (Some(_), Some(f)) if paused.is_none() => squelch.max(f + 8.0),
            // by hand (AM/NFM): never below noise + 6 dB, so hiss alone can't open it
            (_, Some(f)) if chain.demod != Demod::Wfm => squelch.max(f + 6.0),
            _ => squelch,
        };
        let open = sig > thresh;
        let level = (af2.iter().map(|v| v * v).sum::<f32>() / af2.len().max(1) as f32).sqrt();
        if let Some(a) = &audio {
            if open {
                let out: Vec<f32> = af2.iter().map(|v| (v * volume).clamp(-1.0, 1.0)).collect();
                a.push(&out);
            } else {
                a.push(&vec![0.0; af2.len()]);
            }
        }
        if let Some((w, _, n)) = wav.as_mut() {
            // what you hear (silence while the squelch is closed), before the volume control
            for v in &af2 {
                let x = if open { (v.clamp(-1.0, 1.0) * 32000.0) as i16 } else { 0 };
                let _ = w.write_sample(x);
            }
            *n += af2.len() as u64;
        }
        // auto-record: every transmission to its own audio + IQ file
        let saved = if auto_rec {
            let chan_iq = if chain.demod == Demod::Wfm { None } else { Some(&ch[..]) };
            txrec.push(Instant::now(), open, freq, chain.demod.name(), &af2, chan_iq)
        } else {
            txrec.finish()
        };
        if let Some(sv) = saved { report_saved(&ctx, &sv); }
        // scanner logic
        // a channel that never goes quiet (data beacon, interference) must not hold the scanner forever
        let digital_now = kind.as_ref().map(|k| k.1).unwrap_or(false)
            || ctx.shared.lock().radio.digital_at.map(|t| t.elapsed() < Duration::from_secs(2)).unwrap_or(false);
        if open && digital_now && paused.is_none() && scan.as_ref().map(|s| s.voice_only).unwrap_or(false) && !force_hop {
            crate::info!("radio", "{:.4} MHz is digital ({}) — skipped (voice only)", freq / 1e6, kind.as_ref().map(|k| k.0.as_str()).unwrap_or("decoded data"));
            force_hop = true;
        }
        let stuck = scan.is_some() && paused.is_none() && opened_at.map(|t| t.elapsed() > Duration::from_secs(15)).unwrap_or(false);
        if open { tx_seen = true; }
        if open && !force_hop && !stuck {
            status = format!("STOPPED: activity on {:.4} MHz (resumes 1.5 s after it ends)", freq / 1e6);
            if opened_at.is_none() {
                opened_at = Some(Instant::now());
                if scan.is_some() {
                    crate::data!("scan", "HIT {:.4} MHz {:.1} dB", freq / 1e6, sig);
                    let mut s = ctx.shared.lock();
                    s.radio.hits.push_front((chrono::Local::now().format("%H:%M:%S").to_string(), freq, sig));
                    let k = format!("{} transmission (scanner)", chain.demod.name());
                    s.discoveries.record(freq, 12_500.0, sig, sig - thresh + 8.0, "scanner", &k);
                    s.radio.hits.truncate(100);
                }
            }
            closed_since = Instant::now();
        } else {
            opened_at = None;
            if let (Some(sc), None) = (&scan, paused) {
                if !force_hop && !stuck && closed_since.elapsed() < Duration::from_millis(1500) && closed_since.elapsed() > Duration::from_millis(60) {
                    status = format!("waiting on {:.4} MHz in case they reply…", freq / 1e6);
                }
                // hang 1.5 s after activity, otherwise hop every ~100 ms
                if force_hop || stuck || closed_since.elapsed() > Duration::from_millis(1500) || closed_since.elapsed() < Duration::from_millis(60) {
                    let natural = !force_hop && !stuck && tx_seen;
                    if stuck {
                        crate::info!("radio", "{:.4} MHz has been on for 15 s (carrier, beacon or interference) — skipped for 15 minutes, recording dropped", freq / 1e6);
                        snoozed.push((freq, Instant::now()));
                        txrec.discard();
                    }
                    force_hop = false;
                    status = "SCANNING: checking ~1 MHz of channels at a time, stops when someone transmits".into();
                    floor_hist.push_back(sig);
                    if floor_hist.len() > 200 { floor_hist.pop_front(); }
                    {
                        let mut sh = ctx.shared.lock();
                        let i = ((freq - sc.start_hz) / scanplan::norm_step(sc.step_hz)).round();
                        if i >= 0.0 { if let Some(v) = sh.radio.scan_levels.get_mut(i as usize) { *v = if v.is_finite() { (*v - 3.0).max(sig) } else { sig }; } }
                    }
                    opened_at = None;
                    if let Some(fs) = fast.as_mut() {
                        if natural && fs.remeasures < 3 {
                            // a transmission just ended: look at this window again before moving on
                            fs.remeasures += 1;
                            fs.cands.clear();
                            fs.measure = true;
                            tx_seen = false;
                        } else if let Some(i) = fs.cands.pop_front() {
                            freq = fs.chans[i];
                            nco = Nco::new(center - freq, RATE as f64);
                            reset_channel!();
                            closed_since = Instant::now() - Duration::from_secs(10);
                            ctx.update_active(|a| a.center_hz = freq);
                        } else {
                            goto_window = Some(fs.win + 1);
                        }
                    }
                }
            }
        }
        let mut s = ctx.shared.lock();
        if chain.demod == Demod::Wfm {
            if rds.info.groups > 0 { s.radio.rds = Some(rds.info.clone()); }
            s.radio.stereo = rds.stereo;
            if let Some(n) = rds.info.label() { s.learn_station(freq, &n, &ctx.cfg.store_dir()); }
        } else {
            s.radio.rds = None;
            s.radio.stereo = false;
        }
        auto_rec = s.radio.auto_record;
        nr = !s.radio.noise_reduction_off;
        s.radio.tx_recording = txrec.active().map(|(p, t)| (p.clone(), t));
        s.radio.recording = wav.as_ref().map(|(_, p, n)| (p.clone(), *n as f32 / AUDIO_RATE as f32));
        s.radio.scan_paused = paused;
        s.radio.signal_kind = kind.as_ref().map(|k| k.0.clone());
        s.radio.scan_status = match (scan.is_some(), paused) {
            (true, Some(p)) => format!("PAUSED — you tuned by hand; RESUME continues from {:.4} MHz", p / 1e6),
            (true, None) => status.clone(),
            _ => String::new(),
        };
        s.radio.scan_threshold = thresh;
        s.radio.lockouts = lockouts.clone();
        s.radio.freq_hz = freq;
        s.radio.ctcss = if chain.demod == Demod::Nfm { tone } else { None };
        if let (true, Some(sc)) = (open, &scan) {
            let i = ((freq - sc.start_hz) / sc.step_hz).round();
            if i >= 0.0 { if let Some(v) = s.radio.scan_levels.get_mut(i as usize) { *v = sig; } }
        }
        s.radio.signal_db = sig;
        s.radio.squelch_open = open;
        s.radio.audio_level = level;
    }
    if let Some((w, p, n)) = wav.take() {
        let _ = w.finalize();
        crate::okay!("radio", "recording saved: {} ({:.0} s)", p.display(), n as f64 / AUDIO_RATE as f64);
    }
    if let Some(sv) = txrec.finish() { report_saved(&ctx, &sv); }
    {
        let mut s = ctx.shared.lock();
        s.radio.recording = None;
        s.radio.tx_recording = None;
    }
    Ok(())
}

fn report_saved(ctx: &Ctx, sv: &scanplan::Saved) {
    crate::okay!("radio", "transmission {:.4} MHz saved ({:.1} s): {}", sv.freq / 1e6, sv.secs, sv.audio.display());
    let mut s = ctx.shared.lock();
    s.radio.tx_saved.push_front((chrono::Local::now().format("%H:%M:%S").to_string(), sv.freq, sv.secs, sv.audio.clone()));
    s.radio.tx_saved.truncate(200);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::testutil::Harness;

    const PMR1: f64 = 446.00625e6; // the only active channel in the simulator's PMR446 band

    fn pmr_scan(squelch_db: f32) -> Params {
        Params {
            freq_hz: PMR1,
            demod: Demod::Nfm,
            squelch_db,
            volume: 0.0,
            scan: Some(ScanCfg { start_hz: PMR1, end_hz: 446.09375e6, step_hz: 12_500.0, voice_only: false }),
        }
    }

    /// Simulator noise in a 12.5 kHz channel sits at about -55 dB; -45 dB is a sensible squelch.
    const SQUELCH: f32 = -45.0;

    /// The scanner must stop on the busy channel, log the hit and add it to the findings.
    #[test]
    fn scanner_stops_on_the_active_channel() {
        let mut h = Harness::start("radio-scan", |_| {}, |ctx| run(ctx, pmr_scan(SQUELCH)));
        assert!(h.wait_for(60, |s| s.radio.hits.len() >= 2), "scanner never stopped twice");
        let (hits, thresh, found) = {
            let s = h.shared.lock();
            (s.radio.hits.clone(), s.radio.scan_threshold, s.discoveries.items.iter().any(|f| (f.freq - PMR1).abs() < 1.0 && f.sources.iter().any(|x| x == "scanner")))
        };
        h.finish().unwrap();
        assert!(hits.iter().any(|(_, f, _)| (f - PMR1).abs() < 1.0), "never stopped on the busy channel");
        for (_, f, _) in &hits { assert!((f - PMR1).abs() < 1.0, "stopped on {:.5} MHz", f / 1e6); }
        assert!(thresh >= SQUELCH, "threshold below the squelch: {thresh}");
        assert!(found, "hit not added to findings");
    }

    /// Listening by hand with the squelch far below the noise: the learned noise floor keeps it
    /// shut on an empty channel, while a real transmission still opens it.
    #[test]
    fn manual_squelch_never_below_noise() {
        let quiet = 446.15625e6;
        let p = Params { freq_hz: quiet, demod: Demod::Nfm, squelch_db: -100.0, volume: 0.0, scan: None };
        let mut h = Harness::start("radio-autosq", |_| {}, move |ctx| run(ctx, p));
        assert!(h.wait_for(20, |s| s.radio.scan_threshold > -90.0 && s.radio.scan_threshold < -1.0), "noise floor never learned");
        std::thread::sleep(Duration::from_millis(1500));
        let mut opened = 0;
        for _ in 0..30 { if h.shared.lock().radio.squelch_open { opened += 1; } std::thread::sleep(Duration::from_millis(50)); }
        assert!(opened <= 2, "squelch kept opening on an empty channel ({opened}/30)");
        h.tx.send(Cmd::Tune(PMR1)).unwrap();
        assert!(h.wait_for(30, |s| s.radio.squelch_open), "a real transmission no longer opens the squelch");
        h.finish().unwrap();
    }

    /// Lock-out takes the channel out of the rotation for the rest of the scan.
    #[test]
    fn lockout_skips_channel() {
        let mut h = Harness::start("radio-lock", |_| {}, |ctx| run(ctx, pmr_scan(SQUELCH)));
        assert!(h.wait_for(60, |s| s.radio.squelch_open && (s.radio.freq_hz - PMR1).abs() < 1.0), "never stopped on the busy channel");
        h.tx.send(Cmd::ScanSkip { lockout: true }).unwrap();
        assert!(h.wait_for(10, |s| s.radio.lockouts.iter().any(|f| (f - PMR1).abs() < 1.0)), "lockout not recorded");
        let on_pmr1 = |s: &crate::state::Shared| s.radio.hits.iter().filter(|(_, f, _)| (f - PMR1).abs() < 1.0).count();
        let before = on_pmr1(&h.shared.lock());
        std::thread::sleep(std::time::Duration::from_secs(6));
        let s = h.shared.lock();
        assert_eq!(on_pmr1(&s), before, "stopped again on a locked-out channel");
        assert!((s.radio.freq_hz - PMR1).abs() > 1.0);
    }

    /// With the squelch below the noise the scanner used to treat noise as activity and sit on
    /// every channel until the 20 s release. The fast scan measures the noise of the whole
    /// window first, so it never opens on plain noise.
    #[test]
    fn squelch_below_noise_does_not_stall_the_scanner() {
        let mut h = Harness::start("radio-low-sq", |_| {}, |ctx| run(ctx, pmr_scan(-100.0)));
        // the scan starts on the busy channel; after its burst it must move on within a few seconds
        // and visit several channels, not sit on noise
        let mut seen = std::collections::BTreeSet::new();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(12);
        while std::time::Instant::now() < until {
            seen.insert(h.shared.lock().radio.freq_hz as u64);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(seen.len() >= 4, "only visited {} channels in 12 s: {seen:?}", seen.len());
        assert!(h.shared.lock().radio.scan_threshold > -100.0, "noise floor never learned");
    }
    /// Scanning most of the airband (1,800 channels at 8.33 kHz) must find the simulated
    /// controller at 124.8 within one or two passes; one channel at a time a pass took ~7 min.
    /// The range leaves out the simulator's 119.35 (talks non-stop) and 121.5 (bare carrier).
    #[test]
    fn fast_scan_covers_the_airband_in_seconds() {
        let p = Params {
            freq_hz: 122e6,
            demod: Demod::Am,
            squelch_db: -60.0,
            volume: 0.0,
            scan: Some(ScanCfg { start_hz: 122e6, end_hz: 137e6, step_hz: 8.33e3, voice_only: false }),
        };
        let mut h = Harness::start("radio-air", |_| {}, move |ctx| run(ctx, p));
        let t0 = std::time::Instant::now();
        let ok = h.wait_for(45, |s| s.radio.hits.iter().any(|(_, f, _)| (f - 124.8e6).abs() < 1.0));
        let took = t0.elapsed();
        let hits: Vec<String> = h.shared.lock().radio.hits.iter().map(|h| format!("{:.4}", h.1 / 1e6)).collect();
        h.finish().unwrap();
        assert!(ok, "124.8 not found in {took:?}; hits {hits:?}");
        // every stop is on the 8.33 kHz grid (a typed 8.33 used to drift 7 kHz over the band)
        let s = h.shared.lock();
        for (_, f, _) in &s.radio.hits {
            let k = (f - 122e6) / (25e3 / 3.0);
            assert!((k - k.round()).abs() < 1e-3, "{f} off the grid");
        }
    }

    /// Auto-record saves each walkie-talkie transmission as audio + 48 kHz IQ.
    #[test]
    fn auto_record_saves_each_transmission() {
        let mut h = Harness::start("radio-rec", |s| s.radio.auto_record = true, |ctx| run(ctx, pmr_scan(SQUELCH)));
        assert!(h.wait_for(30, |s| !s.radio.tx_saved.is_empty()), "nothing saved");
        let (_, f, secs, path) = h.shared.lock().radio.tx_saved[0].clone();
        h.finish().unwrap();
        assert!((f - PMR1).abs() < 1.0 && secs > 0.4, "{f} {secs}");
        let a = hound::WavReader::open(&path).unwrap();
        assert_eq!((a.spec().channels, a.spec().sample_rate), (1, 48_000));
        let iq = path.with_file_name(path.file_stem().unwrap().to_string_lossy().to_string() + "_iq48k.wav");
        let b = hound::WavReader::open(&iq).unwrap();
        assert_eq!(b.spec().channels, 2);
        assert!(path.starts_with(h.dir.join("radio").join("transmissions")));
    }
}

