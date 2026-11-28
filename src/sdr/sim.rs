//! Synthetic RF environment for running the whole app without hardware (`--sim`).
//! Contains FM broadcast stations, AM airband chatter, NFM PMR/marine bursts, ISM OOK
//! bursts, a Meteor-like QPSK downlink and fake ADS-B traffic around the station.
use super::IqSource;
use crate::config::Config;
use crate::modes::adsb_codec as codec;
use anyhow::Result;
use num_complex::Complex32;
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
enum Kind {
    Wfm { tone_seed: u32 },
    Am { duty: f32 },
    Nfm { duty: f32 },
    Ook,
    Carrier,
    Qpsk { baud: f32 },
    /// ACARS bursts (AM + 2400 bd MSK)
    Acars,
}

/// Pre-render a few ACARS frames as AM envelope samples at `rate` (with gaps between them).
fn render_acars(rate: f32) -> Vec<f32> {
    let msgs: [(&[u8], &[u8], &[u8], &[u8]); 3] = [
        (b".EC-MLD", b"H1", b"M42AIB3456", b"/DESC FL320 LEMD ETA 1342 FUEL 6.2"),
        (b".F-HTVA", b"QA", b"M17ATO40EH", b"OUT 1318 LFPO"),
        (b".EC-NFZ", b"_d", b"", b""),
    ];
    let par = |c: u8| if c.count_ones() % 2 == 0 { c | 0x80 } else { c };
    let mut env = vec![0.0f32; (rate * 0.5) as usize];
    for (k, (reg, label, head, text)) in msgs.iter().enumerate() {
        let mut body: Vec<u8> = vec![b'2'];
        body.extend_from_slice(reg);
        body.push(0x15);
        body.extend_from_slice(label);
        body.push(if head.is_empty() { b'A' } else { b'0' + k as u8 + 1 });
        if !head.is_empty() { body.push(0x02); body.extend_from_slice(head); body.extend_from_slice(text); }
        body.push(0x03);
        let body: Vec<u8> = body.iter().map(|c| par(*c)).collect();
        let crc = crate::decoders::crc16_kermit(&body);
        let mut frame = vec![0xFFu8; 16];
        frame.extend([par(b'+'), par(b'*'), 0x16, 0x16, par(0x01)]);
        frame.extend(&body);
        frame.extend(crc.to_le_bytes());
        frame.push(par(0x7F));
        let sps = rate / 2400.0;
        let mut prev = 1u8;
        let mut ph = 0f32;
        let mut acc = 0f32;
        for b in &frame {
            for i in 0..8 {
                let bit = (b >> i) & 1;
                let f = if bit == prev { 2400.0 } else { 1200.0 };
                prev = bit;
                acc += sps;
                while acc >= 1.0 {
                    acc -= 1.0;
                    ph += TAU * f / rate;
                    env.push(1.0 + 0.6 * ph.sin());
                }
            }
        }
        env.extend(vec![0.0f32; (rate * 1.2) as usize]);
    }
    env
}

#[derive(Clone, Copy)]
struct Station {
    freq: f64,
    amp: f32,
    kind: Kind,
}

fn world() -> Vec<Station> {
    use Kind::*;
    let mut v = vec![];
    for (i, f) in [88.6, 91.2, 94.7, 98.0, 101.3, 104.5, 106.9].iter().enumerate() {
        v.push(Station { freq: f * 1e6, amp: 0.25 + 0.05 * i as f32 % 0.2, kind: Wfm { tone_seed: i as u32 + 3 } });
    }
    v.push(Station { freq: 119.350e6, amp: 0.15, kind: Am { duty: 0.5 } });
    v.push(Station { freq: 124.800e6, amp: 0.10, kind: Am { duty: 0.3 } });
    v.push(Station { freq: 121.500e6, amp: 0.05, kind: Carrier });
    v.push(Station { freq: 145.500e6, amp: 0.12, kind: Nfm { duty: 0.35 } });
    v.push(Station { freq: 156.800e6, amp: 0.10, kind: Nfm { duty: 0.25 } });
    v.push(Station { freq: 446.00625e6, amp: 0.18, kind: Nfm { duty: 0.4 } });
    v.push(Station { freq: 433.92e6, amp: 0.30, kind: Ook });
    v.push(Station { freq: 435.0e6, amp: 0.04, kind: Carrier });
    v.push(Station { freq: 137.9e6, amp: 0.20, kind: Qpsk { baud: 72000.0 } });
    v.push(Station { freq: 868.3e6, amp: 0.20, kind: Ook });
    v.push(Station { freq: 131.725e6, amp: 0.25, kind: Acars });
    v
}

