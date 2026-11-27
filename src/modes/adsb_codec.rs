//! Mode S / ADS-B (1090ES) demodulator and decoder — pure Rust, no dump1090 needed.
//! Samples: magnitude at 2 Msps (1 bit = 2 samples, PPM).

pub const PREAMBLE_SAMPLES: usize = 16;
pub const LONG_BITS: usize = 112;
pub const SHORT_BITS: usize = 56;
pub const FRAME_SAMPLES: usize = PREAMBLE_SAMPLES + LONG_BITS * 2;

const CRC_POLY: u32 = 0x1FF_F409;

/// CRC-24 used by Mode S (computed over `data`).
pub fn crc24(data: &[u8]) -> u32 {
    let mut crc: u32 = 0;
    for &b in data {
        crc ^= (b as u32) << 16;
        for _ in 0..8 {
            crc <<= 1;
            if crc & 0x100_0000 != 0 {
                crc ^= CRC_POLY;
            }
        }
    }
    crc & 0xFF_FFFF
}

/// Parity residual: 0 for a valid DF17/18 frame; ICAO address for address/parity frames.
pub fn residual(msg: &[u8]) -> u32 {
    let n = msg.len();
    let crc = crc24(&msg[..n - 3]);
    let tail = ((msg[n - 3] as u32) << 16) | ((msg[n - 2] as u32) << 8) | msg[n - 1] as u32;
    crc ^ tail
}

pub fn msg_len_bits(df: u8) -> usize {
    if df >= 16 { LONG_BITS } else { SHORT_BITS }
}

/// Raw frame found in the sample stream.
#[derive(Clone, Debug)]
pub struct RawFrame {
    pub bytes: Vec<u8>,
    pub signal: f32,
}

/// Scan a magnitude buffer for Mode S frames. Returns the number of samples that were
/// fully consumed (caller keeps the tail for the next buffer).
pub fn demodulate(m: &[f32], out: &mut Vec<RawFrame>) -> usize {
    if m.len() < FRAME_SAMPLES + 1 {
        return 0;
    }
    let end = m.len() - FRAME_SAMPLES;
    let mut j = 0;
    let mut bytes = [0u8; 14];
    while j < end {
        // Preamble: pulses at 0, 2, 7, 9 (0.5 µs each).
        let p = &m[j..j + 16];
        if !(p[0] > p[1] && p[1] < p[2] && p[2] > p[3] && p[3] < p[0]
            && p[4] < p[0] && p[5] < p[0] && p[6] < p[0]
            && p[7] > p[8] && p[8] < p[9] && p[9] > p[6])
        {
            j += 1;
            continue;
        }
        let high = (p[0] + p[2] + p[7] + p[9]) / 6.0;
        if p[4] >= high || p[5] >= high || p[11] >= high || p[12] >= high || p[13] >= high || p[14] >= high {
            j += 1;
            continue;
        }
        // Decode bits.
        let data = &m[j + PREAMBLE_SAMPLES..j + FRAME_SAMPLES];
        bytes.fill(0);
        let mut weak = 0;
        for i in 0..LONG_BITS {
            let a = data[2 * i];
            let b = data[2 * i + 1];
            if a > b {
                bytes[i / 8] |= 1 << (7 - (i % 8));
            }
            if (a - b).abs() < high * 0.15 {
                weak += 1;
            }
        }
        let df = bytes[0] >> 3;
        let nbits = msg_len_bits(df);
        let nbytes = nbits / 8;
        if weak > nbits / 4 {
            j += 1;
            continue;
        }
        let ok_df = matches!(df, 0 | 4 | 5 | 11 | 16 | 17 | 18 | 20 | 21);
        if ok_df {
            let msg = &bytes[..nbytes];
            let r = residual(msg);
            let good = match df {
                17 | 18 => r == 0,
                11 => r & 0xFF_FF80 == 0,
                _ => true, // address/parity: validated against known ICAOs by the tracker
            };
            if good {
                out.push(RawFrame { bytes: msg.to_vec(), signal: high * 1.5 });
                j += PREAMBLE_SAMPLES + nbits * 2;
                continue;
            }
        }
        j += 1;
    }
    end
}

