//! AIS (ships): 9600 bd GMSK on 161.975 / 162.025 MHz, HDLC + NRZI framing.
use super::{Boxcar, Decoded, Dpll, Hdlc};
use crate::dsp::FmDemod;
use num_complex::Complex32;

pub const CHANNELS: [(f64, &str); 2] = [(161.975e6, "AIS 1 (87B)"), (162.025e6, "AIS 2 (88B)")];

pub struct AisDecoder {
    fm: FmDemod,
    lp: Boxcar,
    dpll: Dpll,
    hdlc: Hdlc,
    tmp: Vec<f32>,
}

impl AisDecoder {
    /// `rate`: complex sample rate of the channel (e.g. 48 kHz)
    pub fn new(rate: f32) -> Self {
        Self { fm: FmDemod::new(2_400.0, rate), lp: Boxcar::new((rate / 9600.0 * 0.6) as usize), dpll: Dpll::new(rate / 9600.0), hdlc: Hdlc::new(128), tmp: vec![] }
    }
    pub fn process(&mut self, x: &[Complex32], out: &mut Vec<Decoded>) {
        self.fm.process(x, &mut self.tmp);
        for &v in &self.tmp {
            let y = self.lp.push(v);
            if let Some(b) = self.dpll.push(y) {
                if let Some(frame) = self.hdlc.push(b) {
                    if let Some(d) = parse(&frame) { out.push(d); }
                }
            }
        }
    }
}

struct Bits<'a>(&'a [u8]);
impl Bits<'_> {
    fn len(&self) -> usize { self.0.len() * 8 }
    fn u(&self, start: usize, n: usize) -> u64 {
        let mut v = 0u64;
        for i in start..start + n {
            let bit = if i < self.len() { (self.0[i / 8] >> (7 - i % 8)) & 1 } else { 0 };
            v = (v << 1) | bit as u64;
        }
        v
    }
    fn i(&self, start: usize, n: usize) -> i64 {
        let v = self.u(start, n) as i64;
        if v & (1 << (n - 1)) != 0 { v - (1 << n) } else { v }
    }
    fn text(&self, start: usize, chars: usize) -> String {
        let s: String = (0..chars).map(|k| {
            let c = self.u(start + k * 6, 6) as u8;
            (if c < 32 { c + 64 } else { c }) as char
        }).collect();
        s.trim_end_matches(['@', ' ']).trim().to_string()
    }
}

pub fn mid_country(mmsi: u32) -> &'static str {
    match mmsi / 1_000_000 {
        224 | 225 => "Spain", 226..=228 => "France", 232..=235 => "UK", 211 | 218 => "Germany", 244..=246 => "Netherlands",
        247 => "Italy", 255 | 263 => "Portugal", 248 | 249 | 215 | 229 | 256 => "Malta", 636 | 637 => "Liberia",
        351..=357 | 370..=373 => "Panama", 538 => "Marshall Is.", 209 | 210 | 212 | 5 => "Cyprus", 240 | 241 | 237 | 239 => "Greece",
        219 | 220 => "Denmark", 257..=259 => "Norway", 265 | 266 => "Sweden", 230 => "Finland", 242 => "Morocco",
        303 | 338 | 366..=369 => "USA", 412..=414 => "China", 477 => "Hong Kong", 563..=566 => "Singapore",
        _ => "—",
    }
}

const NAV: [&str; 16] = [
    "under way (engine)", "at anchor", "not under command", "restricted manoeuvrability", "constrained by draught",
    "moored", "aground", "fishing", "under way (sailing)", "reserved", "reserved", "towing astern", "pushing / towing",
    "reserved", "AIS-SART emergency", "undefined",
];

pub fn ship_type(t: u8) -> &'static str {
    match t {
        20..=29 => "wing in ground", 30 => "fishing", 31 | 32 => "towing", 33 => "dredging", 34 => "diving ops", 35 => "military",
        36 => "sailing", 37 => "pleasure craft", 40..=49 => "high-speed craft", 50 => "pilot", 51 => "search & rescue",
        52 => "tug", 53 => "port tender", 55 => "law enforcement", 58 => "medical", 60..=69 => "passenger", 70..=79 => "cargo",
        80..=89 => "tanker", 90..=99 => "other", _ => "unknown",
    }
}

fn latlon(b: &Bits, lon_at: usize, lon_bits: usize, lat_at: usize, lat_bits: usize) -> Option<(f64, f64)> {
    let lon = b.i(lon_at, lon_bits) as f64 / 600_000.0;
    let lat = b.i(lat_at, lat_bits) as f64 / 600_000.0;
    (lon.abs() <= 180.0 && lat.abs() <= 90.0 && !(lat == 91.0 || lon == 181.0)).then_some((lat, lon))
}

