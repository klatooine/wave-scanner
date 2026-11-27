//! NOAA-style APT decoder for WAV recordings (legacy archives / other APT sources).
//! AM envelope → 4160 Hz resample → sync-A correlation → 2080 px/line grayscale PNG.
use anyhow::{bail, Result};
use std::path::Path;

pub fn decode_wav(input: &Path, output: &Path) -> Result<(u32, u32)> {
    let mut r = hound::WavReader::open(input)?;
    let spec = r.spec();
    let ch = spec.channels as usize;
    let fs = spec.sample_rate as f32;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => {
            let max = (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().filter_map(|s| s.ok()).map(|s| s as f32 / max).collect()
        }
        hound::SampleFormat::Float => r.samples::<f32>().filter_map(|s| s.ok()).collect(),
    };
    let mono: Vec<f32> = raw.chunks(ch).map(|c| c[0]).collect();
    if mono.len() < fs as usize * 2 {
        bail!("recording too short");
    }
    // AM demod of the 2400 Hz subcarrier: amplitude from two consecutive samples.
    let w = std::f32::consts::TAU * 2400.0 / fs;
    let (cw, sw) = (w.cos(), w.sin());
    let mut env: Vec<f32> = Vec::with_capacity(mono.len());
    env.push(0.0);
    for i in 1..mono.len() {
        let (x0, x1) = (mono[i - 1], mono[i]);
        let a2 = x1 * x1 + x0 * x0 - 2.0 * x1 * x0 * cw;
        env.push(a2.max(0.0).sqrt() / sw.abs().max(1e-3));
    }
    // Resample to 4160 samples/s (2 samples per pixel word → 2080 px per 0.5 s line).
    let ratio = fs / 4160.0;
    let n = (env.len() as f32 / ratio) as usize;
    let mut s4: Vec<f32> = (0..n)
        .map(|k| {
            let pos = k as f32 * ratio;
            let i = pos as usize;
            // box average across the source span (anti-alias)
            let j = ((pos + ratio) as usize).min(env.len());
            let sl = &env[i..j.max(i + 1)];
            sl.iter().sum::<f32>() / sl.len() as f32
        })
        .collect();
    // Normalize with robust percentiles.
    let mut sorted = s4.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let lo = sorted[sorted.len() / 100];
    let hi = sorted[sorted.len() * 99 / 100];
    for v in &mut s4 { *v = ((*v - lo) / (hi - lo + 1e-9)).clamp(0.0, 1.0); }
    // Sync A: 7 cycles of 1040 Hz → at 4160 sps that's pattern 0 0 1 1 repeated, after 4 px of black.
    let mut sync = vec![-1.0f32; 4];
    for _ in 0..7 { sync.extend_from_slice(&[1.0, 1.0, -1.0, -1.0]); }
    sync.extend_from_slice(&[-1.0; 8]);
    let line = 2080usize;
    let corr = |at: usize| -> f32 { sync.iter().enumerate().map(|(k, c)| c * (s4[at + k] - 0.5)).sum() };
    // find first sync
    let mut pos = (0..line.min(s4.len().saturating_sub(sync.len()))).max_by(|a, b| corr(*a).partial_cmp(&corr(*b)).unwrap()).unwrap_or(0);
    let mut rows: Vec<Vec<u8>> = vec![];
    while pos + line + sync.len() + 8 < s4.len() {
        // re-lock within ±8 samples each line
        let best = (pos.saturating_sub(8)..pos + 8).max_by(|a, b| corr(*a).partial_cmp(&corr(*b)).unwrap()).unwrap();
        if corr(best) > 4.0 { pos = best; }
        rows.push(s4[pos..pos + line].iter().map(|v| (v * 255.0) as u8).collect());
        pos += line;
    }
    if rows.is_empty() { bail!("no APT lines found"); }
    let h = rows.len() as u32;
    let mut img = image::GrayImage::new(line as u32, h);
    for (y, r) in rows.iter().enumerate() {
        for (x, v) in r.iter().enumerate() {
            img.put_pixel(x as u32, y as u32, image::Luma([*v]));
        }
    }
    img.save(output)?;
    Ok((line as u32, h))
}
