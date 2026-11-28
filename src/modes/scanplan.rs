//! Fast scanner support: the dongle sees ~1 MHz at once, so instead of tuning channel by
//! channel the scanner measures every channel inside the current window with one FFT and
//! jumps straight to the active ones. Also the per-transmission recorder.
use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 8.33 kHz airband spacing is really 25/3 kHz; a typed "8.33" would drift 7 kHz over the band.
pub fn norm_step(step_hz: f64) -> f64 {
    if (step_hz - 25_000.0 / 3.0).abs() < 10.0 { 25_000.0 / 3.0 } else { step_hz }
}

/// All channel frequencies of a scan range (same count the UI level strip uses).
pub fn channels(start_hz: f64, end_hz: f64, step_hz: f64) -> Vec<f64> {
    let step = norm_step(step_hz).max(1.0);
    let n = (((end_hz - start_hz) / step + 1e-6).floor().max(0.0) as usize + 1).min(8000);
    (0..n).map(|i| start_hz + i as f64 * step).collect()
}

/// One hardware tuning position and the channels (indices) measured from it.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub center: f64,
    pub chans: Vec<usize>,
}

/// Group channels into as few hardware windows as possible. Each channel lies within `half`
/// of its window centre but at least `dc_gap` away from it (the RTL-SDR has a spike at DC).
pub fn plan(chans: &[f64], half: f64, dc_gap: f64) -> Vec<Window> {
    let mut left: Vec<usize> = (0..chans.len()).collect();
    left.sort_by(|a, b| chans[*a].partial_cmp(&chans[*b]).unwrap());
    let mut out = vec![];
    while let Some(&first) = left.first() {
        let center = (chans[first] + half).round();
        let (inside, rest): (Vec<usize>, Vec<usize>) = left.iter().partition(|&&i| {
            let d = (chans[i] - center).abs();
            d <= half + 1.0 && d >= dc_gap
        });
        // `first` sits `half` (±0.5 Hz of rounding) below the centre, so it is always inside
        debug_assert!(inside.contains(&first));
        if inside.is_empty() { break; }
        out.push(Window { center, chans: inside });
        left = rest;
    }
    out
}

/// Measures the power of many channels at once from raw (unshifted) IQ.
pub struct ChannelMeter {
    n: usize,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    norm: f32,
}

impl ChannelMeter {
    pub fn new(n: usize) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(n);
        let window: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()).collect();
        let norm = window.iter().map(|w| w * w).sum::<f32>() * n as f32;
        Self { n, fft, window, norm }
    }

    /// Power (dBFS, same scale as `dsp::power_db` on the channel-filtered signal) of each
    /// frequency in `freqs`, integrated over ±`half_bw`. `iq` is centred on `center`.
    pub fn measure(&self, iq: &[Complex32], rate: f64, center: f64, freqs: &[f64], half_bw: f64) -> Vec<f32> {
        let n = self.n;
        let mut acc = vec![0f32; n];
        let mut buf = vec![Complex32::default(); n];
        let mut blocks = 0;
        for chunk in iq.chunks_exact(n) {
            for ((b, s), w) in buf.iter_mut().zip(chunk).zip(&self.window) { *b = s * w; }
            self.fft.process(&mut buf);
            for (a, b) in acc.iter_mut().zip(&buf) { *a += b.norm_sqr(); }
            blocks += 1;
        }
        let blocks = blocks.max(1) as f32;
        let bin_hz = rate / n as f64;
        let half_bins = (half_bw / bin_hz).round().max(1.0) as i64;
        freqs
            .iter()
            .map(|f| {
                let k = ((f - center) / bin_hz).round() as i64;
                let p: f32 = (k - half_bins..=k + half_bins).map(|b| acc[b.rem_euclid(n as i64) as usize]).sum();
                10.0 * (p / blocks / self.norm).max(1e-20).log10()
            })
            .collect()
    }
}

/// Median of a set of channel levels: the noise in a window where most channels are quiet.
pub fn median(v: &[f32]) -> f32 {
    let mut s: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() { return f32::NAN; }
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[s.len() / 2]
}

// ------------------------------------------------------------------ per-transmission recorder

type Wav = hound::WavWriter<std::io::BufWriter<std::fs::File>>;