struct Osc {
    st: Station,
    phase: f32,
    mod_phase: f32,
    wave: Option<std::sync::Arc<Vec<Complex32>>>,
    widx: usize,
    rds: Option<std::sync::Arc<Vec<u8>>>,
}

/// Differentially-encoded RDS bitstream (PS name + RadioText) for a simulated FM station.
fn rds_bits(pi: u16, ps: &str, rt: &str) -> Vec<u8> {
    use crate::dsp::rds::checkword;
    let ps: Vec<u8> = format!("{ps:<8}").bytes().take(8).collect();
    let rtb: Vec<u8> = format!("{rt}\r").bytes().collect();
    let mut groups: Vec<[u16; 4]> = vec![];
    for rep in 0..16 {
        for seg in 0..4u16 {
            groups.push([pi, (10 << 5) | seg, 0xE0CD, ((ps[seg as usize * 2] as u16) << 8) | ps[seg as usize * 2 + 1] as u16]);
        }
        let seg = (rep % ((rtb.len() + 3) / 4)) as u16;
        let ch = |i: usize| *rtb.get(i).unwrap_or(&b' ') as u16;
        let i = seg as usize * 4;
        groups.push([pi, (2 << 12) | (10 << 5) | seg, (ch(i) << 8) | ch(i + 1), (ch(i + 2) << 8) | ch(i + 3)]);
    }
    let mut e = 0u8;
    let mut out = vec![];
    for g in &groups {
        for (k, w) in g.iter().enumerate() {
            let cw = checkword(*w, k as u8, false);
            for i in (0..26).rev() { e ^= ((cw >> i) & 1) as u8; out.push(e); }
        }
    }
    out
}

/// Pre-render a looping RRC-shaped OQPSK burst (0.5 s) at `rate`.
fn render_oqpsk(rate: f32, baud: f32) -> Vec<Complex32> {
    let sps = rate / baud;
    let nsym = (baud * 0.5) as usize;
    let n = (nsym as f32 * sps).round() as usize;
    let ntaps = ((sps * 12.0) as usize) | 1;
    let taps = crate::dsp::rrc(ntaps, sps, 0.6);
    let mut out = vec![Complex32::default(); n];
    let mut seed = 0xC0FFEEu64;
    for k in 0..nsym {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let i = if (seed >> 33) & 1 == 0 { 1.0 } else { -1.0 };
        let q = if (seed >> 34) & 1 == 0 { 1.0 } else { -1.0 };
        let ti = (k as f32 * sps).round() as isize;
        let tq = (k as f32 * sps + sps / 2.0).round() as isize;
        for (j, h) in taps.iter().enumerate() {
            let off = j as isize - ntaps as isize / 2;
            out[(ti + off).rem_euclid(n as isize) as usize].re += i * h;
            out[(tq + off).rem_euclid(n as isize) as usize].im += q * h;
        }
    }
    let rms = (out.iter().map(|c| c.norm_sqr()).sum::<f32>() / n as f32).sqrt();
    out.iter_mut().for_each(|c| *c /= rms);
    out
}

struct Plane {
    icao: u32,
    call: &'static str,
    // circle center offset (deg), radius (deg), angular speed (rad/s), phase
    clat: f64,
    clon: f64,
    r: f64,
    w: f64,
    ph: f64,
    alt: i32,
    gs: f32,
}

pub struct SimSource {
    center: u32,
    rate: u32,
    t: u64,
    start: Instant,
    rng: u64,
    oscs: Vec<Osc>,
    planes: Vec<Plane>,
    burst: Vec<f32>,
    burst_pos: usize,
    burst_phase: Complex32,
    next_frame_in: u64,
    msg_counter: u64,
    noise: f32,
}

impl SimSource {
    pub fn new(center: u32, rate: u32, cfg: &Config) -> Self {
        let lat = cfg.station_lat;
        let lon = cfg.station_lon;
        let planes = vec![
            Plane { icao: 0x3452A1, call: "IBE6250", clat: lat + 0.2, clon: lon - 0.1, r: 0.6, w: 0.004, ph: 0.0, alt: 36000, gs: 460.0 },
            Plane { icao: 0x4CA7F2, call: "RYR83TK", clat: lat - 0.1, clon: lon + 0.3, r: 0.9, w: -0.003, ph: 1.5, alt: 24000, gs: 410.0 },
            Plane { icao: 0x3443C5, call: "VLG21MA", clat: lat, clon: lon, r: 0.35, w: 0.006, ph: 3.0, alt: 9000, gs: 280.0 },
            Plane { icao: 0x49D3B8, call: "AEA1024", clat: lat + 0.5, clon: lon + 0.6, r: 1.2, w: 0.002, ph: 4.2, alt: 39000, gs: 480.0 },
            Plane { icao: 0x3C6589, call: "DLH1803", clat: lat - 0.6, clon: lon - 0.4, r: 0.8, w: -0.0025, ph: 5.0, alt: 31000, gs: 445.0 },
        ];
        let mut s = Self {
            center, rate, t: 0, start: Instant::now(), rng: 0x9E3779B97F4A7C15,
            oscs: vec![], planes, burst: vec![], burst_pos: 0, burst_phase: Complex32::new(1.0, 0.0),
            next_frame_in: 4000, msg_counter: 0, noise: 0.02,
        };
        s.retune();
        crate::warn!("sim", "SIMULATOR active — no real RF is being received");
        s
    }

