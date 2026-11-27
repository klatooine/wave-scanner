//! POCSAG pagers: 2-FSK NRZ at 512 / 1200 / 2400 bd (all decoded in parallel), BCH(31,21)
//! codewords in batches after the 0x7CD215D8 sync word.
use super::{Boxcar, Decoded, Dpll};
use crate::dsp::FmDemod;
use num_complex::Complex32;

const SYNC: u32 = 0x7CD2_15D8;
const IDLE: u32 = 0x7A89_C197;
const BCH_POLY: u32 = 0x769;

fn bch_syndrome(cw: u32) -> u32 {
    // remainder of the 31-bit code (cw >> 1) divided by the generator
    let mut r = cw >> 1;
    for i in (10..31).rev() {
        if r & (1 << i) != 0 { r ^= BCH_POLY << (i - 10); }
    }
    r & 0x3FF
}

fn valid(cw: u32) -> bool {
    bch_syndrome(cw) == 0 && cw.count_ones() % 2 == 0
}

/// Accept a codeword with ≤1 bit error (corrected).
fn correct(cw: u32) -> Option<u32> {
    if valid(cw) { return Some(cw); }
    (0..32).map(|i| cw ^ (1 << i)).find(|c| valid(*c))
}

pub fn encode_cw(data21: u32) -> u32 {
    let mut r = data21 << 10;
    for i in (10..31).rev() {
        if r & (1 << i) != 0 { r ^= BCH_POLY << (i - 10); }
    }
    let cw = ((data21 << 10) | (r & 0x3FF)) << 1;
    cw | (cw.count_ones() & 1)
}

struct Rx {
    baud: u32,
    dpll: Dpll,
    sr: u32,
    invert: Option<bool>,
    in_batch: bool,
    nbits: u32,
    cws: Vec<u32>,
    // message being assembled
    addr: Option<(u32, u8)>,
    payload: Vec<u32>,
    errors: u32,
    quiet: u32,
}

const NUMERIC: &[u8; 16] = b"0123456789*U -)(";

impl Rx {
    fn new(rate: f32, baud: u32) -> Self {
        Self { baud, dpll: Dpll::new(rate / baud as f32), sr: 0, invert: None, in_batch: false, nbits: 0, cws: vec![], addr: None, payload: vec![], errors: 0, quiet: 0 }
    }

    fn flush(&mut self, out: &mut Vec<Decoded>) {
        let Some((ric, func)) = self.addr.take() else { self.payload.clear(); return };
        let data: Vec<u32> = std::mem::take(&mut self.payload);
        let mut d = Decoded { proto: "POCSAG", from: format!("{ric}"), ..Default::default() };
        let text = if data.is_empty() {
            String::new()
        } else if func == 0 {
            // numeric: 5 BCD digits per codeword, each nibble bit-reversed
            let mut s = String::new();
            for w in &data {
                for k in 0..5 {
                    let nib = (w >> (16 - 4 * k)) & 0xF;
                    let rev = ((nib & 1) << 3) | ((nib & 2) << 1) | ((nib & 4) >> 1) | ((nib & 8) >> 3);
                    s.push(NUMERIC[rev as usize] as char);
                }
            }
            s.trim().to_string()
        } else {
            // alphanumeric: 7-bit LSB-first characters across the 20-bit payloads
            let mut bits: Vec<u8> = vec![];
            for w in &data { for k in (0..20).rev() { bits.push(((w >> k) & 1) as u8); } }
            bits.chunks_exact(7).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (b << i)))
                .filter(|c| *c != 0 && *c != 0x04)
                .map(|c| if (0x20..0x7F).contains(&c) || c == b'\n' { c as char } else { '·' })
                .collect::<String>().trim().to_string()
        };
        d.summary = if text.is_empty() { "tone-only page (no message)".into() } else { text.clone() };
        d.field("RIC (pager address)", ric.to_string());
        d.field("function", format!("{func} ({})", ["numeric", "alert 1", "alert 2", "alphanumeric"][func as usize & 3]));
        d.field("baud", self.baud.to_string());
        if self.errors > 0 { d.field("corrected bit errors", self.errors.to_string()); }
        d.entity = Some((format!("pocsag:{ric}"), format!("pager {ric}")));
        self.errors = 0;
        out.push(d);
    }

    fn bit(&mut self, b: bool, out: &mut Vec<Decoded>) {
        self.sr = (self.sr << 1) | b as u32;
        if !self.in_batch {
            let inv = match self.sr { SYNC => Some(false), x if x == !SYNC => Some(true), _ => None };
            if let Some(i) = inv {
                self.invert = Some(i);
                self.quiet = 0;
                self.in_batch = true;
                self.nbits = 0;
                self.cws.clear();
            }
            return;
        }
        self.nbits += 1;
        if self.nbits < 32 { return; }
        self.nbits = 0;
        self.quiet = 0;
        let raw = if self.invert == Some(true) { !self.sr } else { self.sr };
        let pos = self.cws.len(); // 0..16 within the batch
        match correct(raw) {
            Some(cw) => {
                if cw != raw { self.errors += 1; }
                if cw == IDLE {
                    self.flush(out);
                } else if cw & 0x8000_0000 == 0 {
                    self.flush(out);
                    let frame = (pos / 2) as u32;
                    self.addr = Some((((cw >> 13) & 0x3FFFF) << 3 | frame, ((cw >> 11) & 3) as u8));
                } else if self.addr.is_some() {
                    self.payload.push((cw >> 11) & 0xFFFFF);
                }
            }
            None => self.flush(out),
        }
        self.cws.push(raw);
        if self.cws.len() == 16 {
            // after a batch a new sync word follows (or the transmission ends)
            self.in_batch = false;
            self.cws.clear();
        }
    }
}