// ---------------------------------------------------------------- decoding

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Ident { icao: u32, callsign: String, category: u8, tc: u8 },
    AirbornePos { icao: u32, alt_ft: Option<i32>, odd: bool, lat_cpr: u32, lon_cpr: u32 },
    SurfacePos { icao: u32 },
    Velocity { icao: u32, gs_kt: f32, track_deg: f32, vrate_fpm: i32 },
    Heading { icao: u32, heading_deg: f32, airspeed_kt: f32, vrate_fpm: i32 },
    Altitude { icao: u32, alt_ft: i32 },
    Squawk { icao: u32, squawk: u16 },
    AllCall { icao: u32 },
    Other { icao: u32, df: u8 },
}

impl Msg {
    pub fn icao(&self) -> u32 {
        match self {
            Msg::Ident { icao, .. } | Msg::AirbornePos { icao, .. } | Msg::SurfacePos { icao }
            | Msg::Velocity { icao, .. } | Msg::Heading { icao, .. } | Msg::Altitude { icao, .. }
            | Msg::Squawk { icao, .. } | Msg::AllCall { icao } | Msg::Other { icao, .. } => *icao,
        }
    }
}

/// Read `len` bits starting at 1-indexed bit `start` of `b`.
pub fn bits(b: &[u8], start: usize, len: usize) -> u64 {
    let mut v = 0u64;
    for i in 0..len {
        let bit = start - 1 + i;
        v = (v << 1) | ((b[bit / 8] >> (7 - bit % 8)) & 1) as u64;
    }
    v
}

const CHARSET: &[u8; 64] = b"#ABCDEFGHIJKLMNOPQRSTUVWXYZ##### ###############0123456789######";

fn decode_ac12(a: u32) -> Option<i32> {
    if a & 0x10 != 0 {
        let n = ((a & 0xFE0) >> 1) | (a & 0x0F);
        Some(n as i32 * 25 - 1000)
    } else {
        None // Gillham (gray) code — rare on ADS-B, ignored
    }
}

fn decode_ac13(a: u32) -> Option<i32> {
    let m = a & 0x40 != 0;
    let q = a & 0x10 != 0;
    if !m && q {
        let n = ((a & 0x1F80) >> 2) | ((a & 0x20) >> 1) | (a & 0x0F);
        Some(n as i32 * 25 - 1000)
    } else {
        None
    }
}

fn decode_squawk(id: u32) -> u16 {
    // Bit order (13 bits): C1 A1 C2 A2 C4 A4 X B1 D1 B2 D2 B4 D4
    let b = |n: u32| -> u16 { ((id >> (12 - n)) & 1) as u16 };
    let a = b(1) | b(3) << 1 | b(5) << 2;
    let bb = b(7) | b(9) << 1 | b(11) << 2;
    let c = b(0) | b(2) << 1 | b(4) << 2;
    let d = b(8) | b(10) << 1 | b(12) << 2;
    a * 1000 + bb * 100 + c * 10 + d
}

