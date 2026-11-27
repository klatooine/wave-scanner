//! DMR (digital mobile radio, ETSI TS 102 361): 4FSK 4800 sym/s. Detects bursts, slot,
//! colour code and burst type, and decodes caller / talkgroup IDs from voice LC headers and
//! terminators (BPTC(196,96) + RS(12,9) check). Voice itself is AMBE+2 (proprietary) — not decoded.
use super::Decoded;
use crate::dsp::{Decim, FmDemod};
use num_complex::Complex32;

const SPS: usize = 5; // at 24 kHz

const SYNCS: [(u64, &str, bool); 8] = [
    (0x755F_D7DF_75F7, "repeater voice", true),
    (0xDFF5_7D75_DF5D, "repeater data", false),
    (0x7F7D_5DD5_7DFD, "mobile voice", true),
    (0xD5D7_F77F_D757, "mobile data", false),
    (0x5D57_7F77_57FF, "direct TS1 voice", true),
    (0xF7FD_D5DD_FD55, "direct TS1 data", false),
    (0x7DFF_D5F5_5D5F, "direct TS2 voice", true),
    (0xD755_7F5F_F7F5, "direct TS2 data", false),
];

const DATA_TYPES: [&str; 16] = [
    "privacy header", "voice call start (LC header)", "call end (terminator)", "control (CSBK)", "multi-block control",
    "multi-block cont.", "data header", "data 1/2 rate", "data 3/4 rate", "idle", "data rate 1", "reserved", "reserved",
    "reserved", "reserved", "reserved",
];

/// dibit → symbol level
fn dibit_level(d: u8) -> f32 {
    match d & 3 { 0b01 => 3.0, 0b00 => 1.0, 0b10 => -1.0, _ => -3.0 }
}

fn sync_symbols(p: u64) -> [f32; 24] {
    let mut s = [0f32; 24];
    for (i, v) in s.iter_mut().enumerate() {
        *v = dibit_level(((p >> (46 - 2 * i)) & 3) as u8).signum();
    }
    s
}

// ---- GF(256) RS(12,9) as used for DMR full LC
fn gmul(a: u8, b: u8) -> u8 {
    let (mut a, mut b, mut p) = (a as u16, b as u16, 0u16);
    while b != 0 {
        if b & 1 != 0 { p ^= a; }
        a <<= 1;
        if a & 0x100 != 0 { a ^= 0x11D; }
        b >>= 1;
    }
    p as u8
}

pub fn rs129_parity(msg: &[u8; 9]) -> [u8; 3] {
    const POLY: [u8; 4] = [64, 56, 14, 1];
    let mut p = [0u8; 3];
    for &m in msg {
        let db = m ^ p[2];
        p[2] = p[1] ^ gmul(POLY[2], db);
        p[1] = p[0] ^ gmul(POLY[1], db);
        p[0] = gmul(POLY[0], db);
    }
    [p[2], p[1], p[0]]
}

/// BPTC(196,96) data positions in the deinterleaved matrix.
fn bptc_positions() -> Vec<usize> {
    let mut v = vec![];
    v.extend(4..=11);
    for r in 1..9 { let b = r * 15 + 1; v.extend(b..b + 11); }
    v
}

pub fn bptc_extract(raw196: &[u8]) -> [u8; 12] {
    let mut de = [0u8; 196];
    for (a, d) in de.iter_mut().enumerate() { *d = raw196[(a * 181) % 196]; }
    let bits: Vec<u8> = bptc_positions().iter().map(|&p| de[p]).collect();
    let mut out = [0u8; 12];
    for (i, b) in bits.iter().enumerate() { out[i / 8] |= b << (7 - i % 8); }
    out
}

pub struct DmrDecoder {
    fm: FmDemod,
    dec: Decim,
    buf: Vec<f32>,
    a: Vec<f32>,
    b: Vec<Complex32>,
    syncs: Vec<([f32; 24], &'static str, bool)>,
    cool: usize,
    last_cc: Option<u8>,
    last_call: Option<(u32, u32, std::time::Instant)>,
}

impl DmrDecoder {
    /// Input: complex channel at 48 kHz.
    pub fn new(rate: f32) -> Self {
        Self {
            fm: FmDemod::new(1944.0, rate / 2.0),
            dec: Decim::new(2, 9_000.0 / rate, 47),
            buf: Vec::new(), a: vec![], b: vec![],
            syncs: SYNCS.iter().map(|(p, n, v)| (sync_symbols(*p), *n, *v)).collect(),
            cool: 0, last_cc: None, last_call: None,
        }
    }

