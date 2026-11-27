//! Wide band sweep: hops the tuner over a range wider than one capture (2.4 MHz), stitching the
//! middle of each hop's FFT into one panorama. Native (via rtl_tcp), so the refresh interval
//! can be anything from continuous (0 s) upwards.
use super::{Cmd, Ctx};
use crate::dsp::Spectrum;
use crate::state::ModeKind;
use anyhow::{anyhow, Result};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Params {
    pub start_hz: f64,
    pub end_hz: f64,
    pub bin_hz: f64,
    /// pause between full sweeps, seconds (0 = continuous)
    pub interval_s: f32,
}

const RATE: u32 = 2_400_000;
const USABLE: f64 = 0.80; // keep the flat middle of each hop
const MAX_BINS: usize = 4096;

pub fn run(ctx: Ctx, mut p: Params) -> Result<()> {
    let span = p.end_hz - p.start_hz;
    if span <= 0.0 {
        return Err(anyhow!("end must be above start"));
    }
    let min_bin = span / MAX_BINS as f64;
    if p.bin_hz < min_bin {
        p.bin_hz = (min_bin / 1000.0).ceil() * 1000.0;
        crate::info!("sweep", "bin size set to {:.0} kHz to keep ≤{MAX_BINS} points", p.bin_hz / 1e3);
    }
    let nbins = (span / p.bin_hz).ceil() as usize;
    // FFT resolution at least as fine as the requested bin
    let fft = ((RATE as f64 / p.bin_hz).ceil() as usize).next_power_of_two().clamp(256, 8192);
    let fft_bin = RATE as f64 / fft as f64;
    let hop = RATE as f64 * USABLE;
    let hops = (span / hop).ceil().max(1.0) as usize;
    {
        let mut s = ctx.shared.lock();
        s.sweep.start_hz = p.start_hz;
        s.sweep.end_hz = p.end_hz;
        s.sweep.bins = vec![-100.0; nbins];
        s.sweep.peak_hold = vec![-120.0; nbins];
        s.sweep.waterfall.clear();
        s.sweep.sweeps = 0;
        s.sweep.rev += 1;
    }
    let first_center = p.start_hz + hop / 2.0;
    let mut src = crate::sdr::open(&ctx.cfg, first_center as u32, RATE)?;
    ctx.set_active(ModeKind::Sweep, (p.start_hz + p.end_hz) / 2.0, span, src.describe(), format!("{hops} hops × {:.1} MHz", hop / 1e6));
    crate::okay!("sweep", "sweeping {:.3}–{:.3} MHz in {hops} hops (FFT {fft}, {:.1} kHz resolution)", p.start_hz / 1e6, p.end_hz / 1e6, fft_bin / 1e3);
    let mut spec = Spectrum::new(fft);
    let mut buf = Vec::new();
    let mut interval = p.interval_s;
    // flush samples captured before the retune landed: rtl_tcp has ~50–150 ms of USB/TCP
    // buffers in flight, and using them would draw the previous hop at the new position
    let settle = (RATE as f64 * 0.15) as usize;
    let capture = fft * 6;
    while !ctx.stopped() {
        let t0 = Instant::now();
        let mut row = vec![f32::NAN; nbins];
        for h in 0..hops {
            if ctx.stopped() { return Ok(()); }
            while let Ok(c) = ctx.rx.try_recv() {
                match c {
                    Cmd::Gain(g) => src.set_gain(g)?,
                    Cmd::Interval(s) => interval = s,
                    _ => {}
                }
            }
            let c = p.start_hz + hop * (h as f64 + 0.5);
            src.set_center(c as u32)?;
            src.read(&mut buf, settle)?;
            src.read(&mut buf, capture)?;
            spec.feed(&buf);
            let Some(r) = spec.take_db() else { continue };
            let keep = (fft as f64 * USABLE / 2.0) as isize;
            for k in -keep..keep {
                let fi = (fft as isize / 2 + k) as usize;
                let f = c + k as f64 * fft_bin;
                let idx = ((f - p.start_hz) / p.bin_hz).floor();
                if idx < 0.0 || idx as usize >= nbins { continue; }
                let v = r[fi];
                let slot = &mut row[idx as usize];
                *slot = if slot.is_nan() { v } else { slot.max(v) };
            }
        }
        // fill gaps
        let mut last = -100.0;
        for v in row.iter_mut() {
            if v.is_nan() { *v = last } else { last = *v }
        }
        publish(&ctx.shared, &row);
        let took = t0.elapsed();
        {
            let mut s = ctx.shared.lock();
            s.sweep.last_sweep_ms = took.as_millis() as u64;
        }
        // wait for the interval (minus sweep time), staying responsive
        let wait = Duration::from_secs_f32(interval.max(0.0)).saturating_sub(took);
        let until = Instant::now() + wait;
        while Instant::now() < until && !ctx.stopped() {
            while let Ok(c) = ctx.rx.try_recv() {
                match c {
                    Cmd::Interval(s) => interval = s,
                    Cmd::Gain(g) => src.set_gain(g)?,
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}

fn publish(shared: &parking_lot::Mutex<crate::state::Shared>, row: &[f32]) {
    let mut s = shared.lock();
    let sw = &mut s.sweep;
    if sw.peak_hold.len() == row.len() {
        for (p, v) in sw.peak_hold.iter_mut().zip(row) { *p = p.max(*v); }
    }
    sw.bins = row.to_vec();
    sw.waterfall.push_front(crate::dsp::decimate_row(row, 1024));
    sw.waterfall.truncate(crate::state::WF_ROWS);
    sw.sweeps += 1;
    sw.rev += 1;
    let r = crate::dsp::decimate_row(row, 1024);
    let c = (sw.start_hz + sw.end_hz) / 2.0;
    let span = sw.end_hz - sw.start_hz;
    s.spectrum.push(r, c, span);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::testutil::Harness;

    fn median(v: &[f32]) -> f32 {
        let mut s = v.to_vec();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        s[s.len() / 2]
    }

    /// Stitching hops must put every station at its real frequency, with no holes or NaNs —
    /// the class of bug behind "the band shifts right with each hop".
    #[test]
    fn stations_land_on_their_frequencies_across_hops() {
        let (start, end, bin) = (88.0e6, 100.0e6, 10e3);
        let mut h = Harness::start("sweep", |_| {}, move |ctx| run(ctx, Params { start_hz: start, end_hz: end, bin_hz: bin, interval_s: 0.0 }));
        assert!(h.wait_for(90, |s| s.sweep.sweeps >= 1), "no sweep finished");
        let (bins, hold) = { let s = h.shared.lock(); (s.sweep.bins.clone(), s.sweep.peak_hold.clone()) };
        h.finish().unwrap();
        assert_eq!(bins.len(), ((end - start) / bin).ceil() as usize);
        assert!(bins.iter().all(|v| v.is_finite()), "unfilled bins");
        assert!(hold.iter().zip(&bins).all(|(p, v)| p >= v), "peak hold below live");
        let floor = median(&bins);
        let at = |f: f64| { let i = ((f - start) / bin) as usize; bins[i.saturating_sub(2)..(i + 3).min(bins.len())].iter().cloned().fold(f32::MIN, f32::max) };
        // simulated FM stations in range (sdr::sim world)
        for f in [88.6e6, 91.2e6, 94.7e6, 98.0e6] {
            assert!(at(f) > floor + 15.0, "{:.1} MHz only {:.1} dB over floor", f / 1e6, at(f) - floor);
        }
        // and nothing ghosted into the empty stretch between stations
        for f in [90.0e6, 93.0e6, 96.5e6] {
            assert!(at(f) < floor + 8.0, "ghost signal at {:.1} MHz ({:.1} dB over floor)", f / 1e6, at(f) - floor);
        }
    }

    #[test]
    fn rejects_inverted_range() {
        let mut h = Harness::start("sweep-bad", |_| {}, |ctx| run(ctx, Params { start_hz: 100e6, end_hz: 90e6, bin_hz: 10e3, interval_s: 0.0 }));
        assert!(h.finish().is_err());
    }
}
