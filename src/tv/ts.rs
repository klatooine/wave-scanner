//! MPEG transport stream demux: just enough PSI/SI (PAT, PMT, SDT, NIT, EIT p/f) to list
//! the channels inside a DVB-T multiplex, plus per-PID stats and program filtering.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub const PKT: usize = 188;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stream {
    pub pid: u16,
    pub stype: u8,
    pub kind: String,
    pub lang: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Event {
    pub name: String,
    pub text: String,
    /// unix seconds (UTC)
    pub start: Option<i64>,
    pub duration_s: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Service {
    pub id: u16,
    pub name: String,
    pub provider: String,
    pub stype: u8,
    /// logical channel number from the NIT (what the TV remote shows)
    pub lcn: Option<u16>,
    pub scrambled: bool,
    pub pmt_pid: Option<u16>,
    pub pcr_pid: Option<u16>,
    pub streams: Vec<Stream>,
    pub now: Option<Event>,
    pub next: Option<Event>,
}

impl Service {
    pub fn type_name(&self) -> &'static str {
        service_type_name(self.stype)
    }
    pub fn is_radio(&self) -> bool {
        matches!(self.stype, 0x02 | 0x07 | 0x0a)
    }
    pub fn is_tv(&self) -> bool {
        matches!(self.stype, 0x01 | 0x11 | 0x16 | 0x19 | 0x1f | 0x20)
    }
    pub fn label(&self) -> String {
        if self.name.is_empty() { format!("service {}", self.id) } else { self.name.clone() }
    }
    /// short codec summary like "H.264 · AAC, AC-3"
    pub fn codecs(&self) -> String {
        let v: Vec<&str> = self.streams.iter().filter(|s| is_video(s.stype)).map(|s| s.kind.as_str()).collect();
        let mut a: Vec<&str> = self.streams.iter().filter(|s| is_audio(s)).map(|s| s.kind.as_str()).collect();
        a.dedup();
        match (v.is_empty(), a.is_empty()) {
            (false, false) => format!("{} · {}", v.join("+"), a.join(", ")),
            (false, true) => v.join("+"),
            (true, false) => a.join(", "),
            _ => String::new(),
        }
    }
    /// PIDs needed to play this service on its own
    pub fn pids(&self) -> Vec<u16> {
        let mut v: Vec<u16> = self.streams.iter().map(|s| s.pid).collect();
        v.extend(self.pmt_pid);
        v.extend(self.pcr_pid.filter(|p| *p != 0x1fff));
        v.sort();
        v.dedup();
        v
    }
}

pub fn service_type_name(t: u8) -> &'static str {
    match t {
        0x01 => "TV (SD)",
        0x02 => "radio",
        0x03 => "teletext",
        0x0a => "radio (AAC)",
        0x0c => "data",
        0x10 => "DVB MHP",
        0x11 => "TV (MPEG-2 HD)",
        0x16 => "TV (H.264 SD)",
        0x19 => "TV (H.264 HD)",
        0x1f => "TV (HEVC)",
        0x20 => "TV (HEVC UHD)",
        _ => "other",
    }
}

fn is_video(t: u8) -> bool {
    matches!(t, 0x01 | 0x02 | 0x10 | 0x1b | 0x24 | 0x42 | 0xea)
}
fn is_audio(s: &Stream) -> bool {
    matches!(s.stype, 0x03 | 0x04 | 0x0f | 0x11 | 0x81) || matches!(s.kind.as_str(), "AC-3" | "E-AC-3" | "AAC" | "DTS")
}