    pub fn process(&mut self, x: &[Complex32], out: &mut Vec<Decoded>) {
        self.dec.process(x, &mut self.b);
        self.fm.process(&self.b, &mut self.a);
        self.buf.extend_from_slice(&self.a);
        let pre = 66 * SPS; // CACH(12) + payload(49) + slot(5)
        let post = (24 + 54) * SPS;
        let mut i = pre;
        while i + post < self.buf.len() {
            if self.cool > 0 { self.cool -= 1; i += 1; continue; }
            if let Some((best, k, inv, corr)) = self.correlate(i) {
                if corr > 0.82 {
                    if let Some(d) = self.burst(best, k, inv) { out.push(d); }
                    self.cool = 100 * SPS;
                    i = best + 1;
                    continue;
                }
            }
            i += 1;
        }
        let keep = i.saturating_sub(pre);
        self.buf.drain(..keep);
    }

    /// Normalized correlation of the sync at sample offset `i` (+ refinement over ±2 samples).
    fn correlate(&self, i: usize) -> Option<(usize, usize, bool, f32)> {
        let mut best: Option<(usize, usize, bool, f32)> = None;
        for o in i..i + SPS {
            let mut e = 0f32;
            let samples: Vec<f32> = (0..24).map(|k| { let v = self.buf[o + k * SPS + 2]; e += v * v; v }).collect();
            let rms = (e / 24.0).sqrt();
            if rms < 1e-6 { continue; }
            for (k, (sym, _, _)) in self.syncs.iter().enumerate() {
                // voice and data syncs are exact inverses, so polarity must not be guessed:
                // RTL-SDR FM demod is not inverted (+3 symbol = +1944 Hz)
                let c: f32 = samples.iter().zip(sym).map(|(a, b)| a * b).sum::<f32>() / (24.0 * rms);
                let (inv, cabs) = (false, c);
                if best.map(|b| cabs > b.3).unwrap_or(true) { best = Some((o, k, inv, cabs)); }
            }
        }
        best
    }

