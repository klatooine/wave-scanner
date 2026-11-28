//! Raw IQ diagnostic captures: record exactly what the dongle delivers (unsigned 8-bit I/Q,
//! the RTL-SDR's native `.cu8` format, readable by GQRX / SDR++ / inspectrum / numpy) together
//! with a JSON sidecar holding the tuning (frequency, gain, sample rate, ppm, time) and a
//! health report: DC offset, I/Q balance, ADC usage, clipping, noise floor and the carriers
//! seen. `analyse` re-reads a capture and writes a text report plus a spectrum/waterfall PNG,
//! so a capture can be inspected later without the dongle.
use crate::config::Config;
use anyhow::{bail, Context, Result};
use num_complex::Complex32;
use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

const SRC: &str = "capture";
/// FFT size for the averaged spectrum and the waterfall
const NFFT: usize = 4096;

#[derive(clap::Args, Clone, Debug)]
pub struct CaptureArgs {
    /// Centre frequencies in MHz (several = one capture each), e.g. 145.5 or 118,145.5,433.92
    #[arg(long, value_delimiter = ',', required = true)]
    pub freq: Vec<f64>,
    /// Sample rate in MS/s
    #[arg(long, default_value_t = 2.048)]
    pub rate: f64,
    /// Gains in dB or "auto" (several = one capture each, e.g. auto,0,20,30,40,49.6)
    #[arg(long, value_delimiter = ',', default_value = "config")]
    pub gain: Vec<String>,
    /// Seconds to record per capture
    #[arg(long, default_value_t = 2.0)]
    pub secs: f64,
    /// Free text stored in the metadata (antenna, location, what you expect to hear)
    #[arg(long, default_value = "")]
    pub label: String,
    /// Output folder (default: <data dir>/iq)
    #[arg(long)]
    pub out: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Meta {
    pub format: String,
    pub center_hz: f64,
    pub sample_rate: u32,
    /// None = automatic gain
    pub gain_db: Option<f32>,
    pub ppm: i32,
    pub bias_tee: bool,
    pub source: String,
    pub started_utc: String,
    pub started_local: String,
    pub duration_s: f64,
    pub samples: u64,
    /// samples thrown away after tuning, before recording (tuner/AGC settling)
    pub settle_samples: u64,
    pub label: String,
    pub stats: Option<Stats>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Carrier {
    pub freq_hz: f64,
    pub offset_hz: f64,
    pub snr_db: f32,
    pub width_hz: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stats {
    /// mean power of the raw samples
    pub power_dbfs: f32,
    /// mean I and Q in raw ADC codes (ideal 127.4)
    pub mean_i: f32,
    pub mean_q: f32,
    /// RMS of I and Q in ADC codes
    pub rms_i: f32,
    pub rms_q: f32,
    /// I/Q amplitude imbalance in dB
    pub iq_imbalance_db: f32,
    /// distinct ADC codes seen (of 256); few codes = gain far too low
    pub codes_used: u32,
    /// lowest/highest code seen
    pub code_min: u8,
    pub code_max: u8,
    /// fraction of samples at 0 or 255 (ADC clipping = overload)
    pub clip_fraction: f64,
    /// median of the averaged spectrum (dBFS per bin)
    pub noise_floor_db: f32,
    /// strongest bin above the median
    pub peak_over_floor_db: f32,
    /// level of the centre (DC) spike above the floor
    pub dc_spike_db: f32,
    /// spectral shape: floor at the band edges vs. the middle (anti-alias roll-off), dB
    pub edge_rolloff_db: f32,
    /// fraction of FFT frames whose power differs >3 dB from the median frame (bursts/AGC pumping)
    pub unsteady_frames: f64,
    pub carriers: Vec<Carrier>,
    pub verdict: Vec<String>,
}

fn parse_gain(s: &str, cfg: &Config) -> Result<Option<f32>> {
    match s.trim().to_lowercase().as_str() {
        "config" => Ok(cfg.gain_db),
        "auto" | "agc" => Ok(None),
        v => Ok(Some(v.parse::<f32>().with_context(|| format!("bad gain `{v}` (dB or auto)"))?)),
    }
}

fn to_u8(v: f32) -> u8 {
    (v * 128.0 + 127.4).round().clamp(0.0, 255.0) as u8
}

/// Record every (frequency × gain) combination; returns the written `.cu8` paths.
pub fn run(cfg: &Config, a: &CaptureArgs) -> Result<Vec<PathBuf>> {
    let dir = a.out.clone().unwrap_or_else(|| cfg.subdir("iq"));
    std::fs::create_dir_all(&dir)?;
    let rate = (a.rate * 1e6).round() as u32;
    let gains: Vec<Option<f32>> = a.gain.iter().map(|g| parse_gain(g, cfg)).collect::<Result<_>>()?;
    let mut out = vec![];
    for &f in &a.freq {
        for &g in &gains {
            let p = capture_one(cfg, f * 1e6, rate, g, a.secs, &a.label, &dir)?;
            out.push(p);
        }
    }
    Ok(out)
}

/// One capture: open the dongle at this tuning, let it settle, record `secs` seconds.
pub fn capture_one(cfg: &Config, center_hz: f64, rate: u32, gain: Option<f32>, secs: f64, label: &str, dir: &Path) -> Result<PathBuf> {
    let mut c = cfg.clone();
    c.gain_db = gain;
    let mut src = super::open(&c, center_hz.round() as u32, rate)?;
    let now = chrono::Utc::now();
    let gtxt = gain.map(|g| format!("{g:.1}dB")).unwrap_or_else(|| "auto".into());
    let stem = format!("{}_{:.4}MHz_{}ksps_{}{}", now.with_timezone(&chrono::Local).format("%Y%m%d-%H%M%S"), center_hz / 1e6, rate / 1000, gtxt,
        if cfg.simulate { "_SIM" } else { "" });
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{stem}.cu8"));
    let mut w = BufWriter::new(std::fs::File::create(&path).with_context(|| format!("create {}", path.display()))?);
    let mut buf = vec![];
    // ~0.25 s to let the tuner PLL and the gain settle (and flush rtl_tcp's buffer of the old tuning)
    let settle = (rate / 4) as usize;
    src.read(&mut buf, settle)?;
    let total = (secs * rate as f64) as u64;
    let chunk = (rate / 10) as usize;
    let mut done = 0u64;
    let mut bytes = Vec::with_capacity(chunk * 2);
    while done < total {
        let n = chunk.min((total - done) as usize);
        src.read(&mut buf, n)?;
        bytes.clear();
        for s in &buf {
            bytes.push(to_u8(s.re));
            bytes.push(to_u8(s.im));
        }
        w.write_all(&bytes)?;
        done += n as u64;
    }
    w.flush()?;
    let source = src.describe();
    drop(src);
    let mut meta = Meta {
        format: "cu8 (interleaved unsigned 8-bit I,Q; value = (code-127.4)/128)".into(),
        center_hz,
        sample_rate: rate,
        gain_db: gain,
        ppm: cfg.ppm,
        bias_tee: cfg.bias_tee,
        source,
        started_utc: now.to_rfc3339(),
        started_local: now.with_timezone(&chrono::Local).to_rfc3339(),
        duration_s: done as f64 / rate as f64,
        samples: done,
        settle_samples: settle as u64,
        label: label.to_string(),
        stats: None,
    };
    let raw = std::fs::read(&path)?;
    let (stats, rows) = analyse_bytes(&raw, &meta);
    meta.stats = Some(stats);
    std::fs::write(path.with_extension("json"), serde_json::to_string_pretty(&meta)?)?;
    write_outputs(&path, &meta, &rows)?;
    crate::okay!(SRC, "{} — {}", path.display(), summary(&meta));
    Ok(path)
}

fn summary(m: &Meta) -> String {
    let s = m.stats.as_ref();
    format!("{:.4} MHz gain {} power {:.1} dBFS, floor {:.1} dB, {} carriers, clip {:.3}%",
        m.center_hz / 1e6, m.gain_db.map(|g| format!("{g:.1}")).unwrap_or("auto".into()),
        s.map(|s| s.power_dbfs).unwrap_or(0.0), s.map(|s| s.noise_floor_db).unwrap_or(0.0),
        s.map(|s| s.carriers.len()).unwrap_or(0), s.map(|s| s.clip_fraction * 100.0).unwrap_or(0.0))
}

/// Re-analyse an existing capture (`.cu8`, with its `.json` next to it if present).
pub fn analyse(path: &Path, center_mhz: Option<f64>, rate_msps: Option<f64>) -> Result<String> {
    let mut f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut raw = vec![];
    f.read_to_end(&mut raw)?;
    if raw.len() < NFFT * 2 { bail!("capture too short ({} bytes)", raw.len()); }
    let mut meta: Meta = std::fs::read_to_string(path.with_extension("json")).ok()
        .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if let Some(c) = center_mhz { meta.center_hz = c * 1e6; }
    if let Some(r) = rate_msps { meta.sample_rate = (r * 1e6) as u32; }
    if meta.sample_rate == 0 { bail!("no .json sidecar: pass --freq and --rate"); }
    meta.samples = (raw.len() / 2) as u64;
    let (stats, rows) = analyse_bytes(&raw, &meta);
    meta.stats = Some(stats);
    write_outputs(path, &meta, &rows)?;
    Ok(report(&meta))
}

/// Compute the health statistics; also returns the waterfall rows (dB, fft-shifted).
fn analyse_bytes(raw: &[u8], meta: &Meta) -> (Stats, Vec<Vec<f32>>) {
    let n = raw.len() / 2;
    let mut hist = [0u64; 256];
    let (mut si, mut sq, mut si2, mut sq2) = (0f64, 0f64, 0f64, 0f64);
    for p in raw.chunks_exact(2) {
        hist[p[0] as usize] += 1;
        hist[p[1] as usize] += 1;
        let (i, q) = (p[0] as f64, p[1] as f64);
        si += i; sq += q; si2 += i * i; sq2 += q * q;
    }
    let nf = n.max(1) as f64;
    let (mi, mq) = (si / nf, sq / nf);
    let rms_i = (si2 / nf - mi * mi).max(0.0).sqrt();
    let rms_q = (sq2 / nf - mq * mq).max(0.0).sqrt();
    let lut = super::u8_lut();
    let samples: Vec<Complex32> = raw.chunks_exact(2).map(|p| Complex32::new(lut[p[0] as usize], lut[p[1] as usize])).collect();
    let power = crate::dsp::power_db(&samples);
    let codes_used = hist.iter().filter(|&&c| c > 0).count() as u32;
    let code_min = hist.iter().position(|&c| c > 0).unwrap_or(0) as u8;
    let code_max = hist.iter().rposition(|&c| c > 0).unwrap_or(0) as u8;
    let clip = (hist[0] + hist[255]) as f64 / (2.0 * nf);

    // Welch spectrum with the DC (mean) left in, so the DC spike is measured too
    let fft = FftPlanner::new().plan_fft_forward(NFFT);
    let win: Vec<f32> = (0..NFFT).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / NFFT as f32).cos()).collect();
    let wpow: f32 = win.iter().map(|w| w * w).sum();
    let frames = n / NFFT;
    // waterfall: at most ~400 rows, each the average of `per_row` frames
    let per_row = (frames / 400).max(1);
    let mut acc = vec![0f64; NFFT];
    let mut row = vec![0f32; NFFT];
    let mut rows = vec![];
    let mut frame_pow = vec![];
    let mut b = vec![Complex32::default(); NFFT];
    for (k, fr) in samples.chunks_exact(NFFT).enumerate() {
        for ((o, s), w) in b.iter_mut().zip(fr).zip(&win) { *o = s * w; }
        fft.process(&mut b);
        for (j, v) in b.iter().enumerate() {
            let p = v.norm_sqr() / wpow;
            acc[j] += p as f64;
            row[j] += p;
        }
        frame_pow.push(crate::dsp::power_db(fr));
        if (k + 1) % per_row == 0 {
            rows.push(shift_db(&row, per_row as f32));
            row.iter_mut().for_each(|v| *v = 0.0);
        }
    }
    let avg: Vec<f32> = shift_db(&acc.iter().map(|&v| v as f32).collect::<Vec<_>>(), frames.max(1) as f32);
    let floor = crate::dsp::noise_floor(&avg);
    let mid = NFFT / 2;
    // DC spike: centre ±2 bins vs the floor around it
    let dc = avg[mid - 2..=mid + 2].iter().cloned().fold(f32::MIN, f32::max) - floor;
    let edge = {
        let e = NFFT / 20;
        let mut v: Vec<f32> = avg[..e].iter().chain(&avg[NFFT - e..]).cloned().collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        floor - v[v.len() / 2]
    };
    // carriers: smooth a little, find peaks 8 dB above the floor, skip the DC spike
    let bin_hz = meta.sample_rate as f64 / NFFT as f64;
    let sm: Vec<f32> = (0..NFFT).map(|i| {
        let a = i.saturating_sub(1);
        let z = (i + 1).min(NFFT - 1);
        avg[a..=z].iter().sum::<f32>() / (z - a + 1) as f32
    }).collect();
    let peaks = crate::dsp::find_peaks(&sm, 8.0, (5_000.0 / bin_hz).ceil() as usize + 1, 40);
    let mut carriers = vec![];
    let mut peak_over = 0f32;
    for (i, v) in peaks {
        if (i as i64 - mid as i64).abs() <= 3 { continue; }
        let snr = v - floor;
        peak_over = peak_over.max(snr);
        // width at -6 dB from the peak
        let lim = v - 6.0;
        let mut lo = i; while lo > 0 && sm[lo - 1] > lim { lo -= 1; }
        let mut hi = i; while hi + 1 < NFFT && sm[hi + 1] > lim { hi += 1; }
        let off = (i as f64 - mid as f64) * bin_hz;
        carriers.push(Carrier { freq_hz: meta.center_hz + off, offset_hz: off, snr_db: snr, width_hz: (hi - lo + 1) as f64 * bin_hz });
    }
    carriers.sort_by(|a, b| b.snr_db.partial_cmp(&a.snr_db).unwrap());
    // a wide signal has many spectral peaks: keep only its strongest one
    let mut kept: Vec<Carrier> = vec![];
    for c in carriers {
        if !kept.iter().any(|k| (k.freq_hz - c.freq_hz).abs() < k.width_hz / 2.0 + 2.0 * bin_hz) { kept.push(c); }
    }
    let carriers = kept;
    let unsteady = {
        let mut v = frame_pow.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let med = v.get(v.len() / 2).cloned().unwrap_or(0.0);
        frame_pow.iter().filter(|p| (*p - med).abs() > 3.0).count() as f64 / frame_pow.len().max(1) as f64
    };
    let iq_imb = 20.0 * ((rms_i / rms_q.max(1e-9)) as f32).log10();
    let mut st = Stats {
        power_dbfs: power, mean_i: mi as f32, mean_q: mq as f32, rms_i: rms_i as f32, rms_q: rms_q as f32,
        iq_imbalance_db: iq_imb, codes_used, code_min, code_max, clip_fraction: clip,
        noise_floor_db: floor, peak_over_floor_db: peak_over, dc_spike_db: dc, edge_rolloff_db: edge,
        unsteady_frames: unsteady, carriers, verdict: vec![],
    };
    st.verdict = verdict(&st, meta);
    (st, rows)
}

fn shift_db(lin: &[f32], div: f32) -> Vec<f32> {
    let n = lin.len();
    (0..n).map(|i| 10.0 * (lin[(i + n / 2) % n] / div + 1e-20).log10()).collect()
}

/// Plain-language reading of the numbers.
fn verdict(s: &Stats, m: &Meta) -> Vec<String> {
    let mut v = vec![];
    if s.clip_fraction > 0.001 {
        v.push(format!("OVERLOAD: {:.2}% of samples clip at 0/255 — lower the gain (strong nearby transmitter or gain too high)", s.clip_fraction * 100.0));
    } else if s.code_max >= 250 || s.code_min <= 5 {
        v.push("near clipping: peaks reach the ADC limits — gain is at the top of the useful range".into());
    }
    if s.rms_i.max(s.rms_q) < 1.5 {
        v.push(format!("signal level tiny (RMS {:.1} codes, {} codes used): the ADC only sees a few bits — gain far too low, antenna disconnected, or the tuner is not delivering anything", s.rms_i.max(s.rms_q), s.codes_used));
    } else if s.rms_i.max(s.rms_q) < 3.0 {
        v.push(format!("low level (RMS {:.1} codes): raise the gain for weak signals", s.rms_i.max(s.rms_q)));
    } else if s.rms_i.max(s.rms_q) > 45.0 {
        v.push(format!("high level (RMS {:.1} codes): little headroom, intermodulation likely", s.rms_i.max(s.rms_q)));
    }
    if (s.mean_i - 127.4).abs() > 3.0 || (s.mean_q - 127.4).abs() > 3.0 {
        v.push(format!("DC offset I {:.1} Q {:.1} (ideal 127.4)", s.mean_i, s.mean_q));
    }
    if s.iq_imbalance_db.abs() > 1.0 {
        v.push(format!("I/Q imbalance {:.1} dB — mirror images of strong signals will show", s.iq_imbalance_db));
    }
    if s.carriers.is_empty() {
        v.push("no carrier 8 dB above the floor in this window: only noise (nothing on air here, or no antenna signal reaches the tuner)".into());
    } else {
        let wide = s.carriers.iter().filter(|c| c.width_hz > 60_000.0).count();
        if wide > 3 && !(87.5e6..108.0e6).contains(&m.center_hz) {
            v.push(format!("{wide} very wide humps outside the FM band: typical of overload/intermod or USB/PC noise, not real channels"));
        }
        // equally spaced carriers = interference comb (USB, switching supply, clock harmonics)
        let mut f: Vec<f64> = s.carriers.iter().filter(|c| c.width_hz < 5_000.0).map(|c| c.freq_hz).collect();
        f.sort_by(|a, b| a.partial_cmp(b).unwrap());
        if f.len() >= 5 {
            let d: Vec<f64> = f.windows(2).map(|w| w[1] - w[0]).collect();
            let mut ds = d.clone();
            ds.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let med = ds[ds.len() / 2];
            let same = d.iter().filter(|x| (*x - med).abs() < med * 0.03 + 2_000.0).count();
            if same * 2 >= d.len() && med > 1_000.0 {
                v.push(format!("carriers repeat every {:.1} kHz: a comb of interference (clock harmonics / USB / power supply), not stations", med / 1e3));
            }
        }
    }
    if s.dc_spike_db > 15.0 {
        v.push(format!("centre DC spike {:.0} dB over the floor: never tune a channel at the centre (use an offset)", s.dc_spike_db));
    }
    if s.unsteady_frames > 0.2 {
        v.push(format!("power jumps in {:.0}% of frames: bursty signals or the automatic gain pumping", s.unsteady_frames * 100.0));
    }
    if m.gain_db.is_none() {
        v.push("gain = auto: the tuner AGC plus the RTL2832 digital AGC push the noise up to a fixed loud level (about -8 dBFS) — use a fixed gain".into());
    }
    // what the radio's squelch meter will read on an empty channel
    if m.sample_rate > 0 {
        let ch = s.noise_floor_db + 10.0 * (12_500.0 / m.sample_rate as f32).log10();
        if ch > -45.0 {
            v.push(format!("an empty 12.5 kHz channel reads about {ch:.0} dB: a squelch at the default -45 dB stays open on hiss — set it to about {:.0} dB or lower the gain", ch + 6.0));
        }
    }
    if v.is_empty() { v.push("looks healthy".into()); }
    v
}

pub fn report(m: &Meta) -> String {
    let mut o = String::new();
    use std::fmt::Write as _;
    let _ = writeln!(o, "IQ capture  {:.6} MHz  {} S/s  gain {}  ppm {}  bias-tee {}", m.center_hz / 1e6, m.sample_rate,
        m.gain_db.map(|g| format!("{g:.1} dB")).unwrap_or("auto".into()), m.ppm, m.bias_tee);
    let _ = writeln!(o, "source {}  started {}  {:.2} s  {} samples  label: {}", m.source, m.started_local, m.samples as f64 / m.sample_rate.max(1) as f64, m.samples, m.label);
    if let Some(s) = &m.stats {
        let _ = writeln!(o, "power {:.1} dBFS · mean I/Q {:.1}/{:.1} · RMS I/Q {:.1}/{:.1} codes · imbalance {:.2} dB",
            s.power_dbfs, s.mean_i, s.mean_q, s.rms_i, s.rms_q, s.iq_imbalance_db);
        let _ = writeln!(o, "ADC codes {}..{} ({} used) · clipping {:.4}% · floor {:.1} dB · DC spike +{:.1} dB · edge roll-off {:.1} dB · unsteady {:.0}%",
            s.code_min, s.code_max, s.codes_used, s.clip_fraction * 100.0, s.noise_floor_db, s.dc_spike_db, s.edge_rolloff_db, s.unsteady_frames * 100.0);
        let _ = writeln!(o, "carriers ≥8 dB over floor: {}", s.carriers.len());
        for c in s.carriers.iter().take(25) {
            let _ = writeln!(o, "  {:>12.4} MHz  {:>+9.1} kHz  +{:>4.1} dB  {:>6.1} kHz wide", c.freq_hz / 1e6, c.offset_hz / 1e3, c.snr_db, c.width_hz / 1e3);
        }
        let _ = writeln!(o, "verdict:");
        for l in &s.verdict { let _ = writeln!(o, "  - {l}"); }
    }
    o
}

/// `<stem>.txt` report and `<stem>.png` (averaged spectrum on top, waterfall below).
fn write_outputs(path: &Path, m: &Meta, rows: &[Vec<f32>]) -> Result<()> {
    std::fs::write(path.with_extension("txt"), report(m))?;
    let w = 1024usize;
    let spec_h = 200usize;
    let rows: Vec<Vec<f32>> = rows.iter().map(|r| crate::dsp::decimate_row(r, w)).collect();
    let h = spec_h + rows.len().max(1);
    let mut img = image::RgbImage::new(w as u32, h as u32);
    let floor = m.stats.as_ref().map(|s| s.noise_floor_db).unwrap_or(-60.0);
    let (lo, hi) = (floor - 10.0, floor + 40.0);
    // averaged spectrum
    if !rows.is_empty() {
        let mut avg = vec![0f32; w];
        for r in &rows { for (a, v) in avg.iter_mut().zip(r) { *a += 10f32.powf(v / 10.0); } }
        for (x, a) in avg.iter().enumerate() {
            let db = 10.0 * (a / rows.len() as f32 + 1e-20).log10();
            let y = ((hi - db) / (hi - lo) * spec_h as f32).clamp(0.0, spec_h as f32 - 1.0) as usize;
            for yy in y..spec_h { img.put_pixel(x as u32, yy as u32, image::Rgb([20, 120, 60])); }
            img.put_pixel(x as u32, y as u32, image::Rgb([80, 255, 140]));
        }
        // 10 dB grid
        for k in 0..5 {
            let y = (k as f32 * 10.0 / (hi - lo) * spec_h as f32) as u32;
            for x in (0..w as u32).step_by(4) { img.put_pixel(x, y, image::Rgb([90, 90, 90])); }
        }
    }
    for (y, r) in rows.iter().enumerate() {
        for (x, v) in r.iter().enumerate() {
            let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
            img.put_pixel(x as u32, (spec_h + y) as u32, heat(t));
        }
    }
    img.save(path.with_extension("png")).context("write png")?;
    Ok(())
}

fn heat(t: f32) -> image::Rgb<u8> {
    let c = |a: f32| (a.clamp(0.0, 1.0) * 255.0) as u8;
    image::Rgb([c(t * 3.0 - 1.5), c(t * 3.0 - 0.5).min(c(3.0 - t * 3.0 + 0.5)), c(0.6 - t * 2.0 + (t - 0.8) * 4.0)])
}

/// Demodulate one channel of a capture to a WAV, so a capture can be listened to (and checked
/// for real audio) without the dongle. Returns a one-line verdict.
/// `demod`: wfm, nfm or am. Output `<stem>_<freq>MHz_<demod>.wav`, 32 kHz mono.
pub fn listen(path: &Path, freq_mhz: f64, demod: &str) -> Result<(PathBuf, String)> {
    // "am+nr" / "nfm+nr": with the receiver's voice noise reduction
    let (demod, demod_nr) = match demod.split_once('+') { Some((d, "nr")) => (d, true), _ => (demod, false) };
    use crate::dsp::{Decim, DecimReal, FmDemod, Nco};
    let meta: Meta = serde_json::from_str(&std::fs::read_to_string(path.with_extension("json")).context("needs the .json sidecar")?)?;
    let raw = std::fs::read(path)?;
    let rate = meta.sample_rate as f64;
    let off = freq_mhz * 1e6 - meta.center_hz;
    if off.abs() > rate / 2.0 * 0.9 { bail!("{freq_mhz} MHz is outside this capture ({:.3} ± {:.3} MHz)", meta.center_hz / 1e6, rate / 2e6); }
    let lut = super::u8_lut();
    let mut x: Vec<Complex32> = raw.chunks_exact(2).map(|p| Complex32::new(lut[p[0] as usize], lut[p[1] as usize])).collect();
    Nco::new(-off, rate).mix(&mut x);
    // first stage to ~256 kHz
    let d1 = ((rate / 256_000.0).round() as usize).max(1);
    let r1 = rate / d1 as f64;
    let wide = demod.eq_ignore_ascii_case("wfm");
    let mut a = vec![];
    Decim::new(d1, (if wide { 110_000.0 } else { 40_000.0 } / rate) as f32, 63).process(&x, &mut a);
    let d2 = ((r1 / 32_000.0).round() as usize).max(1);
    let r2 = r1 / d2 as f64;
    let mut audio: Vec<f32> = vec![];
    let note;
    if wide {
        let mut mpx = vec![];
        FmDemod::new(75_000.0, r1 as f32).process(&a, &mut mpx);
        // 19 kHz stereo pilot vs the noise next to it: a real station shows a sharp line
        let g = |f: f64| -> f64 {
            let w = std::f64::consts::TAU * f / r1;
            let (mut s1, mut s2) = (0f64, 0f64);
            for v in &mpx { let s0 = *v as f64 + 2.0 * w.cos() * s1 - s2; s2 = s1; s1 = s0; }
            (s1 * s1 + s2 * s2 - 2.0 * w.cos() * s1 * s2).max(1e-30)
        };
        let pilot = 10.0 * (g(19_000.0) / ((g(17_300.0) + g(20_700.0)) / 2.0)).log10();
        note = format!("stereo pilot {pilot:+.0} dB over the noise next to it ({})", if pilot > 15.0 { "a real station, demodulates cleanly" } else { "no clean pilot: weak, mono or noise" });
        DecimReal::new(d2, (15_000.0 / r1) as f32, 63).process(&mpx, &mut audio);
    } else {
        let mut ch = vec![];
        Decim::new(d2, (if demod.eq_ignore_ascii_case("am") { 4_500.0 } else { 7_000.0 } / r1) as f32, 63).process(&a, &mut ch);
        if demod.eq_ignore_ascii_case("am") {
            let env: Vec<f32> = ch.iter().map(|c| c.norm()).collect();
            let mean = env.iter().sum::<f32>() / env.len().max(1) as f32;
            audio = env.iter().map(|e| (e - mean) / mean.max(1e-6) * 0.8).collect();
        } else {
            FmDemod::new(5_000.0, r2 as f32).process(&ch, &mut audio);
        }
        if demod_nr { crate::dsp::denoise::Denoise::new(r2 as f32).process(&mut audio); }
        let p = crate::dsp::power_db(&ch);
        note = format!("channel power {p:.1} dBFS (wideband floor {:.1} dB)", meta.stats.as_ref().map(|s| s.noise_floor_db).unwrap_or(f32::NAN));
    }
    let out = path.with_file_name(format!("{}_{:.4}MHz_{}{}.wav", path.file_stem().unwrap().to_string_lossy(), freq_mhz, demod.to_lowercase(), if demod_nr { "_nr" } else { "" }));
    let mut w = hound::WavWriter::create(&out, hound::WavSpec { channels: 1, sample_rate: r2.round() as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int })?;
    for v in &audio { w.write_sample((v.clamp(-1.0, 1.0) * 30000.0) as i16)?; }
    w.finalize()?;
    Ok((out, note))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sim_cfg(dir: &Path) -> Config {
        let mut c = Config::default();
        c.simulate = true;
        c.data_dir = dir.to_path_buf();
        c
    }

    #[test]
    fn capture_writes_iq_and_metadata() {
        let dir = std::env::temp_dir().join(format!("ws-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = sim_cfg(&dir);
        let a = CaptureArgs { freq: vec![446.05], rate: 1.024, gain: vec!["30".into()], secs: 0.5, label: "test".into(), out: Some(dir.clone()) };
        let paths = run(&cfg, &a).unwrap();
        assert_eq!(paths.len(), 1);
        let p = &paths[0];
        let len = std::fs::metadata(p).unwrap().len();
        assert_eq!(len, 512_000 * 2, "0.5 s at 1.024 MS/s, 2 bytes per sample");
        let meta: Meta = serde_json::from_str(&std::fs::read_to_string(p.with_extension("json")).unwrap()).unwrap();
        assert_eq!(meta.sample_rate, 1_024_000);
        assert!((meta.center_hz - 446.05e6).abs() < 1.0);
        assert_eq!(meta.gain_db, Some(30.0));
        assert!(meta.stats.is_some());
        assert!(p.with_extension("png").exists() && p.with_extension("txt").exists());
        // re-analysis of the file gives the same numbers
        let rep = analyse(p, None, None).unwrap();
        assert!(rep.contains("446.050000 MHz"), "{rep}");
        // and a channel of it can be demodulated to a WAV
        let (wav, _) = listen(p, 446.00625, "nfm").unwrap();
        let r = hound::WavReader::open(&wav).unwrap();
        assert_eq!(r.spec().sample_rate, 32_000);
        assert!(r.len() > 10_000, "{}", r.len());
        assert!(listen(p, 450.0, "nfm").is_err(), "outside the capture");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn analysis_finds_a_tone_and_flags_clipping() {
        let rate = 1_000_000u32;
        let meta = Meta { center_hz: 100e6, sample_rate: rate, ..Default::default() };
        let mk = |amp: f32| -> Vec<u8> {
            (0..200_000).flat_map(|i| {
                let ph = std::f32::consts::TAU * 100_000.0 * i as f32 / rate as f32;
                let noise = ((i * 7919 % 13) as f32 - 6.0) * 0.004 * amp.min(1.0) / 0.3;
                [to_u8(amp * ph.cos() + noise), to_u8(amp * ph.sin() - noise)]
            }).collect()
        };
        let (s, _) = analyse_bytes(&mk(0.3), &meta);
        let c = s.carriers.first().expect("tone found");
        assert!((c.offset_hz - 100_000.0).abs() < 1_000.0, "{:?}", c);
        assert!(s.clip_fraction < 1e-6);
        let (s, _) = analyse_bytes(&mk(1.5), &meta);
        assert!(s.clip_fraction > 0.1);
        assert!(s.verdict.iter().any(|v| v.starts_with("OVERLOAD")), "{:?}", s.verdict);
        let (s, _) = analyse_bytes(&mk(0.001), &meta);
        assert!(s.verdict.iter().any(|v| v.contains("tiny")), "{:?}", s.verdict);
    }
}