pub fn decode(b: &[u8]) -> Option<Msg> {
    let df = b[0] >> 3;
    match df {
        17 | 18 => {
            let icao = bits(b, 9, 24) as u32;
            let tc = bits(b, 33, 5) as u8;
            match tc {
                1..=4 => {
                    let cat = bits(b, 38, 3) as u8;
                    let mut cs = String::with_capacity(8);
                    for i in 0..8 {
                        cs.push(CHARSET[bits(b, 41 + i * 6, 6) as usize] as char);
                    }
                    Some(Msg::Ident { icao, callsign: cs.trim_end_matches(['#', ' ']).replace('#', "").to_string(), category: cat, tc })
                }
                5..=8 => Some(Msg::SurfacePos { icao }),
                9..=18 | 20..=22 => {
                    let alt = if tc <= 18 { decode_ac12(bits(b, 41, 12) as u32) } else { None };
                    Some(Msg::AirbornePos {
                        icao,
                        alt_ft: alt,
                        odd: bits(b, 54, 1) == 1,
                        lat_cpr: bits(b, 55, 17) as u32,
                        lon_cpr: bits(b, 72, 17) as u32,
                    })
                }
                19 => {
                    let st = bits(b, 38, 3);
                    let vr_sign = bits(b, 69, 1) == 1;
                    let vr = bits(b, 70, 9) as i32;
                    let vrate = if vr == 0 { 0 } else { (vr - 1) * 64 * if vr_sign { -1 } else { 1 } };
                    match st {
                        1 | 2 => {
                            let mul = if st == 2 { 4.0 } else { 1.0 };
                            let sew = bits(b, 46, 1) == 1;
                            let vew = bits(b, 47, 10) as f32;
                            let sns = bits(b, 57, 1) == 1;
                            let vns = bits(b, 58, 10) as f32;
                            if vew == 0.0 || vns == 0.0 {
                                return Some(Msg::Other { icao, df });
                            }
                            let ve = (vew - 1.0) * mul * if sew { -1.0 } else { 1.0 };
                            let vn = (vns - 1.0) * mul * if sns { -1.0 } else { 1.0 };
                            let gs = (ve * ve + vn * vn).sqrt();
                            let trk = ve.atan2(vn).to_degrees().rem_euclid(360.0);
                            Some(Msg::Velocity { icao, gs_kt: gs, track_deg: trk, vrate_fpm: vrate })
                        }
                        3 | 4 => {
                            let hdg = bits(b, 47, 10) as f32 * 360.0 / 1024.0;
                            let mul = if st == 4 { 4.0 } else { 1.0 };
                            let asp = (bits(b, 58, 10) as f32 - 1.0).max(0.0) * mul;
                            Some(Msg::Heading { icao, heading_deg: hdg, airspeed_kt: asp, vrate_fpm: vrate })
                        }
                        _ => Some(Msg::Other { icao, df }),
                    }
                }
                _ => Some(Msg::Other { icao, df }),
            }
        }
        11 => Some(Msg::AllCall { icao: bits(b, 9, 24) as u32 }),
        0 | 4 | 16 | 20 => {
            let icao = residual(b);
            decode_ac13(bits(b, 20, 13) as u32).map(|a| Msg::Altitude { icao, alt_ft: a })
        }
        5 | 21 => Some(Msg::Squawk { icao: residual(b), squawk: decode_squawk(bits(b, 20, 13) as u32) }),
        _ => None,
    }
}

// ---------------------------------------------------------------- CPR

pub fn nl(lat: f64) -> u32 {
    if lat.abs() >= 87.0 {
        return 1;
    }
    let nz = 15.0;
    let a = 1.0 - (std::f64::consts::PI / (2.0 * nz)).cos();
    let b = (std::f64::consts::PI / 180.0 * lat).cos().powi(2);
    let v = 1.0 - a / b;
    if v <= -1.0 {
        return 1;
    }
    (2.0 * std::f64::consts::PI / v.acos()).floor() as u32
}

fn pmod(a: f64, b: f64) -> f64 {
    let r = a % b;
    if r < 0.0 { r + b } else { r }
}

/// Global airborne CPR decode from an even/odd pair. `odd_newer` selects which one is the latest.
pub fn cpr_global(even: (u32, u32), odd: (u32, u32), odd_newer: bool) -> Option<(f64, f64)> {
    let s = 131072.0;
    let (lat_e, lon_e) = (even.0 as f64 / s, even.1 as f64 / s);
    let (lat_o, lon_o) = (odd.0 as f64 / s, odd.1 as f64 / s);
    let dlat0 = 360.0 / 60.0;
    let dlat1 = 360.0 / 59.0;
    let j = (59.0 * lat_e - 60.0 * lat_o + 0.5).floor();
    let mut rlat0 = dlat0 * (pmod(j, 60.0) + lat_e);
    let mut rlat1 = dlat1 * (pmod(j, 59.0) + lat_o);
    if rlat0 >= 270.0 { rlat0 -= 360.0; }
    if rlat1 >= 270.0 { rlat1 -= 360.0; }
    if nl(rlat0) != nl(rlat1) {
        return None;
    }
    let (lat, ni, lon_c) = if odd_newer {
        (rlat1, (nl(rlat1) as i64 - 1).max(1) as f64, lon_o)
    } else {
        (rlat0, nl(rlat0).max(1) as f64, lon_e)
    };
    let nlv = nl(lat) as f64;
    let m = (lon_e * (nlv - 1.0) - lon_o * nlv + 0.5).floor();
    let mut lon = (360.0 / ni) * (pmod(m, ni) + lon_c);
    if lon >= 180.0 { lon -= 360.0; }
    Some((lat, lon))
}