    fn retune(&mut self) {
        let half = self.rate as f64 / 2.0;
        self.oscs = world()
            .into_iter()
            .filter(|s| (s.freq - self.center as f64).abs() < half * 1.1)
            .map(|st| {
                let wave = match st.kind {
                    Kind::Qpsk { baud } => Some(std::sync::Arc::new(render_oqpsk(self.rate as f32, baud))),
                    Kind::Acars => Some(std::sync::Arc::new(render_acars(self.rate as f32).into_iter().map(|e| Complex32::new(e, 0.0)).collect())),
                    _ => None,
                };
                let rds = match st.kind {
                    Kind::Wfm { tone_seed } => {
                        let names = ["ROCK FM", "CADENA S", "RNE 1", "SIM RADIO", "LOS 40", "ONDA 0", "M80"];
                        let n = names[tone_seed as usize % names.len()];
                        Some(std::sync::Arc::new(rds_bits(0xE200 + tone_seed as u16, n, &format!("Now playing on {n} (simulated)"))))
                    }
                    _ => None,
                };
                Osc { st, phase: 0.0, mod_phase: 0.0, wave, widx: 0, rds }
            })
            .collect();
    }

    fn rnd(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 40) as f32 / (1u64 << 24) as f32
    }

    fn gauss(&mut self) -> f32 {
        // Irwin–Hall approximation — cheap and good enough for noise
        (self.rnd() + self.rnd() + self.rnd() + self.rnd() - 2.0) * 1.22
    }

    fn adsb_active(&self) -> bool {
        self.rate == 2_000_000 && (self.center as i64 - 1_090_000_000).abs() < 500_000
    }

    fn next_adsb_frame(&mut self) -> Vec<f32> {
        let tsec = self.t as f64 / self.rate as f64 + self.start_offset();
        let i = (self.rnd() * self.planes.len() as f32) as usize % self.planes.len();
        let p = &self.planes[i];
        let ang = p.ph + p.w * tsec;
        let lat = p.clat + p.r * ang.sin();
        let lon = p.clon + p.r * ang.cos() / p.clat.to_radians().cos();
        // heading of motion along circle
        let dlat = p.w * ang.cos();
        let dlon = -p.w * ang.sin();
        let trk = (dlon.atan2(dlat).to_degrees() as f32).rem_euclid(360.0);
        self.msg_counter += 1;
        let msg = match self.msg_counter % 7 {
            0 => codec::encode_ident(p.icao, p.call),
            1 | 3 | 5 => codec::encode_position(p.icao, lat, lon, p.alt, (self.msg_counter / 2) % 2 == 1),
            2 | 4 => codec::encode_position(p.icao, lat, lon, p.alt, (self.msg_counter / 2) % 2 == 0),
            _ => codec::encode_velocity(p.icao, p.gs, trk, if i == 2 { -960 } else { 0 }),
        };
        let amp = 0.15 + 0.5 * self.rnd();
        codec::modulate(&msg, amp)
    }

    fn start_offset(&self) -> f64 {
        // keep plane positions continuous across source re-opens
        (chrono::Utc::now().timestamp() % 100_000) as f64 - self.start.elapsed().as_secs_f64()
    }
}