fn stream_kind(stype: u8, desc: &[u8]) -> (String, String) {
    let mut kind = match stype {
        0x01 => "MPEG-1 video",
        0x02 => "MPEG-2",
        0x03 => "MP2",
        0x04 => "MP2",
        0x05 => "private sections",
        0x06 => "private",
        0x0b => "DSM-CC data",
        0x0f => "AAC",
        0x10 => "MPEG-4 video",
        0x11 => "HE-AAC",
        0x1b => "H.264",
        0x24 => "HEVC",
        0x81 => "AC-3",
        _ => "",
    }
    .to_string();
    if kind.is_empty() {
        kind = format!("type 0x{stype:02x}");
    }
    let mut lang = String::new();
    for (tag, d) in descriptors(desc) {
        match tag {
            0x0a if d.len() >= 3 => lang = String::from_utf8_lossy(&d[..3]).to_string(),
            0x6a if stype == 0x06 => kind = "AC-3".into(),
            0x7a if stype == 0x06 => kind = "E-AC-3".into(),
            0x7c if stype == 0x06 => kind = "AAC".into(),
            0x7b if stype == 0x06 => kind = "DTS".into(),
            0x56 if stype == 0x06 => {
                kind = "teletext".into();
                if d.len() >= 3 { lang = String::from_utf8_lossy(&d[..3]).to_string(); }
            }
            0x59 if stype == 0x06 => {
                kind = "subtitles".into();
                if d.len() >= 3 { lang = String::from_utf8_lossy(&d[..3]).to_string(); }
            }
            0x6f if stype == 0x05 => kind = "HbbTV app".into(),
            _ => {}
        }
    }
    (kind, lang)
}

/// iterate (tag, body) over a descriptor loop
fn descriptors(mut b: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        if b.len() < 2 { return None; }
        let tag = b[0];
        let len = (b[1] as usize).min(b.len() - 2);
        let body = &b[2..2 + len];
        b = &b[2 + len..];
        Some((tag, body))
    })
}

/// MPEG-2 CRC-32 (poly 0x04C11DB7, init all ones, no reflection)
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04c1_1db7 } else { crc << 1 };
        }
    }
    crc
}

/// Decode a DVB SI text field (EN 300 468 annex A). Covers the charsets Spanish broadcasters use.
pub fn dvb_text(b: &[u8]) -> String {
    if b.is_empty() { return String::new(); }
    let (b, mode) = match b[0] {
        0x01..=0x0b => (&b[1..], 1),             // ISO 8859-5..15 — treat as Latin-ish
        0x10 if b.len() >= 3 => (&b[3..], 1),      // ISO 8859-n via 3-byte prefix
        0x11 => (&b[1..], 2),                      // UCS-2 BE
        0x15 => (&b[1..], 3),                      // UTF-8
        0x00..=0x1f => (&b[1..], 1),
        _ => (b, 0),                               // default table: ISO 6937
    };
    let mut s = String::new();
    match mode {
        2 => {
            let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            s = String::from_utf16_lossy(&u);
        }
        3 => s = String::from_utf8_lossy(b).to_string(),
        _ => {
            let mut i = 0;
            while i < b.len() {
                let c = b[i];
                i += 1;
                match c {
                    0x8a => s.push(' '),
                    0x80..=0x9f => {}
                    0xc1..=0xcf if mode == 0 && i < b.len() => {
                        let base = b[i] as char;
                        i += 1;
                        s.push(iso6937_combine(c, base));
                    }
                    _ if mode == 0 => s.push(iso6937_single(c)),
                    _ => s.push(c as char),
                }
            }
        }
    }
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
}

fn iso6937_combine(acc: u8, base: char) -> char {
    let table: &[(char, &str)] = match acc {
        0xc1 => &[('a', "à"), ('e', "è"), ('i', "ì"), ('o', "ò"), ('u', "ù"), ('A', "À"), ('E', "È"), ('I', "Ì"), ('O', "Ò"), ('U', "Ù")],
        0xc2 => &[('a', "á"), ('e', "é"), ('i', "í"), ('o', "ó"), ('u', "ú"), ('A', "Á"), ('E', "É"), ('I', "Í"), ('O', "Ó"), ('U', "Ú"), ('y', "ý"), ('c', "ć"), ('n', "ń"), ('s', "ś"), ('z', "ź")],
        0xc3 => &[('a', "â"), ('e', "ê"), ('i', "î"), ('o', "ô"), ('u', "û"), ('A', "Â"), ('E', "Ê"), ('I', "Î"), ('O', "Ô"), ('U', "Û")],
        0xc4 => &[('a', "ã"), ('o', "õ"), ('n', "ñ"), ('A', "Ã"), ('O', "Õ"), ('N', "Ñ")],
        0xc8 => &[('a', "ä"), ('e', "ë"), ('i', "ï"), ('o', "ö"), ('u', "ü"), ('A', "Ä"), ('E', "Ë"), ('I', "Ï"), ('O', "Ö"), ('U', "Ü"), ('y', "ÿ")],
        0xca => &[('a', "å"), ('A', "Å")],
        0xcb => &[('c', "ç"), ('C', "Ç"), ('s', "ş")],
        _ => &[],
    };
    table.iter().find(|(b, _)| *b == base).and_then(|(_, s)| s.chars().next()).unwrap_or(base)
}

