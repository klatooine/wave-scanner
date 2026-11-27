//! RDS (Radio Data System) decoder for FM broadcast: 57 kHz BPSK, 1187.5 bit/s biphase,
//! differential coding, 26-bit blocks with offset words. Gives the station name (PS),
//! RadioText, programme type, PI code and clock time. Input: FM-demodulated MPX samples.
use super::Decim;
use num_complex::Complex32;
use std::f32::consts::TAU;

pub const PTY_NAMES: [&str; 32] = [
    "None", "News", "Current affairs", "Information", "Sport", "Education", "Drama", "Culture",
    "Science", "Varied", "Pop music", "Rock music", "Easy listening", "Light classical",
    "Serious classical", "Other music", "Weather", "Finance", "Children's", "Social affairs",
    "Religion", "Phone-in", "Travel", "Leisure", "Jazz", "Country", "National music", "Oldies",
    "Folk", "Documentary", "Alarm test", "Alarm",
];

#[derive(Clone, Debug, Default)]
pub struct RdsInfo {
    pub pi: Option<u16>,
    /// Programme Service name (8 chars) — `None` until all 4 segments were received
    pub ps: Option<String>,
    pub ps_partial: String,
    pub radiotext: Option<String>,
    pub pty: Option<u8>,
    pub tp: bool,
    pub ta: bool,
    pub clock: Option<String>,
    pub groups: u64,
    pub block_errors: u64,
    pub synced: bool,
}

impl RdsInfo {
    pub fn pty_name(&self) -> &'static str {
        self.pty.map(|p| PTY_NAMES[p as usize & 31]).unwrap_or("—")
    }
    /// Best human label for the station.
    pub fn label(&self) -> Option<String> {
        self.ps.clone().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
}

const POLY: u32 = 0x5B9; // x^10+x^8+x^7+x^5+x^4+x^3+1
const OFFSETS: [(u32, u8); 5] = [(0x0FC, 0), (0x198, 1), (0x168, 2), (0x350, 2), (0x1B4, 3)];

fn crc10(info: u32) -> u32 {
    let mut reg = info << 10;
    for i in (10..26).rev() {
        if reg & (1 << i) != 0 {
            reg ^= POLY << (i - 10);
        }
    }
    reg & 0x3FF
}

/// Returns block index (0=A,1=B,2=C/C',3=D) if the 26-bit word is valid.
fn block_type(word: u32) -> Option<u8> {
    let off = (word & 0x3FF) ^ crc10(word >> 10);
    OFFSETS.iter().find(|o| o.0 == off).map(|o| o.1)
}

pub fn checkword(info: u16, block: u8, c_prime: bool) -> u32 {
    let off = match (block, c_prime) { (0, _) => 0x0FC, (1, _) => 0x198, (2, false) => 0x168, (2, true) => 0x350, _ => 0x1B4 };
    ((info as u32) << 10) | (crc10(info as u32) ^ off)
}

fn rds_char(b: u8) -> char {
    match b {
        0x20..=0x7E => b as char,
        0x80 => 'á', 0x81 => 'à', 0x82 => 'é', 0x83 => 'è', 0x84 => 'í', 0x85 => 'ì', 0x86 => 'ó',
        0x87 => 'ò', 0x88 => 'ú', 0x89 => 'ù', 0x8A => 'Ñ', 0x8B => 'Ç', 0x8E => '¡', 0x90 => 'â',
        0x91 => 'ä', 0x92 => 'ê', 0x93 => 'ë', 0x94 => 'î', 0x95 => 'ï', 0x96 => 'ô', 0x97 => 'ö',
        0x98 => 'û', 0x99 => 'ü', 0x9A => 'ñ', 0x9B => 'ç', 0xC0 => 'Á', 0xC1 => 'À', 0xC2 => 'É',
        0xC3 => 'È', 0xC4 => 'Í', 0xC5 => 'Ì', 0xC6 => 'Ó', 0xC7 => 'Ò', 0xC8 => 'Ú', 0xC9 => 'Ù',
        0xB9 => '¿', 0x0D | 0x0A => ' ',
        _ => '?',
    }
}

