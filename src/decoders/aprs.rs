//! APRS (amateur packet radio): 1200 bd AFSK (1200/2200 Hz) over NFM on 144.800 MHz (Europe),
//! AX.25 UI frames.
use super::{Boxcar, Decoded, Dpll, Hdlc};
use crate::dsp::{Decim, FmDemod};
use num_complex::Complex32;
use std::f32::consts::TAU;

pub const CHANNELS: [(f64, &str); 1] = [(144.800e6, "APRS Europe")];

pub struct AprsDecoder {
    fm: FmDemod,
    rate: f32,
    lo: Complex32,
    lo_step: Complex32,
    lp: Decim,
    tone: FmDemod,
    smooth: Boxcar,
    dpll: Dpll,
    hdlc: Hdlc,
    a: Vec<f32>,
    b: Vec<Complex32>,
    c: Vec<Complex32>,
    d: Vec<f32>,
}

impl AprsDecoder {
    pub fn new(rate: f32) -> Self {
        Self {
            fm: FmDemod::new(3_000.0, rate),
            rate,
            lo: Complex32::new(1.0, 0.0),
            lo_step: Complex32::from_polar(1.0, -TAU * 1700.0 / rate),
            lp: Decim::new(1, 1_100.0 / rate, 63),
            tone: FmDemod::new(500.0, rate),
            smooth: Boxcar::new((rate / 1200.0 * 0.4) as usize),
            dpll: Dpll::new(rate / 1200.0),
            hdlc: Hdlc::new(400),
            a: vec![], b: vec![], c: vec![], d: vec![],
        }
    }
    pub fn process(&mut self, x: &[Complex32], out: &mut Vec<Decoded>) {
        let _ = self.rate;
        self.fm.process(x, &mut self.a);
        // audio → complex baseband around 1700 Hz → instantaneous frequency (mark −500, space +500)
        self.b.clear();
        for v in &self.a {
            self.b.push(self.lo * *v);
            self.lo *= self.lo_step;
        }
        self.lo /= self.lo.norm();
        self.lp.process(&self.b, &mut self.c);
        self.tone.process(&self.c, &mut self.d);
        for &v in &self.d {
            let y = self.smooth.push(v);
            if let Some(bit) = self.dpll.push(y) {
                if let Some(f) = self.hdlc.push(bit) {
                    if let Some(d) = parse(&f) { out.push(d); }
                }
            }
        }
    }
}

fn addr(b: &[u8]) -> String {
    let call: String = b[..6].iter().map(|c| (c >> 1) as char).collect::<String>().trim().to_string();
    let ssid = (b[6] >> 1) & 0x0F;
    if ssid > 0 { format!("{call}-{ssid}") } else { call }
}

fn parse_coord(s: &str, deg_digits: usize) -> Option<f64> {
    // DDMM.mmN / DDDMM.mmE
    if s.len() < deg_digits + 6 { return None; }
    let d: f64 = s[..deg_digits].parse().ok()?;
    let m: f64 = s[deg_digits..deg_digits + 5].replace(' ', "0").parse().ok()?;
    let h = s.as_bytes()[deg_digits + 5] as char;
    let v = d + m / 60.0;
    Some(if h == 'S' || h == 'W' { -v } else { v })
}

pub fn parse(f: &[u8]) -> Option<Decoded> {
    if f.len() < 16 { return None; }
    let dest = addr(&f[0..7]);
    let src = addr(&f[7..14]);
    let mut i = 14;
    let mut path = vec![];
    if f[13] & 1 == 0 {
        while i + 7 <= f.len() {
            path.push(addr(&f[i..i + 7]));
            let last = f[i + 6] & 1 == 1;
            i += 7;
            if last { break; }
        }
    }
    if i + 2 > f.len() || f[i] != 0x03 { return None; }
    let info = String::from_utf8_lossy(&f[i + 2..]).to_string();
    let mut d = Decoded { proto: "APRS", from: src.clone(), ..Default::default() };
    d.field("to", dest.clone());
    if !path.is_empty() { d.field("path", path.join(",")); }
    let body = info.trim_end();
    let kind = body.chars().next().unwrap_or(' ');
    let pos_str = match kind {
        '!' | '=' => Some(&body[1..]),
        '/' | '@' if body.len() > 8 => Some(&body[8..]),
        _ => None,
    };
    let mut comment = String::new();
    if let Some(p) = pos_str {
        if p.len() >= 19 {
            if let (Some(lat), Some(lon)) = (parse_coord(&p[0..8], 2), parse_coord(&p[9..18], 3)) {
                d.pos = Some((lat, lon));
                comment = p[19..].to_string();
            }
        }
    }
    d.summary = match kind {
        '!' | '=' | '/' | '@' if d.pos.is_some() => format!("position {}", comment.trim()),
        '>' => format!("status: {}", &body[1..]),
        ':' => format!("message: {}", &body[1..]),
        '`' | '\'' => "Mic-E position (Kenwood/Yaesu radio)".into(),
        'T' => "telemetry".into(),
        ';' => format!("object: {}", body.get(1..10).unwrap_or("")),
        '_' => "weather report".into(),
        _ => body.chars().take(60).collect(),
    };
    d.field("raw", body.to_string());
    d.entity = Some((format!("aprs:{src}"), src));
    if let Some((la, lo)) = d.pos { d.field("position", format!("{la:.4}, {lo:.4}")); }
    Some(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoders::testutil::*;

    fn enc_addr(call: &str, ssid: u8, last: bool) -> Vec<u8> {
        let mut v: Vec<u8> = format!("{call:<6}").bytes().take(6).map(|c| c << 1).collect();
        v.push(0x60 | (ssid << 1) | last as u8);
        v
    }

    #[test]
    fn decodes_ax25_from_iq() {
        let mut f = enc_addr("APRS", 0, false);
        f.extend(enc_addr("EA4ABC", 9, false));
        f.extend(enc_addr("WIDE2", 1, true));
        f.extend([0x03, 0xF0]);
        f.extend(b"!4024.00N/00342.00W>wave-scanner test");
        let levels = hdlc_levels(&f, 25);
        // AFSK: mark 1200 (level true) / space 2200, continuous phase, then FM-modulate (3 kHz dev)
        let rate = 48_000.0f32;
        let sps = rate / 1200.0;
        let mut ph = 0f32;
        let mut audio = vec![0.0f32; 2000];
        for i in 0..(levels.len() as f32 * sps) as usize {
            let tone = if levels[(i as f32 / sps) as usize] { 1200.0 } else { 2200.0 };
            ph += TAU * tone / rate;
            audio.push(ph.sin());
        }
        audio.extend(vec![0.0; 2000]);
        let dev: Vec<f32> = audio.iter().map(|a| a * 3000.0).collect();
        let iq = fm_iq(&dev, rate, 0.05);
        let mut dec = AprsDecoder::new(rate);
        let mut out = vec![];
        for c in iq.chunks(4800) { dec.process(c, &mut out); }
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].from, "EA4ABC-9");
        let (la, lo) = out[0].pos.unwrap();
        assert!((la - 40.4).abs() < 1e-3 && (lo + 3.7).abs() < 1e-3, "{la} {lo}");
    }
}