struct Open {
    audio: Wav,
    iq: Option<Wav>,
    audio_path: PathBuf,
    iq_path: Option<PathBuf>,
    freq: f64,
    samples: u64,
    voiced: u64,
    last_open: Instant,
    /// audio level of each block while the squelch was open, to tell speech from steady hiss
    levels: Vec<f32>,
}

/// Speech and real signals go up and down; a weak carrier or plain hiss heard through an
/// open squelch has an almost constant audio level. Needs ≥1 s of audio to judge.
pub fn is_steady_hiss(levels: &[f32]) -> bool {
    if levels.len() < 20 { return false; }
    let mean = levels.iter().sum::<f32>() / levels.len() as f32;
    if mean <= 1e-6 { return false; }
    let var = levels.iter().map(|l| (l - mean).powi(2)).sum::<f32>() / levels.len() as f32;
    var.sqrt() / mean < 0.06
}

/// A finished, kept recording.
#[derive(Clone, Debug)]
pub struct Saved {
    pub audio: PathBuf,
    pub iq: Option<PathBuf>,
    pub freq: f64,
    pub secs: f32,
}

/// Saves every transmission (squelch open → closed for `hang`) to its own files: a 48 kHz
/// mono WAV of what you hear, plus the 48 kHz channel IQ as a stereo WAV (I = left, Q = right)
/// that SDR software can replay or decoders (e.g. dsd-fme) can process later.
pub struct TxRecorder {
    dir: PathBuf,
    rate: u32,
    hang: Duration,
    min_secs: f32,
    cur: Option<Open>,
}

impl TxRecorder {
    pub fn new(dir: PathBuf, rate: u32) -> Self {
        Self { dir, rate, hang: Duration::from_millis(1200), min_secs: 0.4, cur: None }
    }

    pub fn active(&self) -> Option<(&PathBuf, f32)> {
        self.cur.as_ref().map(|o| (&o.audio_path, o.samples as f32 / self.rate as f32))
    }

    /// Feed one block. `af` = demodulated audio (unsquelched), `iq` = channel IQ at the same rate.
    /// Returns a recording that just finished and was kept.
    pub fn push(&mut self, now: Instant, open: bool, freq: f64, demod: &str, af: &[f32], iq: Option<&[Complex32]>) -> Option<Saved> {
        let mut done = None;
        if self.cur.as_ref().map(|o| (o.freq - freq).abs() > 1.0).unwrap_or(false) {
            done = self.finish();
        }
        if self.cur.is_none() && open {
            self.start(freq, demod, iq.is_some());
        }
        if let Some(o) = self.cur.as_mut() {
            for v in af {
                let x = if open { (v.clamp(-1.0, 1.0) * 32000.0) as i16 } else { 0 };
                let _ = o.audio.write_sample(x);
            }
            if let (Some(w), Some(iq)) = (o.iq.as_mut(), iq) {
                for c in iq {
                    let _ = w.write_sample((c.re * 16384.0).clamp(-32767.0, 32767.0) as i16);
                    let _ = w.write_sample((c.im * 16384.0).clamp(-32767.0, 32767.0) as i16);
                }
            }
            o.samples += af.len() as u64;
            if open {
                if !af.is_empty() { o.levels.push((af.iter().map(|v| v * v).sum::<f32>() / af.len() as f32).sqrt()); }
                o.voiced += af.len() as u64;
                o.last_open = now;
            } else if now.duration_since(o.last_open) > self.hang {
                if done.is_none() { done = self.finish(); }
            }
        }
        done
    }

    /// Close the current file (e.g. on retune or stop). Returns it if it was long enough to keep.
    pub fn finish(&mut self) -> Option<Saved> {
        let o = self.cur.take()?;
        let _ = o.audio.finalize();
        if let Some(w) = o.iq { let _ = w.finalize(); }
        let voiced = o.voiced as f32 / self.rate as f32;
        if voiced < self.min_secs || is_steady_hiss(&o.levels) {
            // a noise blip, not a transmission
            let _ = std::fs::remove_file(&o.audio_path);
            if let Some(p) = &o.iq_path { let _ = std::fs::remove_file(p); }
            return None;
        }
        Some(Saved { audio: o.audio_path, iq: o.iq_path, freq: o.freq, secs: o.samples as f32 / self.rate as f32 })
    }