impl IqSource for SimSource {
    fn read(&mut self, out: &mut Vec<Complex32>, n: usize) -> Result<()> {
        out.clear();
        out.reserve(n);
        let sr = self.rate as f32;
        let adsb = self.adsb_active();
        let tsec0 = self.t as f32 / sr;
        for k in 0..n {
            let mut acc = Complex32::new(self.gauss() * self.noise, self.gauss() * self.noise);
            let t = tsec0 + k as f32 / sr;
            let td = (self.t + k as u64) as f64 / self.rate as f64;
            for oi in 0..self.oscs.len() {
                let off = (self.oscs[oi].st.freq - self.center as f64) as f32;
                let o = &mut self.oscs[oi];
                let (inst_f, env) = match o.st.kind {
                    Kind::Wfm { tone_seed } => {
                        let notes = [440.0, 523.3, 587.3, 659.3, 784.0, 880.0];
                        let idx = ((t * 4.0) as u32).wrapping_mul(2654435761u32.wrapping_add(tone_seed)) % notes.len() as u32;
                        o.mod_phase = (o.mod_phase + TAU * notes[idx as usize] / sr) % TAU;
                        let pilot = (19_000.0 * td).fract() as f32;
                        let mut mpx = 0.6 * o.mod_phase.sin() + 0.09 * (TAU * pilot).cos();
                        if let Some(bits) = &o.rds {
                            let bt = td * 1187.5;
                            let k = bt as usize;
                            let ph = bt.fract() as f32;
                            let sgn = if bits[k % bits.len()] == 1 { 1.0 } else { -1.0 };
                            mpx += 0.05 * sgn * (TAU * ph).sin() * (TAU * 3.0 * pilot).cos();
                        }
                        (off + 75_000.0 * mpx, 1.0)
                    }
                    Kind::Am { duty } => {
                        let on = ((t * 0.4 + o.st.freq as f32 * 1e-7) % 1.0) < duty;
                        o.mod_phase = (o.mod_phase + TAU * 700.0 / sr) % TAU;
                        (off, if on { 0.6 + 0.4 * o.mod_phase.sin() * (t * 3.0).sin().abs() } else { 0.0 })
                    }
                    Kind::Nfm { duty } => {
                        let on = ((t * 0.3 + o.st.freq as f32 * 1e-7) % 1.0) < duty;
                        o.mod_phase = (o.mod_phase + TAU * 1000.0 / sr) % TAU;
                        (off + 2500.0 * o.mod_phase.sin(), if on { 1.0 } else { 0.0 })
                    }
                    Kind::Ook => {
                        let cyc = (t * 0.25) % 1.0;
                        let bit = ((t * 2000.0) as u32).wrapping_mul(0x45d9f3b) >> 31 == 1;
                        (off, if cyc < 0.08 && bit { 1.0 } else { 0.0 })
                    }
                    Kind::Carrier => (off, 1.0),
                    Kind::Acars => (off, 1.0),
                    Kind::Qpsk { .. } => {
                        // slow doppler sweep ±3 kHz
                        (off + 3000.0 * (t * 0.01).sin(), 1.0)
                    }
                };
                o.phase = (o.phase + TAU * inst_f / sr) % TAU;
                if env > 0.0 {
                    let c = Complex32::from_polar(o.st.amp * env, o.phase);
                    acc += match &o.wave {
                        Some(w) => {
                            let v = w[o.widx];
                            o.widx = (o.widx + 1) % w.len();
                            c * v
                        }
                        None => c,
                    };
                }
            }
            if adsb {
                if self.burst_pos < self.burst.len() {
                    acc += self.burst_phase * self.burst[self.burst_pos];
                    self.burst_pos += 1;
                } else if self.next_frame_in == 0 {
                    self.burst = self.next_adsb_frame();
                    self.burst_pos = 0;
                    let ph = self.rnd() * TAU;
                    self.burst_phase = Complex32::from_polar(1.0, ph);
                    self.next_frame_in = 1500 + (self.rnd() * 9000.0) as u64;
                } else {
                    self.next_frame_in -= 1;
                }
            }
            out.push(acc);
        }
        self.t += n as u64;
        // pace to real time
        let target = Duration::from_secs_f64(self.t as f64 / self.rate as f64);
        let el = self.start.elapsed();
        if target > el {
            std::thread::sleep(target - el);
        }
        Ok(())
    }

    fn set_center(&mut self, hz: u32) -> Result<()> {
        self.center = hz;
        self.retune();
        Ok(())
    }
    fn set_gain(&mut self, g: Option<f32>) -> Result<()> {
        self.noise = 0.02 * (1.0 + g.unwrap_or(30.0) / 50.0);
        Ok(())
    }
    fn center(&self) -> u32 { self.center }
    fn sample_rate(&self) -> u32 { self.rate }
    fn describe(&self) -> String { "SIMULATOR".into() }
}

/// (freq, peak dB, bandwidth Hz) of simulated stations — used by the simulated sweep.
pub fn world_peaks() -> Vec<(f64, f32, f64)> {
    world()
        .iter()
        .map(|s| {
            let bw = match s.kind {
                Kind::Wfm { .. } => 90_000.0,
                Kind::Qpsk { .. } | Kind::Acars => 60_000.0,
                Kind::Am { .. } | Kind::Nfm { .. } => 8_000.0,
                _ => 3_000.0,
            };
            (s.freq, -52.0 + 20.0 * (s.amp / 0.02).log10(), bw)
        })
        .chain(std::iter::once((1_090e6, -38.0, 1.0e6)))
        .collect()
}