fn iso6937_single(c: u8) -> char {
    match c {
        0xa4 => '$',
        0xa6 => '#',
        0xa8 => '¤',
        0xa9 => '‘',
        0xaa => '“',
        0xb4 => '×',
        0xb8 => '÷',
        0xb9 => '’',
        0xba => '”',
        0xe1 => 'Æ',
        0xe9 => 'Ø',
        0xea => 'Œ',
        0xf1 => 'æ',
        0xf9 => 'ø',
        0xfa => 'œ',
        0xfb => 'ß',
        _ => c as char,
    }
}

fn bcd(b: u8) -> u32 {
    ((b >> 4) * 10 + (b & 0x0f)) as u32
}

/// EIT start time: 16-bit MJD + 24-bit BCD hh:mm:ss → unix seconds
fn mjd_time(b: &[u8]) -> Option<i64> {
    if b.len() < 5 || b.iter().all(|x| *x == 0xff) { return None; }
    let mjd = u16::from_be_bytes([b[0], b[1]]) as i64;
    let secs = bcd(b[2]) as i64 * 3600 + bcd(b[3]) as i64 * 60 + bcd(b[4]) as i64;
    Some((mjd - 40587) * 86400 + secs)
}

#[derive(Default)]
struct SecBuf {
    buf: Vec<u8>,
    active: bool,
}

#[derive(Default)]
pub struct PidStat {
    pub packets: u64,
    last_cc: Option<u8>,
}

#[derive(Default)]
pub struct Demux {
    tail: Vec<u8>,
    secs: HashMap<u16, SecBuf>,
    pub pat: BTreeMap<u16, u16>,
    pub tsid: Option<u16>,
    pub onid: Option<u16>,
    pub network: Option<String>,
    pub services: BTreeMap<u16, Service>,
    pub pids: HashMap<u16, PidStat>,
    pub packets: u64,
    pub bytes: u64,
    /// transport_error_indicator set by the demod (uncorrectable RS errors)
    pub tei: u64,
    pub cc_errors: u64,
    pub resyncs: u64,
    pub sdt_seen: bool,
    pub pat_seen: bool,
    lcn: HashMap<u16, u16>,
}

impl Demux {
    /// Feed raw bytes (any alignment). Calls `pkt` with every valid 188-byte packet.
    pub fn feed(&mut self, data: &[u8], mut pkt: impl FnMut(&[u8])) {
        let mut buf = std::mem::take(&mut self.tail);
        buf.extend_from_slice(data);
        let mut i = 0;
        while i + PKT <= buf.len() {
            if buf[i] != 0x47 || (i + 2 * PKT <= buf.len() && buf[i + PKT] != 0x47) {
                // lost sync — slide to the next plausible start
                self.resyncs += 1;
                i += 1;
                while i + PKT <= buf.len() && !(buf[i] == 0x47 && (i + PKT >= buf.len() || buf[i + PKT] == 0x47)) {
                    i += 1;
                }
                continue;
            }
            let p: [u8; PKT] = buf[i..i + PKT].try_into().unwrap();
            self.packet(&p);
            pkt(&p);
            i += PKT;
        }
        self.tail = buf[i..].to_vec();
    }