/// Local CPR decode relative to a reference position (valid within ~180 NM).
pub fn cpr_local(cpr: (u32, u32), odd: bool, ref_lat: f64, ref_lon: f64) -> (f64, f64) {
    let s = 131072.0;
    let (lat_c, lon_c) = (cpr.0 as f64 / s, cpr.1 as f64 / s);
    let i = if odd { 1.0 } else { 0.0 };
    let dlat = 360.0 / (60.0 - i);
    let j = (ref_lat / dlat).floor() + (0.5 + pmod(ref_lat, dlat) / dlat - lat_c).floor();
    let lat = dlat * (j + lat_c);
    let dlon = 360.0 / (nl(lat) as f64 - i).max(1.0);
    let m = (ref_lon / dlon).floor() + (0.5 + pmod(ref_lon, dlon) / dlon - lon_c).floor();
    let lon = dlon * (m + lon_c);
    (lat, lon)
}

// ---------------------------------------------------------------- encoding (simulator)

fn put_bits(b: &mut [u8], start: usize, len: usize, v: u64) {
    for i in 0..len {
        let bit = start - 1 + i;
        let val = (v >> (len - 1 - i)) & 1;
        if val == 1 {
            b[bit / 8] |= 1 << (7 - bit % 8);
        } else {
            b[bit / 8] &= !(1 << (7 - bit % 8));
        }
    }
}

fn finish(mut b: [u8; 14]) -> [u8; 14] {
    let c = crc24(&b[..11]);
    b[11] = (c >> 16) as u8;
    b[12] = (c >> 8) as u8;
    b[13] = c as u8;
    b
}

fn header(icao: u32, tc: u8) -> [u8; 14] {
    let mut b = [0u8; 14];
    put_bits(&mut b, 1, 5, 17);
    put_bits(&mut b, 6, 3, 5);
    put_bits(&mut b, 9, 24, icao as u64);
    put_bits(&mut b, 33, 5, tc as u64);
    b
}

pub fn encode_ident(icao: u32, callsign: &str) -> [u8; 14] {
    let mut b = header(icao, 4);
    put_bits(&mut b, 38, 3, 3);
    let cs: Vec<u8> = format!("{callsign:<8}").bytes().take(8).collect();
    for (i, ch) in cs.iter().enumerate() {
        let idx = CHARSET.iter().position(|c| c == ch).unwrap_or(32) as u64;
        put_bits(&mut b, 41 + i * 6, 6, idx);
    }
    finish(b)
}

pub fn encode_position(icao: u32, lat: f64, lon: f64, alt_ft: i32, odd: bool) -> [u8; 14] {
    let mut b = header(icao, 11);
    let n = ((alt_ft + 1000) / 25).max(0) as u32;
    let ac = ((n & 0x7F0) << 1) | 0x10 | (n & 0xF);
    put_bits(&mut b, 41, 12, ac as u64);
    put_bits(&mut b, 54, 1, odd as u64);
    let i = if odd { 1.0 } else { 0.0 };
    let s = 131072.0;
    let dlat = 360.0 / (60.0 - i);
    let yz = (s * pmod(lat, dlat) / dlat + 0.5).floor();
    let rlat = dlat * (yz / s + (lat / dlat).floor());
    let dlon = 360.0 / (nl(rlat) as f64 - i).max(1.0);
    let xz = (s * pmod(lon, dlon) / dlon + 0.5).floor();
    put_bits(&mut b, 55, 17, (yz as u64) & 0x1FFFF);
    put_bits(&mut b, 72, 17, (xz as u64) & 0x1FFFF);
    finish(b)
}

pub fn encode_velocity(icao: u32, gs_kt: f32, track_deg: f32, vrate_fpm: i32) -> [u8; 14] {
    let mut b = header(icao, 19);
    put_bits(&mut b, 38, 3, 1);
    let ve = gs_kt * track_deg.to_radians().sin();
    let vn = gs_kt * track_deg.to_radians().cos();
    put_bits(&mut b, 46, 1, (ve < 0.0) as u64);
    put_bits(&mut b, 47, 10, (ve.abs().round() as u64 + 1).min(1023));
    put_bits(&mut b, 57, 1, (vn < 0.0) as u64);
    put_bits(&mut b, 58, 10, (vn.abs().round() as u64 + 1).min(1023));
    put_bits(&mut b, 69, 1, (vrate_fpm < 0) as u64);
    put_bits(&mut b, 70, 9, ((vrate_fpm.abs() / 64) as u64 + 1).min(511));
    finish(b)
}