pub struct PocsagDecoder {
    fm: FmDemod,
    lp: Boxcar,
    rx: Vec<Rx>,
    a: Vec<f32>,
    rate: f32,
}

impl PocsagDecoder {
    pub fn new(rate: f32) -> Self {
        Self { fm: FmDemod::new(4_500.0, rate), lp: Boxcar::new((rate / 2400.0 * 0.5) as usize), rx: [512, 1200, 2400].iter().map(|b| Rx::new(rate, *b)).collect(), a: vec![], rate }
    }
    pub fn process(&mut self, x: &[Complex32], out: &mut Vec<Decoded>) {
        self.fm.process(x, &mut self.a);
        for &v in &self.a {
            let y = self.lp.push(v);
            for r in &mut self.rx {
                if let Some(b) = r.dpll.push(y) { r.bit(b, out); }
            }
        }
        // end of transmission: flush pending messages after ~0.5 s without codewords
        for r in &mut self.rx {
            r.quiet += self.a.len() as u32;
            if r.quiet as f32 > self.rate * 0.5 && (r.in_batch || r.addr.is_some()) {
                r.quiet = 0;
                r.in_batch = false;
                r.flush(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoders::testutil::*;

    #[test]
    fn bch_roundtrip() {
        let cw = encode_cw(0x12345);
        assert!(valid(cw));
        assert_eq!(correct(cw ^ (1 << 7)), Some(cw));
    }

    #[test]
    fn decodes_alpha_page_from_iq() {
        let ric: u32 = 1_234_560;
        let msg = "HELLO WAVE";
        // codewords
        let mut cws: Vec<u32> = vec![IDLE; 16];
        let frame = (ric & 7) as usize;
        cws[frame * 2] = encode_cw(((ric >> 3) << 2) | 3);
        let mut bits: Vec<u8> = vec![];
        for c in msg.bytes() { for i in 0..7 { bits.push((c >> i) & 1); } }
        while bits.len() % 20 != 0 { bits.push(0); }
        for (k, ch) in bits.chunks(20).enumerate() {
            let data = ch.iter().fold(0u32, |a, b| (a << 1) | *b as u32);
            cws[frame * 2 + 1 + k] = encode_cw((1 << 20) | data);
        }
        let mut stream: Vec<bool> = (0..576).map(|i| i % 2 == 0).collect();
        let mut push32 = |w: u32, s: &mut Vec<bool>| for i in (0..32).rev() { s.push((w >> i) & 1 == 1) };
        push32(SYNC, &mut stream);
        for cw in &cws { push32(*cw, &mut stream); }
        // POCSAG: binary 1 = negative deviation
        let levels: Vec<f32> = stream.iter().map(|b| if *b { -4500.0 } else { 4500.0 }).collect();
        let mut base = vec![0.0f32; 1000];
        base.extend(nrz(&levels, 48_000.0 / 1200.0));
        base.extend(vec![0.0f32; 48_000]);
        let iq = fm_iq(&base, 48_000.0, 0.05);
        let mut dec = PocsagDecoder::new(48_000.0);
        let mut out = vec![];
        for c in iq.chunks(2400) { dec.process(c, &mut out); }
        let hit = out.iter().find(|d| d.from == ric.to_string()).unwrap_or_else(|| panic!("{out:?}"));
        assert_eq!(hit.summary, msg);
    }
}