    fn packet(&mut self, p: &[u8]) {
        self.packets += 1;
        self.bytes += PKT as u64;
        if p[1] & 0x80 != 0 {
            self.tei += 1;
            return;
        }
        let pusi = p[1] & 0x40 != 0;
        let pid = u16::from_be_bytes([p[1] & 0x1f, p[2]]);
        let afc = (p[3] >> 4) & 3;
        let cc = p[3] & 0x0f;
        let st = self.pids.entry(pid).or_default();
        st.packets += 1;
        if pid != 0x1fff && afc & 1 != 0 {
            if let Some(l) = st.last_cc {
                if l != cc && (l + 1) & 0x0f != cc {
                    self.cc_errors += 1;
                }
            }
            st.last_cc = Some(cc);
        }
        if afc & 1 == 0 { return; }
        let mut off = 4;
        if afc & 2 != 0 {
            off += 1 + p[4] as usize;
        }
        if off >= PKT { return; }
        let wanted = matches!(pid, 0x00 | 0x10 | 0x11 | 0x12) || self.pat.values().any(|v| *v == pid);
        if !wanted { return; }
        let payload = &p[off..];
        let sb = self.secs.entry(pid).or_default();
        let mut done: Vec<Vec<u8>> = vec![];
        if pusi {
            let ptr = payload[0] as usize;
            if sb.active && 1 + ptr <= payload.len() {
                sb.buf.extend_from_slice(&payload[1..1 + ptr]);
                take_sections(&mut sb.buf, &mut done);
            }
            sb.buf.clear();
            sb.active = true;
            if 1 + ptr < payload.len() {
                sb.buf.extend_from_slice(&payload[1 + ptr..]);
            }
        } else if sb.active {
            sb.buf.extend_from_slice(payload);
        }
        take_sections(&mut sb.buf, &mut done);
        if sb.buf.len() > 4200 { sb.buf.clear(); sb.active = false; }
        for s in done {
            self.section(pid, &s);
        }
    }

