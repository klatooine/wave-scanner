//! rtl_tcp client. Spawns `rtl_tcp` locally (default) or connects to a remote server.
//! Protocol: server sends a 12-byte header ("RTL0", tuner type, gain count), then a raw
//! stream of interleaved u8 I/Q. Commands are 5 bytes: opcode + big-endian u32.
use super::{u8_lut, IqSource};
use crate::config::Config;
use anyhow::{anyhow, bail, Context, Result};
use num_complex::Complex32;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SRC: &str = "rtl_tcp";

pub struct RtlTcp {
    stream: TcpStream,
    child: Option<Child>,
    center: u32,
    rate: u32,
    buf: Vec<u8>,
    tuner: String,
}

fn tuner_name(t: u32) -> &'static str {
    match t {
        1 => "E4000",
        2 => "FC0012",
        3 => "FC0013",
        4 => "FC2580",
        5 => "R820T/R820T2/R860",
        6 => "R828D",
        _ => "unknown",
    }
}

impl RtlTcp {
    pub fn open(cfg: &Config, center: u32, rate: u32) -> Result<Self> {
        let mut child = None;
        let tail = crate::diag::Tail::default();
        if cfg.spawn_rtl_tcp {
            let bin = super::which(&cfg.rtl_tcp_bin).ok_or_else(|| {
                anyhow!("`{}` not found in PATH — install rtl-sdr (Arch: `sudo pacman -S rtl-sdr`) or enable SIMULATE in settings", cfg.rtl_tcp_bin)
            })?;
            let mut cmd = Command::new(bin);
            cmd.arg("-a").arg(&cfg.rtl_tcp_host)
                .arg("-p").arg(cfg.rtl_tcp_port.to_string())
                .arg("-d").arg(cfg.device_index.to_string())
                .arg("-s").arg(rate.to_string())
                .arg("-f").arg(center.to_string());
            if let Some(g) = cfg.gain_db {
                cmd.arg("-g").arg(format!("{g:.1}"));
            }
            if cfg.ppm != 0 {
                cmd.arg("-P").arg(cfg.ppm.to_string());
            }
            if cfg.bias_tee {
                cmd.arg("-T");
            }
            cmd.stdout(Stdio::null()).stderr(Stdio::piped());
            // a stale rtl_tcp from an earlier crashed run would hold both the port and the dongle
            kill_stale(cfg);
            crate::sdr::die_with_parent(&mut cmd);
            crate::info!(SRC, "spawning {:?}", cmd);
            let mut c = cmd.spawn().context("failed to spawn rtl_tcp")?;
            let t = tail.clone();
            if let Some(err) = c.stderr.take() {
                std::thread::spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        let l = line.trim();
                        if l.is_empty() { continue; }
                        t.push(l);
                        let lvl = if l.contains("No supported devices") || l.contains("Failed") || l.contains("usb_claim") {
                            crate::log::Level::Error
                        } else {
                            crate::log::Level::Debug
                        };
                        crate::log::log(lvl, SRC, l.to_string());
                    }
                });
            }
            child = Some(c);
        }
        // Wait for the server to come up.
        let addr = format!("{}:{}", cfg.rtl_tcp_host, cfg.rtl_tcp_port);
        let t0 = Instant::now();
        let stream = loop {
            match TcpStream::connect(&addr) {
                Ok(s) => break s,
                Err(e) => {
                    if let Some(c) = child.as_mut() {
                        if let Ok(Some(status)) = c.try_wait() {
                            std::thread::sleep(Duration::from_millis(150)); // let stderr drain
                            bail!("{}", crate::diag::failure("rtl_tcp", &status.to_string(), &tail));
                        }
                    }
                    if t0.elapsed() > Duration::from_secs(6) {
                        if let Some(mut c) = child { let _ = c.kill(); let _ = c.wait(); }
                        bail!("could not connect to rtl_tcp at {addr}: {e}\n{}", crate::diag::failure("rtl_tcp", "still running, no connection", &tail));
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
        };
        stream.set_nodelay(true).ok();
        stream.set_read_timeout(Some(Duration::from_millis(1500))).ok();
        let mut s = Self { stream, child, center, rate, buf: Vec::new(), tuner: String::new() };
        let mut hdr = [0u8; 12];
        s.stream.read_exact(&mut hdr).context("rtl_tcp header")?;
        if &hdr[0..4] != b"RTL0" {
            bail!("unexpected rtl_tcp header");
        }
        let tuner = u32::from_be_bytes(hdr[4..8].try_into().unwrap());
        let ngains = u32::from_be_bytes(hdr[8..12].try_into().unwrap());
        s.tuner = tuner_name(tuner).to_string();
        crate::okay!(SRC, "connected: tuner {} ({} gain steps)", s.tuner, ngains);
        // Always (re)send settings — needed when connecting to an existing server.
        s.cmd(0x02, rate)?;
        s.cmd(0x01, center)?;
        if cfg.ppm != 0 {
            s.cmd(0x05, cfg.ppm as u32)?;
        }
        s.set_gain(cfg.gain_db)?;
        if cfg.bias_tee {
            s.cmd(0x0e, 1)?;
        }
        Ok(s)
    }

    fn cmd(&mut self, op: u8, val: u32) -> Result<()> {
        let mut b = [0u8; 5];
        b[0] = op;
        b[1..].copy_from_slice(&val.to_be_bytes());
        self.stream.write_all(&b)?;
        Ok(())
    }
}

/// A leftover rtl_tcp (from a crashed/killed earlier run) keeps both the port and the dongle.
/// Ask it to quit, then force it.
pub fn kill_stale(cfg: &Config) {
    let addr: std::net::SocketAddr = format!("{}:{}", cfg.rtl_tcp_host, cfg.rtl_tcp_port).parse().unwrap_or_else(|_| "127.0.0.1:12345".parse().unwrap());
    let busy = || TcpStream::connect_timeout(&addr, Duration::from_millis(150)).is_ok();
    if !busy() { return; }
    crate::warn!(SRC, "port {} is held by a leftover rtl_tcp — stopping it", cfg.rtl_tcp_port);
    let pat = format!("rtl_tcp .*-p {}", cfg.rtl_tcp_port);
    let _ = Command::new("pkill").arg("-TERM").arg("-f").arg(&pat).status();
    let t0 = Instant::now();
    while busy() && t0.elapsed() < Duration::from_secs(2) { std::thread::sleep(Duration::from_millis(100)); }
    if busy() || Command::new("pgrep").arg("-f").arg(&pat).output().map(|o| !o.stdout.is_empty()).unwrap_or(false) {
        crate::warn!(SRC, "leftover rtl_tcp ignored SIGTERM — killing it");
        let _ = Command::new("pkill").arg("-KILL").arg("-f").arg(&pat).status();
        std::thread::sleep(Duration::from_millis(700));
    }
    // give the kernel a moment to release the USB interface
    std::thread::sleep(Duration::from_millis(300));
}

impl IqSource for RtlTcp {
    fn read(&mut self, out: &mut Vec<Complex32>, n: usize) -> Result<()> {
        self.buf.resize(n * 2, 0);
        self.stream.read_exact(&mut self.buf).context("rtl_tcp stream")?;
        let lut = u8_lut();
        out.clear();
        out.extend(self.buf.chunks_exact(2).map(|p| Complex32::new(lut[p[0] as usize], lut[p[1] as usize])));
        Ok(())
    }
    fn set_center(&mut self, hz: u32) -> Result<()> {
        self.center = hz;
        self.cmd(0x01, hz)
    }
    fn set_gain(&mut self, gain_db: Option<f32>) -> Result<()> {
        match gain_db {
            None => {
                self.cmd(0x03, 0)?;
                self.cmd(0x08, 1)?;
            }
            Some(g) => {
                self.cmd(0x03, 1)?;
                self.cmd(0x08, 0)?;
                self.cmd(0x04, (g * 10.0).round() as u32)?;
            }
        }
        Ok(())
    }
    fn center(&self) -> u32 { self.center }
    fn sample_rate(&self) -> u32 { self.rate }
    fn describe(&self) -> String { format!("RTL-SDR {} via rtl_tcp", self.tuner) }
}

impl Drop for RtlTcp {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
            crate::info!(SRC, "rtl_tcp stopped, dongle released");
        }
    }
}
