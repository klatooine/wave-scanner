//! Diagnostics for the external rtl-sdr tools: keeps their last stderr lines and turns the
//! common failure messages into a concrete cause + fix.
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Tail(Arc<Mutex<VecDeque<String>>>);

impl Tail {
    pub fn push(&self, l: &str) {
        let mut q = self.0.lock();
        q.push_back(l.to_string());
        if q.len() > 40 { q.pop_front(); }
    }
    pub fn lines(&self) -> Vec<String> { self.0.lock().iter().cloned().collect() }
}

/// Map tool output to (cause, fix).
pub fn explain(lines: &[String]) -> Option<(&'static str, String)> {
    let all = lines.join("\n").to_lowercase();
    let has = |s: &str| all.contains(s);
    if has("usb_claim_interface error -6") || has("resource busy") || has("kernel driver is active") {
        let procs = sdr_processes();
        if !procs.is_empty() {
            return Some(("the dongle is busy: another program has it open", format!("close it or run: pkill -9 rtl_tcp  (holding: {})", procs.join(" | "))));
        }
        return Some(("the dongle is held by the Linux DVB-T TV driver or by another SDR program",
            "sudo rmmod dvb_usb_rtl28xxu rtl2832_sdr rtl2832 r820t 2>/dev/null; pkill -x rtl_tcp; pkill -x rtl_433; pkill -x rtl_fm — then make it permanent:\n  echo 'blacklist dvb_usb_rtl28xxu' | sudo tee /etc/modprobe.d/rtl-sdr.conf".into()));
    }
    if has("error while loading shared libraries") {
        let lib = lines.iter().find_map(|l| l.split("libraries: ").nth(1)).and_then(|r| r.split(':').next()).unwrap_or("a library").trim().to_string();
        let pkg = if lib.to_lowercase().contains("soapysdr") { "soapysdr" } else { "the package that provides it" };
        return Some(("a library this program needs is missing (usually a half-finished pacman install or partial upgrade)",
            format!("missing {lib} — install {pkg} with a full sync: sudo pacman -Syu {}\n  (find the package for any file with: pacman -F {lib})", if pkg == "soapysdr" { "soapysdr" } else { "" })));
    }
    if has("write_reg failed") || has("read_reg failed") || has(", , sn:") || has("resetting device") {
        return Some(("the dongle is on USB but the link keeps dropping (it disconnects/reconnects) — a hardware/connection problem",
            "move it to a different rear USB port, directly (no hub/extension), don't touch it; confirm with `sudo dmesg -w | grep -i usb` that no 'USB disconnect' lines appear".into()));
    }
    if has("no supported devices found") || has("no matching devices") {
        return Some(("no RTL-SDR dongle detected on USB",
            "check `lsusb | grep -i 0bda` (expect 0bda:2838 / 2832), replug it, try another port or a powered hub; check device # in SETTINGS".into()));
    }
    if has("usb_open error -3") || has("access denied") || has("insufficient permissions") || has("failed to open rtlsdr device") {
        return Some(("no permission to open the USB device (udev rules not applied)",
            "replug the dongle after installing rtl-sdr (its udev rules need a re-plug), or: sudo udevadm control --reload && sudo udevadm trigger".into()));
    }
    if has("bind") && (has("address already in use") || has("error")) {
        return Some(("the rtl_tcp port is already in use (probably a leftover rtl_tcp)",
            "pkill -x rtl_tcp — or change the port in SETTINGS".into()));
    }
    if has("invalid option") || has("unknown option") || has("usage:") {
        return Some(("this rtl-sdr build rejected one of the command-line options",
            "turn off bias-tee in SETTINGS (older rtl-sdr builds lack -T) and post the LOGS lines".into()));
    }
    if has("pll not locked") {
        return Some(("tuner cannot lock on that frequency", "pick a frequency inside your tuner's range (R820T: ~24–1766 MHz)".into()));
    }
    None
}

/// Other processes that may be holding the dongle.
pub fn sdr_processes() -> Vec<String> {
    let out = std::process::Command::new("pgrep").arg("-a").arg("-f").arg("rtl_tcp|rtl_433|rtl_fm|rtl_power|rtl_sdr|dump1090|readsb|gqrx|sdrpp|satdump|SDR\\+\\+").output();
    let me = std::process::id().to_string();
    out.map(|o| String::from_utf8_lossy(&o.stdout).lines()
        .filter(|l| !l.starts_with(&format!("{me} ")) && !l.contains("pgrep"))
        .map(|l| l.to_string()).collect())
        .unwrap_or_default()
}

/// Build a full error message from a tool failure.
pub fn failure(tool: &str, status: &str, tail: &Tail) -> String {
    let lines = tail.lines();
    let mut msg = format!("{tool} exited ({status})");
    match explain(&lines) {
        Some((cause, fix)) => msg.push_str(&format!("\n  cause: {cause}\n  fix:   {fix}")),
        None => {
            let procs = sdr_processes();
            if !procs.is_empty() {
                msg.push_str(&format!("\n  other SDR programs running (may hold the dongle): {}", procs.join(" | ")));
            }
        }
    }
    let last: Vec<&String> = lines.iter().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
    if !last.is_empty() {
        msg.push_str(&format!("\n  {tool} said: {}", last.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ⏎ ")));
    }
    msg
}

/// System report for `wave-scanner check`.
pub fn report() -> String {
    let run = |cmd: &str| -> String {
        std::process::Command::new("sh").arg("-c").arg(cmd).output()
            .map(|o| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string())
            .unwrap_or_else(|e| format!("({e})"))
    };
    let mut r = String::new();
    r += &format!("USB RTL devices:    {}\n", or_none(run("lsusb 2>/dev/null | grep -iE '0bda:28(38|32)|RTL28'")));
    r += &format!("DVB kernel driver:  {}\n", or_none(run("lsmod | grep -E '^(dvb_usb_rtl28xxu|rtl2832_sdr|rtl2832) '")));
    r += &format!("blacklist file:     {}\n", or_none(run("grep -rl dvb_usb_rtl28xxu /etc/modprobe.d /usr/lib/modprobe.d 2>/dev/null")));
    r += &format!("SDR processes:      {}\n", or_none(sdr_processes().join(" | ")));
    r += &format!("rtl_test -t:\n{}\n", indent(&run("timeout 6 rtl_test -t 2>&1 | head -25")));
    r
}

fn or_none(s: String) -> String { if s.trim().is_empty() { "none".into() } else { s.replace('\n', " | ") } }
fn indent(s: &str) -> String { s.lines().map(|l| format!("    {l}")).collect::<Vec<_>>().join("\n") }