    fn section(&mut self, pid: u16, s: &[u8]) {
        if s.len() < 12 || s[1] & 0x80 == 0 || crc32(s) != 0 {
            return;
        }
        let tid = s[0];
        let ext = u16::from_be_bytes([s[3], s[4]]);
        let body = &s[8..s.len() - 4];
        match (pid, tid) {
            (0x00, 0x00) => {
                self.tsid = Some(ext);
                self.pat_seen = true;
                for e in body.chunks_exact(4) {
                    let prog = u16::from_be_bytes([e[0], e[1]]);
                    let ppid = u16::from_be_bytes([e[2] & 0x1f, e[3]]);
                    if prog != 0 {
                        self.pat.insert(prog, ppid);
                        self.services.entry(prog).or_insert_with(|| Service { id: prog, ..Default::default() }).pmt_pid = Some(ppid);
                    }
                }
            }
            (_, 0x02) => {
                if body.len() < 4 { return; }
                let pcr = u16::from_be_bytes([body[0] & 0x1f, body[1]]);
                let pil = (u16::from_be_bytes([body[2], body[3]]) & 0x0fff) as usize;
                let mut b = body.get(4 + pil..).unwrap_or(&[]);
                let mut streams = vec![];
                while b.len() >= 5 {
                    let stype = b[0];
                    let epid = u16::from_be_bytes([b[1] & 0x1f, b[2]]);
                    let il = ((u16::from_be_bytes([b[3], b[4]]) & 0x0fff) as usize).min(b.len() - 5);
                    let (kind, lang) = stream_kind(stype, &b[5..5 + il]);
                    streams.push(Stream { pid: epid, stype, kind, lang });
                    b = &b[5 + il..];
                }
                let sv = self.services.entry(ext).or_insert_with(|| Service { id: ext, ..Default::default() });
                sv.pmt_pid = Some(pid);
                sv.pcr_pid = Some(pcr);
                sv.streams = streams;
            }
            (0x11, 0x42) => {
                self.sdt_seen = true;
                self.tsid = Some(ext);
                if body.len() < 3 { return; }
                self.onid = Some(u16::from_be_bytes([body[0], body[1]]));
                let mut b = &body[3..];
                while b.len() >= 5 {
                    let sid = u16::from_be_bytes([b[0], b[1]]);
                    let free_ca = b[3] & 0x10 != 0;
                    let dl = ((u16::from_be_bytes([b[3], b[4]]) & 0x0fff) as usize).min(b.len() - 5);
                    let sv = self.services.entry(sid).or_insert_with(|| Service { id: sid, ..Default::default() });
                    sv.scrambled = free_ca;
                    if let Some(l) = self.lcn.get(&sid) { sv.lcn = Some(*l); }
                    for (tag, d) in descriptors(&b[5..5 + dl]) {
                        if tag == 0x48 && d.len() >= 2 {
                            sv.stype = d[0];
                            let pl = (d[1] as usize).min(d.len() - 2);
                            sv.provider = dvb_text(&d[2..2 + pl]);
                            if let Some(&nl) = d.get(2 + pl) {
                                let st = 3 + pl;
                                let nl = (nl as usize).min(d.len().saturating_sub(st));
                                sv.name = dvb_text(&d[st..st + nl]);
                            }
                        }
                    }
                    b = &b[5 + dl..];
                }
            }
            (0x10, 0x40) => {
                if body.len() < 2 { return; }
                let nl = ((u16::from_be_bytes([body[0], body[1]]) & 0x0fff) as usize).min(body.len() - 2);
                for (tag, d) in descriptors(&body[2..2 + nl]) {
                    if tag == 0x40 { self.network = Some(dvb_text(d)); }
                }
                let mut b = &body[2 + nl..];
                if b.len() < 2 { return; }
                b = &b[2..];
                while b.len() >= 6 {
                    let dl = ((u16::from_be_bytes([b[4], b[5]]) & 0x0fff) as usize).min(b.len() - 6);
                    for (tag, d) in descriptors(&b[6..6 + dl]) {
                        if tag == 0x83 {
                            for e in d.chunks_exact(4) {
                                let sid = u16::from_be_bytes([e[0], e[1]]);
                                let lcn = u16::from_be_bytes([e[2], e[3]]) & 0x03ff;
                                self.lcn.insert(sid, lcn);
                                if let Some(sv) = self.services.get_mut(&sid) { sv.lcn = Some(lcn); }
                            }
                        }
                    }
                    b = &b[6 + dl..];
                }
            }
            (0x12, 0x4e) => {
                let secno = s[6];
                if body.len() < 6 { return; }
                let mut b = &body[6..];
                let mut ev = None;
                if b.len() >= 12 {
                    let start = mjd_time(&b[2..7]);
                    let dur = bcd(b[7]) * 3600 + bcd(b[8]) * 60 + bcd(b[9]);
                    let dl = ((u16::from_be_bytes([b[10], b[11]]) & 0x0fff) as usize).min(b.len() - 12);
                    let mut e = Event { start, duration_s: dur, ..Default::default() };
                    for (tag, d) in descriptors(&b[12..12 + dl]) {
                        if tag == 0x4d && d.len() >= 4 {
                            let nl = (d[3] as usize).min(d.len() - 4);
                            e.name = dvb_text(&d[4..4 + nl]);
                            if let Some(&tl) = d.get(4 + nl) {
                                let st = 5 + nl;
                                let tl = (tl as usize).min(d.len().saturating_sub(st));
                                e.text = dvb_text(&d[st..st + tl]);
                            }
                        }
                    }
                    b = &b[12 + dl..];
                    let _ = b;
                    ev = Some(e);
                }
                let sv = self.services.entry(ext).or_insert_with(|| Service { id: ext, ..Default::default() });
                if secno == 0 { sv.now = ev; } else if secno == 1 { sv.next = ev; }
            }
            _ => {}
        }
    }

    /// true once the mux has been identified well enough for a scan result
    pub fn complete(&self) -> bool {
        self.pat_seen && self.sdt_seen && self.pat.keys().all(|p| self.services.get(p).map(|s| !s.streams.is_empty()).unwrap_or(false))
    }

    /// services sorted by channel number then name
    pub fn service_list(&self) -> Vec<Service> {
        let mut v: Vec<Service> = self.services.values().filter(|s| !s.name.is_empty() || s.pmt_pid.is_some()).cloned().collect();
        v.sort_by_key(|s| (s.lcn.unwrap_or(9999), s.id));
        v
    }
}

fn take_sections(buf: &mut Vec<u8>, out: &mut Vec<Vec<u8>>) {
    loop {
        if buf.is_empty() { return; }
        if buf[0] == 0xff {
            buf.clear();
            return;
        }
        if buf.len() < 3 { return; }
        let len = (u16::from_be_bytes([buf[1] & 0x0f, buf[2]]) as usize) + 3;
        if buf.len() < len { return; }
        out.push(buf[..len].to_vec());
        buf.drain(..len);
    }
}