/// Render a frame as 2 Msps magnitude envelope (preamble + PPM bits).
pub fn modulate(msg: &[u8], amp: f32) -> Vec<f32> {
    let nbits = msg.len() * 8;
    let mut v = vec![0f32; PREAMBLE_SAMPLES + nbits * 2];
    for &k in &[0usize, 2, 7, 9] {
        v[k] = amp;
    }
    for i in 0..nbits {
        let bit = (msg[i / 8] >> (7 - i % 8)) & 1;
        let base = PREAMBLE_SAMPLES + i * 2;
        if bit == 1 { v[base] = amp } else { v[base + 1] = amp }
    }
    v
}

pub fn parse_hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_valid() {
        assert_eq!(residual(&parse_hex("8D4840D6202CC371C32CE0576098")), 0);
    }

    #[test]
    fn ident() {
        match decode(&parse_hex("8D4840D6202CC371C32CE0576098")).unwrap() {
            Msg::Ident { icao, callsign, .. } => {
                assert_eq!(icao, 0x4840D6);
                assert_eq!(callsign, "KLM1023");
            }
            m => panic!("{m:?}"),
        }
    }

    #[test]
    fn position_global() {
        let e = decode(&parse_hex("8D40621D58C382D690C8AC2863A7")).unwrap();
        let o = decode(&parse_hex("8D40621D58C386435CC412692AD6")).unwrap();
        let (Msg::AirbornePos { lat_cpr: la, lon_cpr: lo, alt_ft, odd: false, .. }, Msg::AirbornePos { lat_cpr: la1, lon_cpr: lo1, odd: true, .. }) = (e, o) else { panic!() };
        assert_eq!(alt_ft, Some(38000));
        let (lat, lon) = cpr_global((la, lo), (la1, lo1), false).unwrap();
        assert!((lat - 52.2572).abs() < 1e-3, "{lat}");
        assert!((lon - 3.91937).abs() < 1e-3, "{lon}");
        let (llat, llon) = cpr_local((la, lo), false, 52.258, 3.918);
        assert!((llat - 52.2572).abs() < 1e-3 && (llon - 3.91937).abs() < 1e-3);
    }

    #[test]
    fn velocity() {
        match decode(&parse_hex("8D485020994409940838175B284F")).unwrap() {
            Msg::Velocity { gs_kt, track_deg, vrate_fpm, .. } => {
                assert!((gs_kt - 159.2).abs() < 0.1);
                assert!((track_deg - 182.88).abs() < 0.1);
                assert_eq!(vrate_fpm, -832);
            }
            m => panic!("{m:?}"),
        }
    }

    #[test]
    fn roundtrip_encode_demod() {
        let msgs = [
            encode_ident(0x34_1234, "IBE3456"),
            encode_position(0x34_1234, 40.5, -3.6, 12000, false),
            encode_position(0x34_1234, 40.5, -3.6, 12000, true),
            encode_velocity(0x34_1234, 420.0, 45.0, 1280),
        ];
        let mut mag = vec![0.02f32; 500];
        for m in &msgs {
            mag.extend(modulate(m, 0.8).iter().map(|v| v + 0.02));
            mag.extend(std::iter::repeat(0.02).take(300));
        }
        let mut out = Vec::new();
        demodulate(&mag, &mut out);
        assert_eq!(out.len(), 4);
        let decoded: Vec<Msg> = out.iter().map(|f| decode(&f.bytes).unwrap()).collect();
        assert!(matches!(&decoded[0], Msg::Ident { callsign, .. } if callsign == "IBE3456"));
        let (Msg::AirbornePos { lat_cpr: a, lon_cpr: b, alt_ft, .. }, Msg::AirbornePos { lat_cpr: c, lon_cpr: d, .. }) = (&decoded[1], &decoded[2]) else { panic!() };
        assert_eq!(*alt_ft, Some(12000));
        let (lat, lon) = cpr_global((*a, *b), (*c, *d), true).unwrap();
        assert!((lat - 40.5).abs() < 0.01 && (lon + 3.6).abs() < 0.01, "{lat} {lon}");
        assert!(matches!(decoded[3], Msg::Velocity { gs_kt, .. } if (gs_kt - 420.0).abs() < 2.0));
    }
}
