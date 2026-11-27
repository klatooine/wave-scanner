//! RTL2832U in DVB-T mode, entirely from userspace (no kernel driver, no root).
//!
//! The installed librtlsdr opens the dongle and drives the R820T/R828D tuner (including
//! RTL-SDR Blog V4 input switching). We then reprogram the RTL2832 demodulator from SDR
//! mode back into its DVB-T mode with the register sequence of the Linux `rtl2832` and
//! `dvb_usb_rtl28xxu` drivers (GPL-2.0-or-later), and read the MPEG-TS it outputs on the
//! same bulk endpoint that normally carries I/Q samples.
use anyhow::{anyhow, bail, Result};
use std::ffi::{c_char, c_int, c_void, CString};

type Dev = *mut c_void;
type Handle = *mut c_void;

/// 28.8 MHz crystal (all R820T/R828D sticks incl. RTL-SDR Blog V3/V4)
const XTAL: u64 = 28_800_000;
const IF_HZ: u64 = 4_570_000; // R82xx IF for 8 MHz channels
const BW_MODE_8M: u64 = 64_000_000;
const BW_PARAMS_8M: [u8; 32] = [
    0x09, 0xf6, 0xd2, 0xa7, 0x9a, 0xc9, 0x27, 0x77, 0x06, 0xbf, 0xec, 0xf4, 0x4f, 0x0b, 0xfc, 0x01, 0x63, 0x35, 0x54, 0xa7, 0x16, 0x66, 0x08,
    0xb4, 0x19, 0x6e, 0x19, 0x65, 0x05, 0xc8, 0x19, 0xe0,
];

// (address, msb, lsb) — address = page << 8 | reg
type Field = (u16, u8, u8);
const SOFT_RST: Field = (0x101, 2, 2);
const IIC_REPEAT: Field = (0x101, 3, 3);
const EN_BBIN: Field = (0x1b1, 0, 0);
const PSET_IFFREQ: Field = (0x119, 21, 0);
const RSAMP_RATIO: Field = (0x19f, 27, 2);
const CFREQ_OFF_RATIO: Field = (0x19d, 23, 4);
const FSM_STAGE: Field = (0x351, 6, 3);
const EN_IF_AGC: Field = (0x104, 7, 7);
const EN_RF_AGC: Field = (0x104, 6, 6);
const AAGC_HOLD: Field = (0x104, 5, 5);

