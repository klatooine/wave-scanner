//! ACARS (aircraft datalink): AM carrier with 2400 bd MSK audio (1200 Hz = bit toggles,
//! 2400 Hz = bit repeats), 7-bit chars + parity, LSB first, CRC-16 block check.
use super::{crc16_kermit, Boxcar, Decoded, Dpll};
use crate::dsp::{Decim, FmDemod};
use num_complex::Complex32;
use std::f32::consts::TAU;

pub const CHANNELS: [(f64, &str); 3] = [(131.525e6, "ACARS 131.525"), (131.725e6, "ACARS 131.725 (main EU)"), (131.825e6, "ACARS 131.825")];

pub struct AcarsDecoder {
    dc: f32,
    lo: Complex32,
    step: Complex32,
    lp: Decim,
    disc: FmDemod,
    smooth: Boxcar,
    dpll: Dpll,
    prev_bit: u8,
    same_run: u32,
    window: u32,
    state: State,
    a: Vec<Complex32>,
    b: Vec<Complex32>,
    c: Vec<f32>,
    pub debug: Option<Vec<u8>>,
}

enum State {
    Hunt,
    Frame { bytes: Vec<u8>, cur: u8, n: u8 },
}

impl AcarsDecoder {
    pub fn new(rate: f32) -> Self {
        Self {
            dc: 0.0,
            lo: Complex32::new(1.0, 0.0),
            step: Complex32::from_polar(1.0, -TAU * 1800.0 / rate),
            lp: Decim::new(1, 1_500.0 / rate, 63),
            disc: FmDemod::new(600.0, rate),
            smooth: Boxcar::new((rate / 2400.0 * 0.4) as usize),
            dpll: Dpll::new(rate / 2400.0),
            prev_bit: 1,
            same_run: 0,
            window: 0,
            state: State::Hunt,
            a: vec![], b: vec![], c: vec![], debug: None,
        }
    }

    pub fn process(&mut self, x: &[Complex32], out: &mut Vec<Decoded>) {
        // AM envelope → audio (DC removed) → shift 1800 Hz to 0 → instantaneous freq: +600 = 2400 Hz, −600 = 1200 Hz
        self.a.clear();
        for s in x {
            let e = s.norm();
            self.dc += (e - self.dc) * 0.001;
            self.a.push(self.lo * (e - self.dc));
            self.lo *= self.step;
        }
        self.lo /= self.lo.norm();
        self.lp.process(&self.a, &mut self.b);
        self.disc.process(&self.b, &mut self.c);
        for i in 0..self.c.len() {
            let y = self.smooth.push(self.c[i]);
            if let Some(hi) = self.dpll.push(y) {
                // 2400 Hz → same bit, 1200 Hz → toggle. The pre-key is all 1s: a long run of
                // "same" tones re-establishes the absolute bit reference.
                if hi { self.same_run += 1 } else { self.same_run = 0 }
                if self.same_run >= 24 { self.prev_bit = 1; }
                let bit = if hi { self.prev_bit } else { self.prev_bit ^ 1 };
                self.prev_bit = bit;
                if let Some(d) = self.debug.as_mut() { d.push(bit); }
                self.bit(bit, out);
            }
        }
    }

    fn bit(&mut self, bit: u8, out: &mut Vec<Decoded>) {
        match &mut self.state {
            State::Hunt => {
                self.window = (self.window >> 1) | ((bit as u32) << 23);
                if self.window == 0x01_16_16 {
                    self.state = State::Frame { bytes: vec![], cur: 0, n: 0 };
                }
            }
            State::Frame { bytes, cur, n } => {
                *cur |= bit << *n;
                *n += 1;
                if *n < 8 { return; }
                let byte = *cur;
                *cur = 0;
                *n = 0;
                bytes.push(byte);
                let c = byte & 0x7F;
                // after ETX/ETB come 2 BCS bytes and DEL
                let end = bytes.len() >= 3 && matches!(bytes[bytes.len() - 3] & 0x7F, 0x03 | 0x17);
                if end || bytes.len() > 260 || (bytes.len() > 1 && c == 0x7F) {
                    let frame = std::mem::take(bytes);
                    self.state = State::Hunt;
                    self.window = 0;
                    if let Some(d) = parse(&frame) { out.push(d); }
                }
            }
        }
    }
}

fn label_meaning(l: &str) -> &'static str {
    match l {
        "_\u{7f}" | "_d" => "general response / keep-alive",
        "Q0" => "link test",
        "SA" => "media advisory (link status)",
        "H1" => "message to/from the crew or cockpit printer",
        "5Z" => "airline-defined message",
        "10" | "11" | "12" | "13" | "14" | "15" | "16" | "17" | "18" | "19" | "20" | "21" | "22" | "23" => "position / weather / airline ops report",
        "80" | "81" | "82" | "83" | "84" => "aircraft performance / OOOI (out-off-on-in) times",
        "B1" | "B2" | "B3" | "B4" | "B5" | "B6" => "ATC request (oceanic clearance, departure clearance…)",
        "C1" => "ATC communications",
        "QA" | "QB" | "QC" | "QD" | "QE" | "QF" => "OOOI event (gate out / takeoff / landing / gate in)",
        "RA" => "ACARS printer message (uplink)",
        "4N" | "4T" => "airline operations",
        _ => "",
    }
}