    /// Drop the recording in progress (the scanner found it is a carrier or interference).
    pub fn discard(&mut self) {
        if let Some(o) = self.cur.take() {
            let _ = o.audio.finalize();
            if let Some(w) = o.iq { let _ = w.finalize(); }
            let _ = std::fs::remove_file(&o.audio_path);
            if let Some(p) = &o.iq_path { let _ = std::fs::remove_file(p); }
        }
    }

    fn start(&mut self, freq: f64, demod: &str, with_iq: bool) {
        let now = chrono::Local::now();
        let dir = self.dir.join(now.format("%Y-%m-%d").to_string());
        if let Err(e) = std::fs::create_dir_all(&dir) {
            crate::error!("radio", "cannot create {}: {e}", dir.display());
            return;
        }
        let base = format!("{}_{:.4}MHz_{}", now.format("%H%M%S"), freq / 1e6, demod);
        let audio_path = dir.join(format!("{base}.wav"));
        let mono = hound::WavSpec { channels: 1, sample_rate: self.rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let audio = match hound::WavWriter::create(&audio_path, mono) {
            Ok(w) => w,
            Err(e) => {
                crate::error!("radio", "cannot record transmission: {e}");
                return;
            }
        };
        let (iq, iq_path) = if with_iq {
            let p = dir.join(format!("{base}_iq{}k.wav", self.rate / 1000));
            let st = hound::WavSpec { channels: 2, ..mono };
            match hound::WavWriter::create(&p, st) {
                Ok(w) => (Some(w), Some(p)),
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        };
        self.cur = Some(Open { audio, iq, audio_path, iq_path, freq, samples: 0, voiced: 0, last_open: Instant::now(), levels: vec![] });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airband_833_has_no_drift() {
        let c = channels(118e6, 137e6, 8.33e3);
        assert_eq!(c.len(), 2281);
        assert!((c.last().unwrap() - 137e6).abs() < 1.0, "last channel {}", c.last().unwrap());
        assert!((c[3] - 118.025e6).abs() < 1.0);
    }

    #[test]
    fn plan_covers_every_channel_once_and_avoids_dc() {
        for (a, b, s) in [(118e6, 137e6, 25e3 / 3.0), (446.00625e6, 446.19375e6, 12.5e3), (225e6, 400e6, 25e3), (145e6, 145e6, 12.5e3), (100e6, 110e6, 1e6)] {
            let ch = channels(a, b, s);
            let w = plan(&ch, 420e3, 15e3);
            let mut seen = vec![0; ch.len()];
            for win in &w {
                for &i in &win.chans {
                    seen[i] += 1;
                    let d = (ch[i] - win.center).abs();
                    assert!(d <= 420e3 + 1.0 && d >= 15e3, "channel {} at {d} Hz from centre", ch[i]);
                }
            }
            assert!(seen.iter().all(|&n| n == 1), "range {a}-{b}: every channel exactly once");
            if s < 50e3 {
                // way fewer hardware hops than channels
                assert!(w.len() * 10 < ch.len().max(10) || ch.len() <= 32, "{} windows for {} channels", w.len(), ch.len());
            }
        }
        // PMR446 fits in a single tuning
        assert_eq!(plan(&channels(446.00625e6, 446.19375e6, 12.5e3), 420e3, 15e3).len(), 1);
    }

    #[test]
    fn meter_finds_the_active_channel() {
        let rate = 1_152_000.0;
        let center = 120_000_000.0;
        let ch = channels(119.7e6, 120.3e6, 25e3 / 3.0);
        let target = ch[40];
        let mut s = 7u32;
        let mut rnd = || { s = s.wrapping_mul(1664525).wrapping_add(1013904223); (s >> 8) as f32 / (1u32 << 24) as f32 - 0.5 };
        let iq: Vec<Complex32> = (0..57_600)
            .map(|i| {
                let ph = std::f64::consts::TAU * (target - center) * i as f64 / rate;
                Complex32::from_polar(0.05, ph as f32) + Complex32::new(rnd(), rnd()) * 0.02
            })
            .collect();
        let m = ChannelMeter::new(4096);
        let p = m.measure(&iq, rate, center, &ch, 4000.0);
        let best = (0..p.len()).max_by(|a, b| p[*a].partial_cmp(&p[*b]).unwrap()).unwrap();
        assert_eq!(best, 40);
        let noise = median(&p);
        assert!(p[40] > noise + 15.0, "carrier {} vs noise {noise}", p[40]);
        // same scale as power_db: a 0.05 carrier is about -26 dBFS
        assert!((p[40] + 26.0).abs() < 2.0, "carrier power {}", p[40]);
        // neighbours two channels away are not lit up
        assert!(p[42] < noise + 6.0 && p[38] < noise + 6.0);
    }

    #[test]
    fn recorder_drops_steady_hiss() {
        let dir = std::env::temp_dir().join(format!("ws_txhiss_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut r = TxRecorder::new(dir.clone(), 48_000);
        let hiss = vec![0.4f32; 2400];
        let mut t = Instant::now();
        let mut got = None;
        for i in 0..120 { t += Duration::from_millis(50); got = got.or(r.push(t, i < 80, 144.675e6, "NFM", &hiss, None)); }
        assert!(got.is_none() && r.active().is_none(), "4 s of flat hiss kept");
        let left: Vec<_> = walk(&dir);
        assert!(left.is_empty(), "files left behind: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn walk(d: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut v = vec![];
        if let Ok(rd) = std::fs::read_dir(d) { for e in rd.flatten() { let p = e.path(); if p.is_dir() { v.extend(walk(&p)); } else { v.push(p); } } }
        v
    }

    #[test]
    fn recorder_keeps_transmissions_and_drops_blips() {
        let dir = std::env::temp_dir().join(format!("ws_txrec_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut r = TxRecorder::new(dir.clone(), 48_000);
        // 50 ms blocks; the level goes up and down like speech (steady hiss would be dropped)
        let loud = vec![0.1f32; 2400];
        let soft = vec![0.02f32; 2400];
        let iq = vec![Complex32::new(0.1, -0.1); 2400];
        let t0 = Instant::now();
        let mut t = t0;
        let mut k = 0u32;
        let mut step = |r: &mut TxRecorder, open: bool, f: f64| {
            t += Duration::from_millis(50);
            k += 1;
            r.push(t, open, f, "NFM", if k % 4 < 2 { &loud } else { &soft }, Some(&iq))
        };
        // 100 ms blip, then silence long enough to close it: dropped
        assert!(step(&mut r, true, 446.00625e6).is_none());
        assert!(step(&mut r, true, 446.00625e6).is_none());
        let mut got = None;
        for _ in 0..40 { got = got.or(step(&mut r, false, 446.00625e6)); }
        assert!(got.is_none() && r.active().is_none());
        // 2 s transmission: kept, with IQ
        for _ in 0..40 { assert!(step(&mut r, true, 446.00625e6).is_none()); }
        for _ in 0..40 { got = got.or(step(&mut r, false, 446.00625e6)); }
        let s = got.expect("transmission saved");
        assert!(s.secs > 3.0 && s.secs < 4.0, "{} s", s.secs);
        let rd = hound::WavReader::open(&s.audio).unwrap();
        assert_eq!(rd.spec().channels, 1);
        let iqr = hound::WavReader::open(s.iq.as_ref().unwrap()).unwrap();
        assert_eq!(iqr.spec().channels, 2);
        assert_eq!(iqr.duration(), rd.duration());
        // a frequency change closes the file at once
        for _ in 0..20 { step(&mut r, true, 446.00625e6); }
        let s2 = step(&mut r, true, 446.01875e6).expect("closed on retune");
        assert!((s2.freq - 446.00625e6).abs() < 1.0);
        assert!(r.active().is_some());
        let kept = std::fs::read_dir(&dir).unwrap().flat_map(|d| std::fs::read_dir(d.unwrap().path()).unwrap()).count();
        assert_eq!(kept, 4, "two transmissions × (audio + IQ); the blip was deleted");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod hiss_tests {
    use super::is_steady_hiss;
    #[test]
    fn steady_hiss_vs_speech() {
        // open-squelch hiss: level within ±3 %
        let hiss: Vec<f32> = (0..60).map(|i| 0.45 + 0.01 * ((i * 7 % 5) as f32 - 2.0)).collect();
        assert!(is_steady_hiss(&hiss));
        // speech: syllables and pauses
        let talk: Vec<f32> = (0..60).map(|i| if i % 7 < 4 { 0.3 + 0.05 * (i % 3) as f32 } else { 0.05 }).collect();
        assert!(!is_steady_hiss(&talk));
        // too short to judge
        assert!(!is_steady_hiss(&hiss[..10]));
    }
}