// ---------------------------------------------------------------------------------------
// Writers: single-program PAT for players/recordings, and a section packetizer used by the
// simulator and tests.

/// Build a complete PSI section (adds header, length and CRC).
pub fn build_section(tid: u8, ext: u16, version: u8, secno: u8, last: u8, body: &[u8]) -> Vec<u8> {
    let len = body.len() + 5 + 4;
    let mut s = vec![tid, 0xb0 | ((len >> 8) as u8 & 0x0f), len as u8, (ext >> 8) as u8, ext as u8, 0xc1 | ((version & 0x1f) << 1), secno, last];
    s.extend_from_slice(body);
    let c = crc32(&s);
    s.extend_from_slice(&c.to_be_bytes());
    s
}

/// Split a section into TS packets on `pid`, continuity counter starting at `*cc`.
pub fn packetize(pid: u16, section: &[u8], cc: &mut u8) -> Vec<[u8; PKT]> {
    let mut out = vec![];
    let mut data = vec![0u8]; // pointer field
    data.extend_from_slice(section);
    let mut first = true;
    for chunk in data.chunks(PKT - 4) {
        let mut p = [0xffu8; PKT];
        p[0] = 0x47;
        p[1] = (if first { 0x40 } else { 0 }) | ((pid >> 8) as u8 & 0x1f);
        p[2] = pid as u8;
        p[3] = 0x10 | (*cc & 0x0f);
        *cc = (*cc + 1) & 0x0f;
        p[4..4 + chunk.len()].copy_from_slice(chunk);
        out.push(p);
        first = false;
    }
    out
}

pub fn pat_for(tsid: u16, prog: u16, pmt_pid: u16) -> Vec<u8> {
    let body = [(prog >> 8) as u8, prog as u8, 0xe0 | ((pmt_pid >> 8) as u8 & 0x1f), pmt_pid as u8];
    build_section(0x00, tsid, 0, 0, 0, &body)
}

/// Passes only one program's packets and replaces the PAT, so players / recordings see a
/// single-channel stream.
pub struct ProgramFilter {
    pids: Vec<u16>,
    pat: Vec<[u8; PKT]>,
    cc: u8,
    n: u64,
}

impl ProgramFilter {
    pub fn new(tsid: u16, sv: &Service) -> Self {
        // only this program's PMT + streams: passing the SDT/EIT would advertise the other
        // channels of the mux, and some players then pick an empty program (black screen)
        let pids = sv.pids();
        let mut cc = 0;
        let pat = packetize(0, &pat_for(tsid, sv.id, sv.pmt_pid.unwrap_or(0x100)), &mut cc);
        Self { pids, pat, cc, n: 0 }
    }
    /// returns packets to forward for this input packet
    pub fn push(&mut self, p: &[u8], out: &mut Vec<u8>) {
        let pid = u16::from_be_bytes([p[1] & 0x1f, p[2]]);
        if self.n % 400 == 0 {
            // re-insert our PAT a few times per second
            for mut q in self.pat.clone() {
                q[3] = (q[3] & 0xf0) | self.cc;
                self.cc = (self.cc + 1) & 0x0f;
                out.extend_from_slice(&q);
            }
        }
        self.n += 1;
        if pid != 0 && self.pids.contains(&pid) {
            out.extend_from_slice(p);
        }
    }
}

