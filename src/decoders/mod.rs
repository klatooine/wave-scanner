//! Native digital-mode decoders: AIS (ships), APRS (ham packet), POCSAG (pagers),
//! ACARS (aircraft datalink) and DMR (digital radio signalling).
pub mod acars;
pub mod ais;
pub mod aprs;
pub mod dmr;
pub mod pocsag;

/// One decoded message.
#[derive(Clone, Debug, Default)]
pub struct Decoded {
    pub proto: &'static str,
    /// sender identity (MMSI, callsign, RIC, registration, radio ID…)
    pub from: String,
    pub summary: String,
    pub fields: Vec<(String, String)>,
    pub pos: Option<(f64, f64)>,
    /// (key, display name) of the entity this message belongs to
    pub entity: Option<(String, String)>,
}

impl Decoded {
    pub fn field(&mut self, k: &str, v: impl Into<String>) {
        let v = v.into();
        if !v.is_empty() { self.fields.push((k.to_string(), v)); }
    }
}

/// Binary clock recovery: a digital PLL that nudges its phase at every zero crossing.
pub struct Dpll {
    step: f32,
    phase: f32,
    last: f32,
    gain: f32,
}

impl Dpll {
    pub fn new(sps: f32) -> Self {
        Self { step: 1.0 / sps, phase: 0.0, last: 0.0, gain: 0.3 }
    }
    /// Feed one soft sample; returns a bit decision at each symbol center.
    /// Transitions are pulled to phase 0.5, so phase wrap (1→0) is mid-symbol.
    #[inline]
    pub fn push(&mut self, x: f32) -> Option<bool> {
        if (x > 0.0) != (self.last > 0.0) {
            self.phase += (0.5 - self.phase) * self.gain;
        }
        self.last = x;
        self.phase += self.step;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
            return Some(x > 0.0);
        }
        None
    }
}

/// HDLC receiver with NRZI decoding, bit de-stuffing and X.25 FCS check (AX.25, AIS).
pub struct Hdlc {
    last_level: bool,
    ones: u32,
    bits: Vec<u8>,
    max_bits: usize,
}

impl Hdlc {
    pub fn new(max_bytes: usize) -> Self {
        Self { last_level: false, ones: 0, bits: Vec::with_capacity(max_bytes * 8), max_bits: max_bytes * 8 }
    }
    /// Feed a line level; returns a CRC-valid frame (without FCS) when one completes.
    pub fn push(&mut self, level: bool) -> Option<Vec<u8>> {
        let bit = level == self.last_level; // NRZI: no change = 1
        self.last_level = level;
        if bit {
            self.ones += 1;
            if self.ones >= 7 {
                self.bits.clear();
                return None;
            }
            self.bits.push(1);
        } else {
            if self.ones == 5 {
                self.ones = 0;
                return None; // stuffed zero
            }
            if self.ones == 6 {
                self.ones = 0;
                // flag: drop the 0111111 already collected
                let n = self.bits.len().saturating_sub(7);
                self.bits.truncate(n);
                let out = if n >= 32 && n % 8 == 0 {
                    let bytes: Vec<u8> = self.bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (b << i))).collect();
                    let (body, fcs) = bytes.split_at(bytes.len() - 2);
                    (crc16_x25(body) == u16::from_le_bytes([fcs[0], fcs[1]])).then(|| body.to_vec())
                } else { None };
                self.bits.clear();
                return out;
            }
            self.ones = 0;
            self.bits.push(0);
        }
        if self.bits.len() > self.max_bits { self.bits.clear(); }
        None
    }
}

pub fn crc16_x25(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 }; }
    }
    !crc
}

/// CRC-16/KERMIT (used by ACARS BCS).
pub fn crc16_kermit(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 }; }
    }
    crc
}

/// Simple moving-average lowpass for soft symbol streams.
pub struct Boxcar {
    buf: Vec<f32>,
    i: usize,
    sum: f32,
}

impl Boxcar {
    pub fn new(n: usize) -> Self { Self { buf: vec![0.0; n.max(1)], i: 0, sum: 0.0 } }
    #[inline]
    pub fn push(&mut self, x: f32) -> f32 {
        self.sum += x - self.buf[self.i];
        self.buf[self.i] = x;
        self.i = (self.i + 1) % self.buf.len();
        self.sum / self.buf.len() as f32
    }
}

// ------------------------------------------------------------------ test helpers (encoders)

#[cfg(test)]
pub mod testutil {
    use num_complex::Complex32;
    use std::f32::consts::TAU;

    /// HDLC-frame bytes (adds FCS, stuffing, flags) and NRZI-encode → line levels.
    pub fn hdlc_levels(payload: &[u8], preamble_flags: usize) -> Vec<bool> {
        let mut data = payload.to_vec();
        let fcs = super::crc16_x25(payload);
        data.extend_from_slice(&fcs.to_le_bytes());
        let mut bits: Vec<u8> = vec![];
        let flag = |bits: &mut Vec<u8>| for i in 0..8 { bits.push((0x7Eu8 >> i) & 1) };
        for _ in 0..preamble_flags { flag(&mut bits); }
        let mut ones = 0;
        for b in &data {
            for i in 0..8 {
                let bit = (b >> i) & 1;
                bits.push(bit);
                if bit == 1 { ones += 1; if ones == 5 { bits.push(0); ones = 0; } } else { ones = 0; }
            }
        }
        flag(&mut bits); flag(&mut bits);
        let mut lvl = false;
        bits.iter().map(|b| { if *b == 0 { lvl = !lvl; } lvl }).collect()
    }

    /// FSK/FM baseband IQ from a soft modulation signal (Hz deviation per sample).
    pub fn fm_iq(dev_hz: &[f32], rate: f32, noise: f32) -> Vec<Complex32> {
        let mut ph = 0f32;
        let mut seed = 99u64;
        dev_hz.iter().map(|d| {
            ph = (ph + TAU * d / rate) % TAU;
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let n = ((seed >> 40) as f32 / 16_777_216.0 - 0.5) * noise;
            Complex32::from_polar(0.4, ph) + Complex32::new(n, -n * 0.7)
        }).collect()
    }

    /// Rectangular → slightly smoothed symbols at `sps` samples per symbol.
    pub fn nrz(levels: &[f32], sps: f32) -> Vec<f32> {
        let n = (levels.len() as f32 * sps) as usize;
        let mut out = Vec::with_capacity(n);
        let mut y = 0.0;
        for i in 0..n {
            let v = levels[((i as f32) / sps) as usize];
            y += (v - y) * 0.5;
            out.push(y);
        }
        out
    }
}