/// rtl2832_init() initial values (field addresses from rtl2832.c `registers[]`;
/// generated from the kernel sources, do not hand-edit)
const INIT: &[(Field, u32)] = &[
    ((0x008, 7, 7), 0x1), // AD_EN_REG
    ((0x008, 6, 6), 0x1), // AD_EN_REG1
    ((0x18f, 15, 0), 0x2800), // RSD_BER_FAIL_VAL
    ((0x195, 7, 0), 0x10), // MGD_THD0
    ((0x196, 7, 0), 0x20), // MGD_THD1
    ((0x197, 7, 0), 0x20), // MGD_THD2
    ((0x198, 7, 0), 0x40), // MGD_THD3
    ((0x199, 7, 0), 0x22), // MGD_THD4
    ((0x19a, 7, 0), 0x32), // MGD_THD5
    ((0x19b, 7, 0), 0x37), // MGD_THD6
    ((0x19c, 7, 0), 0x39), // MGD_THD7
    ((0x1a6, 7, 7), 0x0), // EN_BK_TRK
    ((0x161, 4, 4), 0x0), // EN_CACQ_NOTCH
    ((0x009, 6, 0), 0x2a), // AD_AV_REF
    ((0x00a, 2, 0), 0x6), // REG_PI
    ((0x021, 3, 3), 0x0), // PIP_ON
    ((0x17d, 3, 0), 0x8), // CDIV_PH0
    ((0x17d, 7, 4), 0x8), // CDIV_PH1
    ((0x292, 7, 0), 0x4), // SCALE1_B92
    ((0x293, 7, 0), 0xb0), // SCALE1_B93
    ((0x2a7, 7, 0), 0x78), // SCALE1_BA7
    ((0x2a9, 7, 0), 0x28), // SCALE1_BA9
    ((0x2aa, 7, 0), 0x59), // SCALE1_BAA
    ((0x2ab, 7, 0), 0x83), // SCALE1_BAB
    ((0x2ac, 7, 0), 0xd4), // SCALE1_BAC
    ((0x2b0, 7, 0), 0x65), // SCALE1_BB0
    ((0x2b1, 7, 0), 0x43), // SCALE1_BB1
    ((0x164, 3, 1), 0x1), // KB_P1
    ((0x164, 6, 4), 0x4), // KB_P2
    ((0x165, 2, 0), 0x7), // KB_P3
    ((0x2ad, 9, 4), 0xa), // K1_CR_STEP12
    ((0x00d, 7, 7), 0x1), // REG_GPE
    ((0x17c, 4, 4), 0x0), // SERIAL
    ((0x17d, 3, 0), 0x9), // CDIV_PH0
    ((0x17d, 7, 4), 0x9), // CDIV_PH1
    ((0x006, 7, 7), 0x0), // MPEG_IO_OPT_2_2
    ((0x007, 7, 6), 0x0), // MPEG_IO_OPT_1_0
    ((0x16f, 2, 0), 0x4), // TRK_KS_P2
    ((0x170, 5, 3), 0x7), // TRK_KS_I2
    ((0x172, 3, 0), 0x6), // TR_THD_SET2
    ((0x175, 2, 0), 0x5), // TRK_KC_I2
    ((0x176, 7, 6), 0x1), // CR_THD_SET2
];

pub struct Lib {
    _h: *mut c_void,
    open: unsafe extern "C" fn(*mut Dev, u32) -> c_int,
    close: unsafe extern "C" fn(Dev) -> c_int,
    count: unsafe extern "C" fn() -> u32,
    name: unsafe extern "C" fn(u32) -> *const c_char,
    set_freq: unsafe extern "C" fn(Dev, u32) -> c_int,
    set_bw: unsafe extern "C" fn(Dev, u32) -> c_int,
    gain_mode: unsafe extern "C" fn(Dev, c_int) -> c_int,
    set_gain: unsafe extern "C" fn(Dev, c_int) -> c_int,
    tuner_type: unsafe extern "C" fn(Dev) -> c_int,
    bias_tee: Option<unsafe extern "C" fn(Dev, c_int) -> c_int>,
    ctrl: unsafe extern "C" fn(Handle, u8, u8, u16, u16, *mut u8, u16, u32) -> c_int,
    bulk: unsafe extern "C" fn(Handle, u8, *mut u8, c_int, *mut c_int, u32) -> c_int,
    clear_halt: unsafe extern "C" fn(Handle, u8) -> c_int,
    get_device: unsafe extern "C" fn(Handle) -> *mut c_void,
    get_desc: unsafe extern "C" fn(*mut c_void, *mut u8) -> c_int,
}

unsafe impl Send for Lib {}

fn dlopen_any(names: &[&str]) -> Option<*mut c_void> {
    for n in names {
        let c = CString::new(*n).unwrap();
        let h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
        if !h.is_null() {
            return Some(h);
        }
    }
    None
}

unsafe fn sym<T: Copy>(h: *mut c_void, name: &str) -> Option<T> {
    let c = CString::new(name).unwrap();
    let p = libc::dlsym(h, c.as_ptr());
    if p.is_null() { None } else { Some(std::mem::transmute_copy(&p)) }
}