/// Synthetic multiplex (simulator + tests).
/// A small synthetic multiplex like a Spanish one: PAT, PMT×n, SDT, NIT with LCNs, EIT p/f.
pub fn sample_mux(tsid: u16, services: &[(u16, &str, u8, u16)]) -> Vec<u8> {
    let mut out = vec![];
    let mut ccs: HashMap<u16, u8> = HashMap::new();
    let mut put = |pid: u16, sec: Vec<u8>, out: &mut Vec<u8>| {
        let cc = ccs.entry(pid).or_insert(0);
        for p in packetize(pid, &sec, cc) { out.extend_from_slice(&p); }
    };
    let mut pat = vec![0, 0, 0xe0, 0x10];
    for (i, (sid, ..)) in services.iter().enumerate() {
        let pmt = 0x100 + i as u16 * 0x10;
        pat.extend_from_slice(&[(sid >> 8) as u8, *sid as u8, 0xe0 | (pmt >> 8) as u8, pmt as u8]);
    }
    put(0, build_section(0, tsid, 1, 0, 0, &pat), &mut out);
    for (i, (sid, _, st, _)) in services.iter().enumerate() {
        let pmt = 0x100 + i as u16 * 0x10;
        let v = pmt + 1;
        let a = pmt + 2;
        let mut body = vec![0xe0 | (v >> 8) as u8, v as u8, 0xf0, 0];
        if *st != 2 {
            body.extend_from_slice(&[0x1b, 0xe0 | (v >> 8) as u8, v as u8, 0xf0, 0]);
        }
        body.extend_from_slice(&[0x06, 0xe0 | (a >> 8) as u8, a as u8, 0xf0, 8, 0x0a, 4, b's', b'p', b'a', 0, 0x6a, 0]);
        put(pmt, build_section(2, *sid, 1, 0, 0, &body), &mut out);
    }
    let mut sdt = vec![0x22, 0xd5u8, 0xff];
    for (sid, name, st, _) in services {
        let prov = b"RTVE";
        let mut d = vec![0x48, (3 + prov.len() + name.len()) as u8, *st, prov.len() as u8];
        d.extend_from_slice(prov);
        d.push(name.len() as u8);
        d.extend_from_slice(name.as_bytes());
        sdt.extend_from_slice(&[(sid >> 8) as u8, *sid as u8, 0xfc, 0x80 | ((d.len() >> 8) as u8), d.len() as u8]);
        sdt.extend_from_slice(&d);
    }
    put(0x11, build_section(0x42, tsid, 1, 0, 0, &sdt), &mut out);
    let netname = b"\x05Espa\xf1a";
    let mut nit = vec![0xf0, (2 + netname.len()) as u8, 0x40, netname.len() as u8];
    nit.extend_from_slice(netname);
    let mut lcn = vec![];
    for (sid, _, _, l) in services { lcn.extend_from_slice(&[(sid >> 8) as u8, *sid as u8, 0xfc | (l >> 8) as u8, *l as u8]); }
    let tsd = { let mut t = vec![0x83, lcn.len() as u8]; t.extend_from_slice(&lcn); t };
    let tsl = 6 + tsd.len();
    nit.extend_from_slice(&[0xf0 | (tsl >> 8) as u8, tsl as u8, (tsid >> 8) as u8, tsid as u8, 0x22, 0xd5, 0xf0 | (tsd.len() >> 8) as u8, tsd.len() as u8]);
    nit.extend_from_slice(&tsd);
    put(0x10, build_section(0x40, 0x22d5, 1, 0, 0, &nit), &mut out);
    for (sid, name, ..) in services {
        for sec in 0..2u8 {
            let title = if sec == 0 { format!("Telediario ({name})") } else { "El tiempo".to_string() };
            let mut d = vec![0x4d, 0, b's', b'p', b'a', title.len() as u8];
            d.extend_from_slice(title.as_bytes());
            d.push(0);
            d[1] = (d.len() - 2) as u8;
            let mut body = vec![(tsid >> 8) as u8, tsid as u8, 0x22, 0xd5, 1, 0x4e];
            // MJD 60000 = 2023-02-25, 21:00:00, 0:30:00
            body.extend_from_slice(&[0, sec, 0xea, 0x60, 0x21, 0x00, 0x00, 0x00, 0x30, 0x00, 0x80 | ((d.len() >> 8) as u8), d.len() as u8]);
            body.extend_from_slice(&d);
            put(0x12, build_section(0x4e, *sid, 1, sec, 1, &body), &mut out);
        }
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_known() {
        // PAT from a real capture: tsid 1, program 1 → PMT 0x1000
        let s = pat_for(1, 1, 0x1000);
        assert_eq!(crc32(&s), 0);
        assert_eq!(crc32(b"123456789"), 0x0376_e6e7);
    }

    #[test]
    fn text_decoding() {
        assert_eq!(dvb_text(b"La 1"), "La 1");
        assert_eq!(dvb_text(b"\x05Espa\xf1a"), "España");
        assert_eq!(dvb_text(b"Espa\xc4na"), "España");
        assert_eq!(dvb_text(b"\x86Clan\x87 TVE"), "Clan TVE");
        assert_eq!(dvb_text(b"\x15Teledeporte \xc3\xb1"), "Teledeporte ñ");
    }

    #[test]
    fn demux_sample() {
        let ts = sample_mux(0x0451, &[(0x0201, "La 1 HD", 0x19, 1), (0x0202, "La 2 HD", 0x19, 2), (0x0210, "Radio Nacional", 0x02, 0)]);
        let mut d = Demux::default();
        let mut n = 0;
        // feed in odd chunks, with garbage in front to test resync
        let mut data = vec![0x12, 0x47, 0x00];
        data.extend_from_slice(&ts);
        for c in data.chunks(1000) { d.feed(c, |_| n += 1); }
        assert!(d.complete(), "incomplete: pat {} sdt {}", d.pat_seen, d.sdt_seen);
        assert_eq!(d.tsid, Some(0x0451));
        assert_eq!(d.network.as_deref(), Some("España"));
        let l = d.service_list();
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].name, "Radio Nacional");
        assert_eq!(l[0].lcn, Some(0));
        assert!(l[0].is_radio());
        assert_eq!(l[1].name, "La 1 HD");
        assert_eq!(l[1].provider, "RTVE");
        assert_eq!(l[1].lcn, Some(1));
        assert_eq!(l[1].codecs(), "H.264 · AC-3");
        assert_eq!(l[1].streams[1].lang, "spa");
        assert_eq!(l[1].now.as_ref().unwrap().name, "Telediario (La 1 HD)");
        assert_eq!(l[1].next.as_ref().unwrap().name, "El tiempo");
        assert_eq!(l[1].now.as_ref().unwrap().start, Some(1677358800));
        assert_eq!(l[1].now.as_ref().unwrap().duration_s, 1800);
        assert_eq!(d.cc_errors, 0);
        assert_eq!(n, ts.len() / PKT);
    }

    #[test]
    fn program_filter() {
        let ts = sample_mux(7, &[(1, "A", 0x19, 1), (2, "B", 0x19, 2)]);
        let mut d = Demux::default();
        d.feed(&ts, |_| {});
        let sv = d.services.get(&2).unwrap().clone();
        let mut f = ProgramFilter::new(7, &sv);
        let mut out = vec![];
        for p in ts.chunks_exact(PKT) { f.push(p, &mut out); }
        let mut d2 = Demux::default();
        d2.feed(&out, |_| {});
        assert_eq!(d2.pat.len(), 1);
        assert_eq!(d2.pat.get(&2), sv.pmt_pid.as_ref());
        assert_eq!(d2.services.get(&2).unwrap().streams.len(), 2);
    }
}