pub fn parse(frame: &[u8]) -> Option<Decoded> {
    // mode(1) reg(7) ack(1) label(2) block(1) [STX text ETX] BCS(2) DEL
    if frame.len() < 13 { return None; }
    let etx = frame.iter().position(|b| matches!(b & 0x7F, 0x03 | 0x17))?;
    if etx + 2 >= frame.len() + 1 { return None; }
    let bcs_ok = frame.len() >= etx + 3 && crc16_kermit(&frame[..etx + 3]) == 0;
    let s: Vec<u8> = frame.iter().map(|b| b & 0x7F).collect();
    let txt = |a: usize, b: usize| -> String { s[a..b.min(s.len())].iter().map(|c| if (0x20..0x7F).contains(c) { *c as char } else { ' ' }).collect() };
    let mode = s[0] as char;
    let reg = txt(1, 8).trim_start_matches('.').trim().to_string();
    let label = txt(9, 11);
    let block = s[11] as char;
    let mut text = String::new();
    let mut flight = String::new();
    let mut msgno = String::new();
    if s[12] == 0x02 && etx > 13 {
        let body = txt(13, etx);
        // downlinks (block id is a digit) start with msg number (4) + flight id (6)
        if block.is_ascii_digit() && body.len() >= 10 {
            msgno = body[..4].to_string();
            flight = body[4..10].trim().to_string();
            text = body[10..].to_string();
        } else {
            text = body;
        }
    }
    if !bcs_ok && reg.chars().any(|c| !c.is_ascii_alphanumeric() && c != '-') { return None; }
    let mut d = Decoded { proto: "ACARS", from: if reg.is_empty() { "?".into() } else { reg.clone() }, ..Default::default() };
    let lm = label_meaning(&label);
    let dir = if block.is_ascii_digit() { "air→ground" } else { "ground→air" };
    d.summary = format!("{}{}{}",
        if flight.is_empty() { String::new() } else { format!("{flight} ") },
        if lm.is_empty() { format!("label {label}") } else { lm.to_string() },
        if text.trim().is_empty() { String::new() } else { format!(": {}", text.trim().chars().take(120).collect::<String>()) });
    d.field("registration", reg.clone());
    d.field("flight", flight.clone());
    d.field("label", format!("{label} {lm}"));
    d.field("direction", dir);
    d.field("mode", mode.to_string());
    d.field("block / msg no", format!("{block} {msgno}"));
    d.field("checksum", if bcs_ok { "OK" } else { "BAD (may contain errors)" });
    d.field("text", text.trim().to_string());
    d.entity = Some((format!("acars:{reg}"), if flight.is_empty() { reg } else { format!("{reg} ({flight})") }));
    Some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_parity(c: u8) -> u8 { if c.count_ones() % 2 == 0 { c | 0x80 } else { c } }

    #[test]
    fn decodes_acars_from_am_iq() {
        let mut body: Vec<u8> = vec![];
        body.push(b'2');
        body.extend(b".EC-MLD");
        body.push(0x15); // NAK
        body.extend(b"H1");
        body.push(b'5');
        body.push(0x02);
        body.extend(b"M42AIB3456");
        body.extend(b"WAVE SCANNER ACARS TEST");
        body.push(0x03);
        let body: Vec<u8> = body.iter().map(|c| with_parity(*c)).collect();
        let crc = crc16_kermit(&body);
        let mut frame: Vec<u8> = vec![0xFF; 16];
        frame.extend([with_parity(b'+'), with_parity(b'*'), 0x16, 0x16, with_parity(0x01)]);
        frame.extend(&body);
        frame.extend(crc.to_le_bytes());
        frame.push(with_parity(0x7F));
        // bits LSB first → tones (1200 toggle / 2400 same), MSK audio
        let rate = 48_000.0f32;
        let sps = rate / 2400.0;
        let mut prev = 1u8;
        let mut ph = 0f32;
        let mut audio = vec![0f32; 3000];
        for b in &frame {
            for i in 0..8 {
                let bit = (b >> i) & 1;
                let f = if bit == prev { 2400.0 } else { 1200.0 };
                prev = bit;
                for _ in 0..sps as usize { ph += TAU * f / rate; audio.push(ph.sin()); }
            }
        }
        audio.extend(vec![0f32; 3000]);
        let mut seed = 5u64;
        let iq: Vec<Complex32> = audio.iter().map(|a| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let n = ((seed >> 40) as f32 / 16_777_216.0 - 0.5) * 0.04;
            Complex32::from_polar(0.4 * (1.0 + 0.6 * a), 0.3) + Complex32::new(n, n)
        }).collect();
        let mut dec = AcarsDecoder::new(rate);
        let mut out = vec![];
        for c in iq.chunks(4800) { dec.process(c, &mut out); }
        assert_eq!(out.len(), 1, "{out:?}");
        let d = &out[0];
        assert_eq!(d.from, "EC-MLD");
        assert!(d.fields.iter().any(|(k, v)| k == "checksum" && v == "OK"), "{:?}", d.fields);
        assert!(d.fields.iter().any(|(k, v)| k == "flight" && v == "IB3456"), "{:?}", d.fields);
        assert!(d.summary.contains("WAVE SCANNER ACARS TEST"), "{}", d.summary);
    }
}