    fn burst(&mut self, s0: usize, k: usize, inv: bool) -> Option<Decoded> {
        let sign = if inv { -1.0 } else { 1.0 };
        let level = (0..24).map(|j| self.buf[s0 + j * SPS + 2].abs()).sum::<f32>() / 24.0;
        let th = level * 2.0 / 3.0;
        let dibit = |idx: isize| -> u8 {
            let v = sign * self.buf[(s0 as isize + idx * SPS as isize + 2) as usize];
            if v > th { 0b01 } else if v > 0.0 { 0b00 } else if v > -th { 0b10 } else { 0b11 }
        };
        // burst layout relative to the sync start (in symbols): payload A at -54, slot type at -5, sync, slot at +24, payload B at +29
        let mut bits = Vec::with_capacity(264);
        for d in -54..78isize { let v = dibit(d); bits.push(v >> 1); bits.push(v & 1); }
        let (_, name, voice) = self.syncs[k];
        let mut d = Decoded { proto: "DMR", ..Default::default() };
        // timeslot from CACH (repeater bursts only): TC bit is CACH bit 4
        let ts = if name.starts_with("repeater") {
            let c = dibit(-66 + 2);
            Some(1 + (c >> 1))
        } else if name.contains("TS2") { Some(2) } else if name.contains("TS1") { Some(1) } else { None };
        d.field("frame", name);
        if let Some(t) = ts { d.field("timeslot", t.to_string()); }
        if voice {
            d.summary = format!("voice (AMBE+2 — not decodable){}", self.last_call.filter(|c| c.2.elapsed().as_secs() < 5).map(|c| format!(" · {} → TG {}", c.1, c.0)).unwrap_or_default());
            d.from = "voice".into();
            return Some(d);
        }
        let slot: Vec<u8> = bits[98..108].iter().chain(&bits[156..166]).cloned().collect();
        let cc = slot[0..4].iter().fold(0u8, |a, b| (a << 1) | b);
        let dt = slot[4..8].iter().fold(0u8, |a, b| (a << 1) | b) as usize;
        self.last_cc = Some(cc);
        d.field("colour code", cc.to_string());
        d.field("burst", DATA_TYPES[dt]);
        let mut summary = DATA_TYPES[dt].to_string();
        if dt == 1 || dt == 2 || dt == 3 {
            let raw: Vec<u8> = bits[0..98].iter().chain(&bits[166..264]).cloned().collect();
            let lc = bptc_extract(&raw);
            if dt == 3 {
                d.field("CSBK opcode", format!("{:02X}", lc[0] & 0x3F));
                d.field("target", u32::from_be_bytes([0, lc[4], lc[5], lc[6]]).to_string());
                d.field("source", u32::from_be_bytes([0, lc[7], lc[8], lc[9]]).to_string());
            } else {
                let mask = if dt == 1 { 0x96 } else { 0x99 };
                let p = rs129_parity(&lc[..9].try_into().unwrap());
                let ok = p.iter().zip(&lc[9..]).all(|(a, b)| *a == b ^ mask);
                if ok {
                    let flco = lc[0] & 0x3F;
                    let dst = u32::from_be_bytes([0, lc[3], lc[4], lc[5]]);
                    let src = u32::from_be_bytes([0, lc[6], lc[7], lc[8]]);
                    let group = flco == 0;
                    d.from = src.to_string();
                    d.field("source radio ID", src.to_string());
                    d.field(if group { "talkgroup" } else { "private call to" }, dst.to_string());
                    d.field("feature set", match lc[1] { 0 => "standard".into(), 0x10 => "Motorola".into(), 0x08 => "Hytera".into(), x => format!("{x:02X}") });
                    if lc[2] & 0x40 != 0 { d.field("encrypted", "yes (privacy)"); }
                    summary = format!("{} · radio {src} → {}{dst}", DATA_TYPES[dt], if group { "TG " } else { "ID " });
                    self.last_call = Some((dst, src, std::time::Instant::now()));
                    d.entity = Some((format!("dmr:tg:{dst}"), format!("{} {dst}", if group { "talkgroup" } else { "private" })));
                } else {
                    summary = format!("{} (corrupted)", DATA_TYPES[dt]);
                }
            }
        }
        d.summary = format!("{summary} · CC {cc}{}", ts.map(|t| format!(" · TS{t}")).unwrap_or_default());
        if d.from.is_empty() { d.from = format!("CC{cc}"); }
        Some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoders::testutil::fm_iq;

    #[test]
    fn decodes_voice_header_from_iq() {
        // full LC: group call, TG 214, source 2140001
        let mut lc = [0u8; 12];
        lc[0] = 0x00; lc[1] = 0x00; lc[2] = 0x00;
        lc[3..6].copy_from_slice(&214u32.to_be_bytes()[1..]);
        lc[6..9].copy_from_slice(&2_140_001u32.to_be_bytes()[1..]);
        let p = rs129_parity(&lc[..9].try_into().unwrap());
        for i in 0..3 { lc[9 + i] = p[i] ^ 0x96; }
        // BPTC encode (data only, parity left zero) + interleave
        let mut de = [0u8; 196];
        for (i, pos) in bptc_positions().iter().enumerate() { de[*pos] = (lc[i / 8] >> (7 - i % 8)) & 1; }
        let mut raw = [0u8; 196];
        for a in 0..196 { raw[(a * 181) % 196] = de[a]; }
        let mut bits: Vec<u8> = vec![0; 24]; // CACH
        bits.extend(&raw[..98]);
        let slot: Vec<u8> = [0, 0, 0, 1, 0, 0, 0, 1].iter().cloned().chain(std::iter::repeat(0).take(12)).collect(); // CC1, DT1
        bits.extend(&slot[..10]);
        for i in (0..48).rev() { bits.push(((0xDFF5_7D75_DF5Du64 >> i) & 1) as u8); }
        bits.extend(&slot[10..]);
        bits.extend(&raw[98..]);
        // dibits → 4FSK deviation at 48 kHz (10 samples/symbol)
        let mut dev = vec![0f32; 4800];
        for d in bits.chunks(2) {
            let lv = dibit_level((d[0] << 1) | d[1]);
            for _ in 0..10 { dev.push(lv * 648.0); }
        }
        dev.extend(vec![0f32; 4800]);
        let iq = fm_iq(&dev, 48_000.0, 0.02);
        let mut dec = DmrDecoder::new(48_000.0);
        let mut out = vec![];
        for c in iq.chunks(960) { dec.process(c, &mut out); }
        let d = out.iter().find(|d| d.from == "2140001").unwrap_or_else(|| panic!("{out:?}"));
        assert!(d.summary.contains("TG 214"), "{}", d.summary);
        assert!(d.fields.iter().any(|(k, v)| k == "colour code" && v == "1"));
    }
}