#[cfg(test)]
mod real_file {
    use super::*;
    /// run with: TS_IN=/tmp/tvt/mux.ts TS_SID=102 cargo test filter_real_file -- --ignored
    #[test]
    #[ignore]
    fn filter_real_file() {
        let input = std::fs::read(std::env::var("TS_IN").unwrap()).unwrap();
        let sid: u16 = std::env::var("TS_SID").unwrap().parse().unwrap();
        let mut d = Demux::default();
        let mut f: Option<ProgramFilter> = None;
        let mut out = vec![];
        for chunk in input.chunks(65536) {
            let mut pk: Vec<[u8; PKT]> = vec![];
            d.feed(chunk, |p| pk.push(p.try_into().unwrap()));
            if f.is_none() {
                if let Some(sv) = d.services.get(&sid).filter(|s| !s.streams.is_empty()) {
                    f = Some(ProgramFilter::new(d.tsid.unwrap_or(1), sv));
                }
            }
            if let Some(f) = f.as_mut() { for p in &pk { f.push(p, &mut out); } }
        }
        std::fs::write(std::env::var("TS_OUT").unwrap_or("/tmp/tvt/out.ts".into()), &out).unwrap();
        eprintln!("services {:?}", d.service_list().iter().map(|s| (s.id, s.label(), s.pids())).collect::<Vec<_>>());
    }
}