pub fn parse(frame: &[u8]) -> Option<Decoded> {
    let b = Bits(frame);
    if b.len() < 38 { return None; }
    let typ = b.u(0, 6) as u8;
    let mmsi = b.u(8, 30) as u32;
    let mut d = Decoded { proto: "AIS", from: format!("{mmsi:09}"), ..Default::default() };
    d.field("MMSI", format!("{mmsi:09} ({})", mid_country(mmsi)));
    d.field("type", typ.to_string());
    let key = format!("ais:{mmsi}");
    match typ {
        1..=3 => {
            if b.len() < 168 { return None; }
            let nav = b.u(38, 4) as usize;
            let sog = b.u(50, 10) as f64 / 10.0;
            let cog = b.u(116, 12) as f64 / 10.0;
            let hdg = b.u(128, 9);
            d.pos = latlon(&b, 61, 28, 89, 27);
            d.summary = format!("position · {} · {:.1} kn · course {:.0}°", NAV[nav], sog, cog);
            d.field("status", NAV[nav]);
            d.field("speed", format!("{sog:.1} kn"));
            d.field("course", format!("{cog:.1}°"));
            if hdg < 360 { d.field("heading", format!("{hdg}°")); }
            d.entity = Some((key, String::new()));
        }
        4 => {
            d.pos = latlon(&b, 79, 28, 107, 27);
            d.summary = format!("base station · UTC {:02}:{:02}:{:02}", b.u(61, 5), b.u(66, 6), b.u(72, 6));
            d.entity = Some((key, "AIS base station".into()));
        }
        5 => {
            if b.len() < 420 { return None; }
            let call = b.text(70, 7);
            let name = b.text(112, 20);
            let st = b.u(232, 8) as u8;
            let dest = b.text(302, 20);
            let draught = b.u(294, 8) as f64 / 10.0;
            let len = b.u(240, 9) + b.u(249, 9);
            d.summary = format!("{name} ({call}) · {} · → {dest}", ship_type(st));
            d.field("name", name.clone());
            d.field("callsign", call);
            d.field("ship type", ship_type(st));
            d.field("length", format!("{len} m"));
            d.field("draught", format!("{draught:.1} m"));
            d.field("destination", dest);
            d.entity = Some((key, name));
        }
        18 | 19 => {
            if b.len() < 133 { return None; }
            let sog = b.u(46, 10) as f64 / 10.0;
            let cog = b.u(112, 12) as f64 / 10.0;
            d.pos = latlon(&b, 57, 28, 85, 27);
            let name = if typ == 19 && b.len() >= 263 { b.text(143, 20) } else { String::new() };
            d.summary = format!("class B position · {sog:.1} kn · course {cog:.0}°");
            d.field("speed", format!("{sog:.1} kn"));
            d.entity = Some((key, name));
        }
        21 => {
            let name = b.text(43, 20);
            d.pos = latlon(&b, 164, 28, 192, 27);
            d.summary = format!("aid to navigation · {name}");
            d.entity = Some((key, name));
        }
        24 => {
            let part = b.u(38, 2);
            if part == 0 {
                let name = b.text(40, 20);
                d.summary = format!("static data · {name}");
                d.entity = Some((key, name));
            } else {
                let st = b.u(40, 8) as u8;
                let call = b.text(90, 7);
                d.summary = format!("static data · {} · callsign {call}", ship_type(st));
                d.entity = Some((key, String::new()));
            }
        }
        _ => d.summary = format!("message type {typ}"),
    }
    if let Some((la, lo)) = d.pos { d.field("position", format!("{la:.5}, {lo:.5}")); }
    Some(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoders::testutil::*;

    fn put(bits: &mut Vec<u8>, v: i64, n: usize) {
        for i in (0..n).rev() { bits.push(((v >> i) & 1) as u8); }
    }
    fn pack(bits: &[u8]) -> Vec<u8> {
        bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (b << (7 - i)))).collect()
    }

    #[test]
    fn decodes_position_from_iq() {
        let mut bits = vec![];
        put(&mut bits, 1, 6); put(&mut bits, 0, 2); put(&mut bits, 224_123_456, 30);
        put(&mut bits, 0, 4); put(&mut bits, 0, 8); put(&mut bits, 123, 10); put(&mut bits, 1, 1);
        put(&mut bits, (-3.7038 * 600_000.0f64).round() as i64, 28); put(&mut bits, (36.5 * 600_000.0f64).round() as i64, 27);
        put(&mut bits, 2705, 12); put(&mut bits, 270, 9); put(&mut bits, 30, 6);
        while bits.len() < 168 { bits.push(0); }
        let payload = pack(&bits);
        let levels: Vec<f32> = hdlc_levels(&payload, 4).iter().map(|l| if *l { 2400.0 } else { -2400.0 }).collect();
        let mut base = vec![0.0f32; 300];
        base.extend(nrz(&levels, 5.0));
        base.extend(vec![0.0; 300]);
        let iq = fm_iq(&base, 48_000.0, 0.05);
        let mut dec = AisDecoder::new(48_000.0);
        let mut out = vec![];
        for c in iq.chunks(1000) { dec.process(c, &mut out); }
        assert_eq!(out.len(), 1, "{out:?}");
        let d = &out[0];
        assert_eq!(d.from, "224123456");
        let (la, lo) = d.pos.unwrap();
        assert!((la - 36.5).abs() < 1e-4 && (lo + 3.7038).abs() < 1e-4);
        assert!(d.summary.contains("12.3 kn"), "{}", d.summary);
    }
}
