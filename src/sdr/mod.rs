//! IQ sample sources. Real hardware goes through `rtl_tcp` (which lets us retune live
//! without reopening the dongle); `sim` is a synthetic RF world for testing without hardware.
pub mod capture;
pub mod rtltcp;
pub mod sim;

use crate::config::Config;
use anyhow::Result;
use num_complex::Complex32;

pub trait IqSource: Send {
    /// Fill `out` with exactly `n` new complex samples (blocking).
    fn read(&mut self, out: &mut Vec<Complex32>, n: usize) -> Result<()>;
    fn set_center(&mut self, hz: u32) -> Result<()>;
    fn set_gain(&mut self, gain_db: Option<f32>) -> Result<()>;
    fn center(&self) -> u32;
    fn sample_rate(&self) -> u32;
    fn describe(&self) -> String;
}

/// Open the configured source (simulator or rtl_tcp).
pub fn open(cfg: &Config, center_hz: u32, sample_rate: u32) -> Result<Box<dyn IqSource>> {
    if cfg.simulate {
        Ok(Box::new(sim::SimSource::new(center_hz, sample_rate, cfg)))
    } else {
        Ok(Box::new(rtltcp::RtlTcp::open(cfg, center_hz, sample_rate)?))
    }
}

/// Lookup table converting unsigned 8-bit IQ to floats in [-1, 1].
pub fn u8_lut() -> &'static [f32; 256] {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0f32; 256];
        for (i, v) in t.iter_mut().enumerate() {
            *v = (i as f32 - 127.4) / 128.0;
        }
        t
    })
}

/// Find a binary on PATH (used for the optional external tools).
pub fn which(bin: &str) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(bin);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(bin))
            .find(|c| c.is_file())
    })
}

/// Make a spawned helper (rtl_tcp, rtl_433) die if wave-scanner dies, so it can never be left
/// holding the dongle.
pub fn die_with_parent(cmd: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
}