pub struct RdsDecoder {
    // downconversion
    nco: Complex32,
    nco_step: Complex32,
    lp: Decim,
    sps: f32,
    // carrier (Costas) + timing (Gardner) at the decimated rate
    phase: f32,
    freq: f32,
    buf: Vec<f32>,
    mu: f32,
    prev_sym: f32,
    // biphase pairing
    last_sym: f32,
    sym_idx: u64,
    pair_acc: [f32; 2],
    // bits
    last_bit: u8,
    shift: u32,
    nbits: u32,
    // blocks
    synced: bool,
    expect: u8,
    bits_in_block: u32,
    blocks: [Option<u16>; 4],
    bad_run: u32,
    // state
    ps: [u8; 8],
    ps_seen: u8,
    rt: [u8; 64],
    rt_seen: u16,
    rt_ab: Option<bool>,
    pub info: RdsInfo,
    // stereo pilot detector (Goertzel-ish)
    pilot_acc: f32,
    total_acc: f32,
    pilot_ph: Complex32,
    pilot_step: Complex32,
    pilot_iq: Complex32,
    pub stereo: bool,
    count: u32,
}

impl RdsDecoder {
    pub fn new(fs: f32) -> Self {
        let decim = ((fs / 24_000.0).round() as usize).max(1);
        let fs2 = fs / decim as f32;
        Self {
            nco: Complex32::new(1.0, 0.0),
            nco_step: Complex32::from_polar(1.0, -TAU * 57_000.0 / fs),
            lp: Decim::new(decim, 2_600.0 / fs, ((fs / 1000.0) as usize) | 1),
            sps: fs2 / 2375.0,
            phase: 0.0, freq: 0.0,
            buf: Vec::new(), mu: 0.0, prev_sym: 0.0,
            last_sym: 0.0, sym_idx: 0, pair_acc: [0.0; 2],
            last_bit: 0, shift: 0, nbits: 0,
            synced: false, expect: 0, bits_in_block: 0, blocks: [None; 4], bad_run: 0,
            ps: [b' '; 8], ps_seen: 0, rt: [b' '; 64], rt_seen: 0, rt_ab: None,
            info: RdsInfo::default(),
            pilot_acc: 0.0, total_acc: 0.0,
            pilot_ph: Complex32::new(1.0, 0.0),
            pilot_step: Complex32::from_polar(1.0, -TAU * 19_000.0 / fs),
            pilot_iq: Complex32::default(),
            stereo: false,
            count: 0,
        }
    }

    pub fn process(&mut self, mpx: &[f32]) {
        // mix 57 kHz to baseband + 19 kHz pilot detection
        let mut bb: Vec<Complex32> = Vec::with_capacity(mpx.len());
        for (k, &x) in mpx.iter().enumerate() {
            bb.push(self.nco * x);
            self.nco *= self.nco_step;
            self.pilot_iq += self.pilot_ph * x;
            self.pilot_ph *= self.pilot_step;
            self.total_acc += x * x;
            self.count += 1;
            if k % 4096 == 0 {
                self.nco /= self.nco.norm();
                self.pilot_ph /= self.pilot_ph.norm();
            }
            if self.count >= 8192 {
                // pilot amplitude (≈10% of deviation) relative to total MPX power
                let n = self.count as f32;
                let p = (self.pilot_iq.norm() / n * 2.0).powi(2) / 2.0;
                let tot = self.total_acc / n;
                self.pilot_acc = self.pilot_acc * 0.8 + 0.2 * (p / tot.max(1e-12));
                self.stereo = self.pilot_acc > 0.003;
                self.pilot_iq = Complex32::default();
                self.total_acc = 0.0;
                self.count = 0;
            }
        }
        let mut lo = Vec::new();
        self.lp.process(&bb, &mut lo);
        // carrier derotation + symbol timing (Gardner) on the real (in-phase) rail
        for z in lo {
            let v = z * Complex32::from_polar(1.0, -self.phase);
            self.buf.push(v.re);
            // Costas error on every sample (BPSK)
            let err = (v.re.signum() * v.im) / (v.norm() + 1e-9);
            self.freq += 1e-5 * err;
            self.freq = self.freq.clamp(-0.05, 0.05);
            self.phase += self.freq + 0.01 * err;
            if self.phase > TAU { self.phase -= TAU } else if self.phase < 0.0 { self.phase += TAU }
        }
        let sps = self.sps;
        let mut pos = self.mu + sps;
        while (pos + 1.0) < self.buf.len() as f32 {
            let at = |p: f32| -> f32 {
                let i = p.floor() as usize;
                let f = p - i as f32;
                self.buf[i] * (1.0 - f) + self.buf[(i + 1).min(self.buf.len() - 1)] * f
            };
            let cur = at(pos);
            let mid = at((pos - sps / 2.0).max(0.0));
            let norm = (cur.abs() + self.prev_sym.abs()).max(1e-9);
            let te = (cur - self.prev_sym) * mid / (norm * norm * 0.25);
            self.prev_sym = cur;
            self.symbol(cur);
            pos += sps - 0.08 * te.clamp(-1.0, 1.0);
        }
        let used = ((pos - sps).floor().max(0.0) as usize).min(self.buf.len());
        self.mu = pos - sps - used as f32;
        self.buf.drain(..used);
    }