impl Lib {
    pub fn load() -> Result<Self> {
        let h = dlopen_any(&["librtlsdr.so.0", "librtlsdr.so.2", "librtlsdr.so"])
            .ok_or_else(|| anyhow!("librtlsdr not found — install rtl-sdr (it is already needed for the other modes)"))?;
        let u = dlopen_any(&["libusb-1.0.so.0", "libusb-1.0.so"]).ok_or_else(|| anyhow!("libusb-1.0 not found"))?;
        unsafe {
            macro_rules! s {
                ($h:expr, $n:expr) => {
                    sym($h, $n).ok_or_else(|| anyhow!("symbol {} missing", $n))?
                };
            }
            Ok(Self {
                _h: h,
                open: s!(h, "rtlsdr_open"),
                close: s!(h, "rtlsdr_close"),
                count: s!(h, "rtlsdr_get_device_count"),
                name: s!(h, "rtlsdr_get_device_name"),
                set_freq: s!(h, "rtlsdr_set_center_freq"),
                set_bw: s!(h, "rtlsdr_set_tuner_bandwidth"),
                gain_mode: s!(h, "rtlsdr_set_tuner_gain_mode"),
                set_gain: s!(h, "rtlsdr_set_tuner_gain"),
                tuner_type: s!(h, "rtlsdr_get_tuner_type"),
                bias_tee: sym(h, "rtlsdr_set_bias_tee"),
                ctrl: s!(u, "libusb_control_transfer"),
                bulk: s!(u, "libusb_bulk_transfer"),
                clear_halt: s!(u, "libusb_clear_halt"),
                get_device: s!(u, "libusb_get_device"),
                get_desc: s!(u, "libusb_get_device_descriptor"),
            })
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub fsm: u32,
    pub locked: bool,
    /// carrier found, Viterbi running (FSM 10/11)
    pub signal: bool,
    /// 0..1 relative (inverted digital AGC — higher = stronger)
    pub strength: f32,
    pub cnr_db: Option<f32>,
    /// bit errors after Viterbi per ~1e6 bits since last read
    pub ber: Option<u32>,
    pub params: Option<String>,
}

pub struct Tv {
    lib: Lib,
    dev: Dev,
    h: Handle,
    pub tuner: &'static str,
    pub name: String,
    bw_set: bool,
    variant: usize,
}

unsafe impl Send for Tv {}

const TIMEOUT: u32 = 300;

impl Tv {
    pub fn open(index: u32, gain_db: Option<f32>) -> Result<Self> {
        let lib = Lib::load()?;
        let n = unsafe { (lib.count)() };
        if n == 0 {
            bail!("no RTL-SDR found (is it plugged in?)");
        }
        let name = unsafe {
            let p = (lib.name)(index);
            if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().to_string() }
        };
        let mut dev: Dev = std::ptr::null_mut();
        let r = unsafe { (lib.open)(&mut dev, index) };
        if r < 0 || dev.is_null() {
            bail!("rtlsdr_open failed ({r}) — usb_claim_interface error -6 means another program (rtl_tcp?) holds the dongle");
        }
        // struct rtlsdr_dev starts with { libusb_context *ctx; libusb_device_handle *devh; ... }
        // in every librtlsdr fork; verify by reading the USB descriptor through it.
        let h = unsafe { *(dev as *const Handle).add(1) };
        let mut desc = [0u8; 18];
        let ok = !h.is_null() && unsafe { (lib.get_desc)((lib.get_device)(h), desc.as_mut_ptr()) } == 0 && desc[0] == 18 && desc[1] == 1;
        if !ok {
            unsafe { (lib.close)(dev) };
            bail!("unsupported librtlsdr build (cannot reach its USB handle)");
        }
        let vid = u16::from_le_bytes([desc[8], desc[9]]);
        let pid = u16::from_le_bytes([desc[10], desc[11]]);
        let tuner = match unsafe { (lib.tuner_type)(dev) } {
            5 => "R820T/R860",
            6 => "R828D",
            t => {
                unsafe { (lib.close)(dev) };
                bail!("TV mode supports R820T/R828D tuners only (this one is type {t})");
            }
        };
        crate::info!("tv", "opened {name} ({vid:04x}:{pid:04x}), tuner {tuner}");
        let mut tv = Self { lib, dev, h, tuner, name, bw_set: false, variant: 0 };
        tv.init(gain_db)?;
        Ok(tv)
    }

    // ---- raw register access (same wire format as librtlsdr / rtl28xxu) ----
    fn ctrl_out(&self, value: u16, index: u16, data: &[u8]) -> Result<()> {
        let mut d = data.to_vec();
        let r = unsafe { (self.lib.ctrl)(self.h, 0x40, 0, value, index, d.as_mut_ptr(), d.len() as u16, TIMEOUT) };
        if r != data.len() as c_int {
            bail!("USB write 0x{value:04x}/0x{index:04x} failed ({r})");
        }
        Ok(())
    }
    fn ctrl_in(&self, value: u16, index: u16, len: usize) -> Result<Vec<u8>> {
        let mut d = vec![0u8; len];
        let r = unsafe { (self.lib.ctrl)(self.h, 0xc0, 0, value, index, d.as_mut_ptr(), len as u16, TIMEOUT) };
        if r != len as c_int {
            bail!("USB read 0x{value:04x}/0x{index:04x} failed ({r})");
        }
        Ok(d)
    }
    /// USB block (1) / SYS block (2) registers
    fn wr_block(&self, block: u16, addr: u16, data: &[u8]) -> Result<()> {
        self.ctrl_out(addr, (block << 8) | 0x10, data)
    }
    fn rd_block(&self, block: u16, addr: u16) -> Result<u8> {
        Ok(self.ctrl_in(addr, block << 8, 1)?[0])
    }
    fn demod_wr(&self, addr: u16, data: &[u8]) -> Result<()> {
        let page = addr >> 8;
        let reg = addr & 0xff;
        self.ctrl_out((reg << 8) | 0x20, 0x10 | page, data)?;
        // librtlsdr does a dummy read after each demod write to flush it
        let _ = self.ctrl_in((0x01 << 8) | 0x20, 0x0a, 1);
        Ok(())
    }
    fn demod_rd(&self, addr: u16, len: usize) -> Result<Vec<u8>> {
        let page = addr >> 8;
        let reg = addr & 0xff;
        self.ctrl_in((reg << 8) | 0x20, page, len)
    }
    fn rd_field(&self, f: Field) -> Result<u32> {
        let (addr, msb, lsb) = f;
        let len = (msb as usize >> 3) + 1;
        let b = self.demod_rd(addr, len)?;
        let v = b.iter().fold(0u32, |a, x| (a << 8) | *x as u32);
        Ok((v >> lsb) & mask(msb - lsb))
    }
    fn wr_field(&self, f: Field, val: u32) -> Result<()> {
        let (addr, msb, lsb) = f;
        let len = (msb as usize >> 3) + 1;
        let b = self.demod_rd(addr, len)?;
        let cur = b.iter().fold(0u32, |a, x| (a << 8) | *x as u32);
        let m = mask(msb - lsb);
        let new = (cur & !(m << lsb)) | ((val & m) << lsb);
        let out: Vec<u8> = (0..len).map(|i| (new >> ((len - 1 - i) * 8)) as u8).collect();
        self.demod_wr(addr, &out)
    }

    fn init(&mut self, gain_db: Option<f32>) -> Result<()> {
        let l = &self.lib;
        if let Some(bt) = l.bias_tee {
            unsafe { bt(self.dev, 0) };
        }
        unsafe {
            match gain_db {
                None => { (l.gain_mode)(self.dev, 0); }
                Some(g) => { (l.gain_mode)(self.dev, 1); (l.set_gain)(self.dev, (g * 10.0) as c_int); }
            }
        }
        // Reset the demodulator core to power-on defaults (SYS_DEMOD_CTL bit 5 = "not in reset"),
        // which is the state the kernel driver starts from. The tuner is a separate chip and
        // keeps its settings.
        let c = self.rd_block(2, 0x3000)?;
        self.wr_block(2, 0x3000, &[c & !0x20])?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        self.wr_block(2, 0x3000, &[c | 0x20 | 0x80 | 0x48])?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        // In case the reset did not clear everything: undo librtlsdr's SDR mode explicitly
        // (rtl2832_sdr_unset_adc + the extra bits librtlsdr's init_baseband changes)
        self.demod_wr(0x061, &[TS_VARIANTS[0].1])?; // PID filter: chip default (what the kernel runs with)
        self.demod_wr(0x019, &[0x20])?; // leave SDR mode
        self.demod_wr(0x017, &[0x11, 0x10])?;
        self.demod_wr(0x192, &[0x00, 0x0f, 0xff])?; // FSM
        self.demod_wr(0x13e, &[0x40, 0x00])?;
        self.demod_wr(0x115, &[0x06, 0x3f, 0xce, 0xcc])?;
        self.wr_field((0x111, 0, 0), 1)?; // digital AGC on
        self.wr_field(EN_IF_AGC, 1)?;
        self.wr_field(EN_RF_AGC, 1)?;
        self.wr_field(AAGC_HOLD, 0)?;
        // TS from the internal demod, not a slave demod (rtl2832_slave_ts_ctrl(false))
        self.demod_wr(0x0bc, &[0x08])?;
        self.wr_field((0x021, 3, 3), 0)?; // PIP_ON
        self.demod_wr(0x10c, &[0x00, 0x00])?;
        // rtl2832_init
        self.wr_field(SOFT_RST, 0)?;
        for (f, v) in INIT {
            self.wr_field(*f, *v)?;
        }
        for (f, v) in R820T_INIT {
            self.wr_field(*f, *v)?;
        }
        // rtl28xxu_init + power on (USB EP A for TS, demod PLL + ADC)
        let sysctl = self.rd_block(1, 0x2000)?;
        self.wr_block(1, 0x2000, &[sysctl | 0x09])?;
        self.wr_block(1, 0x2158, &[0x00, 0x02, 0x00, 0x00])?;
        self.wr_block(1, 0x2160, &[0x14, 0x00, 0x00, 0x00])?;
        let c1 = self.rd_block(2, 0x300b)?;
        self.wr_block(2, 0x300b, &[c1 & !0x10])?;
        let c = self.rd_block(2, 0x3000)?;
        self.wr_block(2, 0x3000, &[c | 0x80 | 0x20 | 0x48])?;
        self.reset_ep()?;
        Ok(())
    }

    fn reset_ep(&self) -> Result<()> {
        self.wr_block(1, 0x2148, &[0x10, 0x02])?;
        self.wr_block(1, 0x2148, &[0x00, 0x00])?;
        unsafe { (self.lib.clear_halt)(self.h, 0x81) };
        Ok(())
    }

    /// When locked but no TS arrives: apply the next PID-filter setting to try.
    /// Returns a description, or None when all were tried.
    pub fn next_ts_variant(&mut self) -> Option<String> {
        self.variant += 1;
        let (name, v) = *TS_VARIANTS.get(self.variant)?;
        self.demod_wr(0x061, &[v]).ok()?;
        let _ = self.reset_ep();
        Some(format!("PID filter reg 0x061 = 0x{v:02x} ({name})"))
    }

    /// Hex dump of the registers that route the transport stream, for diagnosis.
    pub fn snapshot(&self) -> String {
        let mut out = vec![];
        for a in [0x006u16, 0x007, 0x00d, 0x019, 0x021, 0x061, 0x0b7, 0x0b9, 0x0bc, 0x10c, 0x17b, 0x17c, 0x17d, 0x351] {
            if let Ok(v) = self.demod_rd(a, 1) { out.push(format!("{a:03x}={:02x}", v[0])); }
        }
        for (b, a) in [(2u16, 0x3000u16), (2, 0x300b), (2, 0x3001), (1, 0x2000), (1, 0x2148), (1, 0x2149), (1, 0x2144), (1, 0x2158), (1, 0x2160)] {
            if let Ok(v) = self.rd_block(b, a) { out.push(format!("{}{a:04x}={v:02x}", if b == 2 { "sys" } else { "usb" })); }
        }
        out.join(" ")
    }

    /// Tune to an 8 MHz DVB-T channel centred on `hz` (rtl2832_set_frontend).
    pub fn tune(&mut self, hz: u32) -> Result<()> {
        unsafe {
            if (self.lib.set_freq)(self.dev, hz) != 0 {
                bail!("tuner did not accept {:.1} MHz", hz as f64 / 1e6);
            }
            if !self.bw_set {
                // selects the 8 MHz IF filter and IF = 4.57 MHz, then re-tunes
                if (self.lib.set_bw)(self.dev, 8_000_000) != 0 {
                    bail!("tuner bandwidth 8 MHz failed");
                }
                self.bw_set = true;
            }
        }
        let _ = self.wr_field(IIC_REPEAT, 0);
        // IF
        let pset = ((((IF_HZ % XTAL) << 22) / XTAL) as u32).wrapping_neg() & 0x3f_ffff;
        self.wr_field(EN_BBIN, 0)?;
        self.wr_field(PSET_IFFREQ, pset)?;
        self.wr_field((0x115, 0, 0), 1)?; // spectrum inversion for R82xx
        for (j, b) in BW_PARAMS_8M.iter().enumerate() {
            self.demod_wr(0x11c + j as u16, &[*b])?;
        }
        let rs = ((XTAL * 7) << 22) / BW_MODE_8M;
        self.wr_field(RSAMP_RATIO, (rs & 0x3ff_ffff) as u32)?;
        let co = ((BW_MODE_8M << 20) / (XTAL * 7)) as u32;
        self.wr_field(CFREQ_OFF_RATIO, co.wrapping_neg() & 0xf_ffff)?;
        self.wr_field(SOFT_RST, 1)?;
        self.wr_field(SOFT_RST, 0)?;
        self.reset_ep()?;
        Ok(())
    }

    /// rtl2832_read_status + rtl2832_get_frontend
    pub fn status(&self) -> Result<Status> {
        let fsm = self.rd_field(FSM_STAGE)?;
        let mut st = Status { fsm, locked: fsm == 11, signal: fsm >= 10, ..Default::default() };
        let agc = self.demod_rd(0x305, 1)?[0];
        st.strength = (!agc) as f32 / 255.0;
        if st.signal {
            let p = self.demod_rd(0x33c, 2)?;
            let m = self.demod_rd(0x351, 1)?[0];
            let cons = ((p[0] >> 2) & 3) as usize;
            let hier = ((p[0] >> 4) & 7) as usize;
            if cons < 3 && hier < 4 {
                const C: [[u32; 4]; 3] = [
                    [85387325, 85387325, 85387325, 85387325],
                    [86676178, 86676178, 87167949, 87795660],
                    [87659938, 87659938, 87885178, 88241743],
                ];
                let e = self.demod_rd(0x40c, 2)?;
                let evm = u16::from_be_bytes([e[0], e[1]]);
                if evm > 0 {
                    st.cnr_db = Some(((C[cons][hier] as f64 / 16_777_216.0 - (evm as f64).log10()) * 10.0) as f32);
                }
            }
            let modu = ["QPSK", "16-QAM", "64-QAM", "?"][cons.min(3)];
            let fft = if (m >> 2) & 1 == 1 { "8k" } else { "2k" };
            let gi = ["1/32", "1/16", "1/8", "1/4"][(m & 3) as usize];
            let cr = ["1/2", "2/3", "3/4", "5/6", "7/8", "?", "?", "?"][((p[1] >> 3) & 7) as usize];
            st.params = Some(format!("{modu} · FEC {cr} · {fft} · GI {gi}"));
        }
        if st.locked {
            let b = self.demod_rd(0x34e, 2)?;
            st.ber = Some(u16::from_be_bytes([b[0], b[1]]) as u32);
        }
        Ok(st)
    }

    /// Read transport stream bytes (may return 0 bytes when nothing is locked).
    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        let mut n: c_int = 0;
        let r = unsafe { (self.lib.bulk)(self.h, 0x81, buf.as_mut_ptr(), buf.len() as c_int, &mut n, 300) };
        // -7 = LIBUSB_ERROR_TIMEOUT (partial data is still valid)
        if r != 0 && r != -7 {
            bail!("USB bulk read failed ({r}) — dongle unplugged?");
        }
        Ok(n.max(0) as usize)
    }
}

impl Drop for Tv {
    fn drop(&mut self) {
        let _ = self.wr_block(1, 0x2148, &[0x10, 0x02]);
        unsafe { (self.lib.close)(self.dev) };
        crate::info!("tv", "dongle released");
    }
}

fn mask(bits: u8) -> u32 {
    if bits >= 31 { u32::MAX } else { (1u32 << (bits + 1)) - 1 }
}

/// rtl2832_tuner_init_r820t[]
const R820T_INIT: &[(Field, u32)] = &[
    ((0x112, 7, 0), 0x39), // DAGC_TRG_VAL
    ((0x102, 0, 0), 0x0), // AGC_TARG_VAL_0
    ((0x103, 7, 0), 0x40), // AGC_TARG_VAL_8_1
    ((0x1c7, 5, 1), 0x16), // AAGC_LOOP_GAIN
    ((0x104, 4, 1), 0x8), // LOOP_GAIN2_3_0
    ((0x105, 7, 7), 0x1), // LOOP_GAIN2_4
    ((0x1c8, 4, 0), 0x18), // LOOP_GAIN3
    ((0x106, 5, 0), 0x35), // VTOP1
    ((0x1c9, 5, 0), 0x21), // VTOP2
    ((0x1ca, 5, 0), 0x21), // VTOP3
    ((0x1cb, 7, 0), 0x0), // KRF1
    ((0x107, 7, 0), 0x40), // KRF2
    ((0x1cd, 7, 0), 0x10), // KRF3
    ((0x1ce, 7, 0), 0x10), // KRF4
    ((0x108, 7, 0), 0x80), // IF_AGC_MIN
    ((0x109, 7, 0), 0x7f), // IF_AGC_MAX
    ((0x10a, 7, 0), 0x80), // RF_AGC_MIN
    ((0x10b, 7, 0), 0x7f), // RF_AGC_MAX
    ((0x00e, 1, 1), 0x0), // POLAR_RF_AGC
    ((0x00e, 0, 0), 0x0), // POLAR_IF_AGC
    ((0x011, 15, 0), 0xe9f4), // AD7_SETTING
    ((0x115, 0, 0), 0x1), // SPEC_INV
];

/// PID filter register settings, in the order they are tried (bit 7 / bit 6 meanings differ
/// between the kernel and librtlsdr comments, so we probe).
const TS_VARIANTS: [(&str, u8); 4] = [("chip default", 0xe0), ("kernel 'filter off'", 0x20), ("librtlsdr 'filter off'", 0x60), ("bit 7 only", 0x80)];

/// Spain (and most of Europe) UHF: channel N is centred on 306 + 8·N MHz.
pub fn uhf_hz(ch: u32) -> u32 {
    (306 + 8 * ch) * 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ratios_match_kernel() {
        let pset = ((((IF_HZ % XTAL) << 22) / XTAL) as u32).wrapping_neg() & 0x3f_ffff;
        assert_eq!(pset, 0x40_0000 - 665_554);
        let rs = ((XTAL * 7) << 22) / BW_MODE_8M;
        assert_eq!(rs, 13_212_057);
        assert_eq!(uhf_hz(21), 474_000_000);
        assert_eq!(uhf_hz(48), 690_000_000);
    }
}