    fn symbol(&mut self, s: f32) {
        // biphase: a data bit is a pair of opposite symbols. Track which pairing works.
        let d = (self.last_sym - s).abs();
        let k = (self.sym_idx & 1) as usize;
        self.pair_acc[k] = self.pair_acc[k] * 0.99 + d;
        let align = if self.pair_acc[0] > self.pair_acc[1] { 0 } else { 1 };
        if k == align {
            let bit = (self.last_sym > s) as u8;
            let data = bit ^ self.last_bit; // differential decoding
            self.last_bit = bit;
            self.bit(data);
        }
        self.last_sym = s;
        self.sym_idx += 1;
    }

    fn bit(&mut self, b: u8) {
        self.shift = ((self.shift << 1) | b as u32) & 0x3FF_FFFF;
        self.nbits += 1;
        if !self.synced {
            if self.nbits >= 26 {
                if let Some(t) = block_type(self.shift) {
                    self.synced = true;
                    self.expect = (t + 1) % 4;
                    self.bits_in_block = 0;
                    self.blocks = [None; 4];
                    self.blocks[t as usize] = Some((self.shift >> 10) as u16);
                    self.bad_run = 0;
                }
            }
            return;
        }
        self.bits_in_block += 1;
        if self.bits_in_block < 26 {
            return;
        }
        self.bits_in_block = 0;
        let t = block_type(self.shift);
        let want = self.expect;
        if t == Some(want) {
            self.blocks[want as usize] = Some((self.shift >> 10) as u16);
            self.bad_run = 0;
        } else {
            self.blocks[want as usize] = None;
            self.info.block_errors += 1;
            self.bad_run += 1;
            if self.bad_run > 12 {
                self.synced = false;
                self.info.synced = false;
                return;
            }
        }
        if want == 3 {
            let blocks = self.blocks;
            self.group(blocks);
            self.blocks = [None; 4];
        }
        self.expect = (want + 1) % 4;
        self.info.synced = true;
    }

    fn group(&mut self, b: [Option<u16>; 4]) {
        if let Some(a) = b[0] {
            self.info.pi = Some(a);
        }
        let Some(bb) = b[1] else { return };
        self.info.groups += 1;
        let gtype = bb >> 12;
        let version_b = (bb >> 11) & 1 == 1;
        self.info.tp = (bb >> 10) & 1 == 1;
        self.info.pty = Some(((bb >> 5) & 0x1F) as u8);
        match (gtype, version_b) {
            (0, _) => {
                self.info.ta = (bb >> 4) & 1 == 1;
                if let Some(d) = b[3] {
                    let seg = (bb & 3) as usize;
                    self.ps[seg * 2] = (d >> 8) as u8;
                    self.ps[seg * 2 + 1] = (d & 0xFF) as u8;
                    self.ps_seen |= 1 << seg;
                    self.info.ps_partial = self.ps.iter().map(|c| rds_char(*c)).collect();
                    if self.ps_seen == 0xF {
                        self.info.ps = Some(self.info.ps_partial.clone());
                    }
                }
            }
            (2, _) => {
                let ab = (bb >> 4) & 1 == 1;
                if self.rt_ab.is_some() && self.rt_ab != Some(ab) {
                    self.rt = [b' '; 64];
                    self.rt_seen = 0;
                }
                self.rt_ab = Some(ab);
                let seg = (bb & 0xF) as usize;
                let mut put = |i: usize, v: u16| {
                    if i + 1 < 64 {
                        self.rt[i] = (v >> 8) as u8;
                        self.rt[i + 1] = (v & 0xFF) as u8;
                    }
                };
                if !version_b {
                    if let (Some(c), Some(d)) = (b[2], b[3]) {
                        put(seg * 4, c);
                        put(seg * 4 + 2, d);
                        self.rt_seen |= 1 << seg;
                    }
                } else if let Some(d) = b[3] {
                    put(seg * 2, d);
                    self.rt_seen |= 1 << seg;
                }
                let end = self.rt.iter().position(|c| *c == 0x0D).unwrap_or(64);
                let txt: String = self.rt[..end].iter().map(|c| rds_char(*c)).collect();
                let txt = txt.split_whitespace().collect::<Vec<_>>().join(" ");
                if self.rt_seen.count_ones() >= 2 && !txt.is_empty() {
                    self.info.radiotext = Some(txt);
                }
            }
            (4, false) => {
                if let (Some(c), Some(d)) = (b[2], b[3]) {
                    let mjd = (((bb & 3) as u32) << 15) | ((c >> 1) as u32);
                    let hour = (((c & 1) as u32) << 4) | ((d >> 12) as u32);
                    let minute = ((d >> 6) & 0x3F) as u32;
                    let off_half = (d & 0x1F) as i32 * if d & 0x20 != 0 { -1 } else { 1 };
                    if hour < 24 && minute < 60 && mjd > 50_000 {
                        let mins = (hour * 60 + minute) as i32 + off_half * 30;
                        let mins = mins.rem_euclid(1440);
                        // MJD → date
                        let date = chrono::NaiveDate::from_ymd_opt(1858, 11, 17).and_then(|d0| d0.checked_add_days(chrono::Days::new(mjd as u64)));
                        self.info.clock = Some(format!(
                            "{} {:02}:{:02} (UTC{:+})",
                            date.map(|d| d.to_string()).unwrap_or_default(), mins / 60, mins % 60, off_half as f32 / 2.0
                        ));
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Build RDS groups → MPX (19k pilot + 57k DSB biphase) at `fs`.
    pub fn synth_mpx(fs: f32, secs: f32, pi: u16, ps: &str, rt: &str) -> Vec<f32> {
        let ps: Vec<u8> = format!("{ps:<8}").bytes().take(8).collect();
        let rtb: Vec<u8> = format!("{rt}\r").bytes().collect();
        let mut groups: Vec<[u16; 4]> = vec![];
        for rep in 0..40 {
            for seg in 0..4u16 {
                let b = (0 << 12) | (10 << 5) | seg; // 0A, PTY=10 pop
                let c = 0xE0CD;
                let d = ((ps[seg as usize * 2] as u16) << 8) | ps[seg as usize * 2 + 1] as u16;
                groups.push([pi, b, c, d]);
            }
            let seg = (rep % ((rtb.len() + 3) / 4)) as u16;
            let ch = |i: usize| *rtb.get(i).unwrap_or(&b' ') as u16;
            let i = seg as usize * 4;
            groups.push([pi, (2 << 12) | (10 << 5) | seg, (ch(i) << 8) | ch(i + 1), (ch(i + 2) << 8) | ch(i + 3)]);
        }
        let mut bits = vec![];
        for g in &groups {
            for (k, w) in g.iter().enumerate() {
                let cw = checkword(*w, k as u8, false);
                for i in (0..26).rev() { bits.push(((cw >> i) & 1) as u8); }
            }
        }
        // differential encode
        let mut e = 0u8;
        let enc: Vec<u8> = bits.iter().map(|b| { e ^= b; e }).collect();
        let tb = 1.0 / 1187.5;
        let n = (fs * secs) as usize;
        (0..n).map(|i| {
            let t = i as f32 / fs;
            let k = (t / tb) as usize;
            let bit = enc[k % enc.len()];
            let ph = (t - k as f32 * tb) / tb;
            let shape = (TAU * ph).sin() * if bit == 1 { 1.0 } else { -1.0 };
            let rds = 0.05 * shape * (TAU * 57_000.0 * t + 0.6).cos();
            let pilot = 0.09 * (TAU * 19_000.0 * t).cos();
            let audio = 0.3 * (TAU * 1000.0 * t).sin();
            rds + pilot + audio
        }).collect()
    }

    #[test]
    fn crc_offsets() {
        let w = checkword(0xE123, 0, false);
        assert_eq!(block_type(w), Some(0));
        assert_eq!(block_type(checkword(0x1234, 3, false)), Some(3));
        assert_eq!(block_type(w ^ 0x10), None);
    }

    #[test]
    fn decodes_ps_and_rt() {
        for fs in [288_000.0f32, 256_000.0] {
            let mpx = synth_mpx(fs, 6.0, 0xE2A1, "WAVE FM", "Hola desde wave-scanner");
            let mut d = RdsDecoder::new(fs);
            for c in mpx.chunks(14_400) { d.process(c); }
            assert_eq!(d.info.pi, Some(0xE2A1), "fs {fs}: {:?}", d.info);
            assert_eq!(d.info.ps.as_deref(), Some("WAVE FM "), "fs {fs}");
            assert_eq!(d.info.pty, Some(10));
            assert!(d.info.radiotext.as_deref().unwrap_or("").starts_with("Hola desde"), "{:?}", d.info.radiotext);
            assert!(d.stereo, "pilot not detected");
        }
    }
}
