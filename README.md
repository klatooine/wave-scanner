# wave-scanner

A multi-mode receiver for RTL-SDR dongles on Linux, written in Rust. One window (egui) and one CLI for
spectrum, band scanning, FM/AM/NFM radio, ADS-B aircraft, ACARS/AIS/APRS/POCSAG/DMR, ISM sensors,
DVB-T TV, and weather and amateur satellites, plus an overnight scheduler that records satellite passes
and airband calls while you sleep.

Most decoders are native Rust: ADS-B, ACARS, AIS, APRS, POCSAG, DMR, RDS, the Meteor-M OQPSK
receiver, and even a userspace DVB-T driver for the RTL2832U. `rtl_433` and SatDump are optional
extras for ISM sensors and Meteor images.

![Spectrum and waterfall](docs/screenshots/spectrum.png)

<table>
<tr>
<td width="50%"><img src="docs/screenshots/adsb.png" alt="ADS-B radar with map"><br><b>ADS-B</b>: radar with OpenFreeMap vector map, trails and aircraft database</td>
<td width="50%"><img src="docs/screenshots/satellites.png" alt="Satellites page with 3D globe"><br><b>Satellites</b>: pass prediction, 3D globe, arm passes for auto-recording</td>
</tr>
<tr>
<td><img src="docs/screenshots/radio.png" alt="Radio receiver"><br><b>Radio</b>: WFM/NFM/AM, RDS, squelch, airband/PMR/ham scanner</td>
<td><img src="docs/screenshots/scan.png" alt="Band sweep"><br><b>Scan</b>: sweeps wider than 2.4 MHz with peak hold</td>
</tr>
<tr>
<td><img src="docs/screenshots/data.png" alt="Digital data decoders"><br><b>Data</b>: ACARS, AIS, APRS, POCSAG, DMR</td>
<td><img src="docs/screenshots/tv.png" alt="DVB-T TV"><br><b>TV</b>: DVB-T multiplex scan, channel list, EPG, watch and record</td>
</tr>
<tr>
<td><img src="docs/screenshots/recordings.png" alt="Recordings and overnight scheduler"><br><b>Recordings</b>: every saved call and pass, plus the overnight scheduler</td>
<td><img src="docs/screenshots/ism.png" alt="ISM sensors"><br><b>ISM</b>: 433/868 MHz weather stations, TPMS, remotes (via rtl_433)</td>
</tr>
</table>

<sub>Screenshots are from the built-in RF simulator (`--sim`), so they run without a dongle.</sub>

## Features

One dongle and one antenna means **one mode runs at a time**. Moving between pages never changes what is
running; only each page's **Start / Stop** does.

| Page | What it does |
|------|--------------|
| **Spectrum** | Live FFT and waterfall. Every signal is logged with first/last seen, and a click opens the signal analyzer (bandwidth, SNR, envelope, deviation, IQ, modulation guess, RDS name). *Listen: Auto* plays whatever you click. |
| **Scan** | Hops across a range wider than 2.4 MHz (FM band, airband, 24–1700 MHz…) and stitches a panorama, with peak hold. Also a whole-range discover mode. |
| **Radio** | WFM / NFM / AM with audio, RDS, automatic squelch, voice noise reduction, presets, and a scanner that stops on activity and can record every call. |
| **Recordings** | Every recording in one list: play, tag, star, filter, delete. Hosts the **overnight scheduler**. |
| **ADS-B** | Native Mode S / 1090ES decoder (callsign, altitude, speed, track, squawk, CPR position) on a radar with trails and an optional vector map. Aircraft registration and type from the tar1090 database, ACARS messages linked to aircraft. |
| **Satellites** | SGP4 pass prediction for Meteor-M2 3/4, ISS and amateur satellites, sky view and 3D globe. Arm one or many satellites and passes are recorded with Doppler correction; Meteor LRPT is decoded live (OQPSK constellation and lock) and turned into images by SatDump. APT `.wav` decoding too. |
| **ISM** | 433 / 868 / 315 MHz sensors through `rtl_433`, with per-station temperature/humidity history. |
| **Data** | ACARS (3 channels at once), AIS (both channels), APRS, POCSAG (512/1200/2400), DMR (IDs, talkgroups, colour code; voice is AMBE+2 and not decoded). |
| **TV** | Puts the RTL2832U back into DVB-T demodulator mode over USB, without the kernel driver or root. Scans UHF, shows lock/CNR, channels and now/next, pipes a channel to mpv/ffplay/VLC or records a `.ts`. |
| **Logs / Settings / Help** | Filterable event log, device and station settings, and an in-app manual (radio 101, how each mode works, architecture diagrams). |

Also:

- **Overnight scheduler**: records every good satellite pass and scans the airband in between. Runs in the
  app or headless (`wave-scanner schedule --until 07:00`), and ships with a systemd user unit.
- **Tray icon**: while something is armed or the scheduler is running, closing the window keeps the app in
  the tray and recordings carry on.
- **RF simulator**: `--sim` gives every page a synthetic RF world (FM stations, airband calls, aircraft,
  ACARS, sensors, a TV multiplex), so you can try it without hardware.
- **Diagnostics**: `capture` saves raw IQ with a report, `iq-analyse` checks levels and clipping, `survey`
  tours the common bands and writes a report.

> Why Meteor and not NOAA? NOAA-15/18/19 (APT) were all decommissioned in 2025. The Russian Meteor-M
> satellites (digital LRPT, 137.1 / 137.9 MHz) are the ones you can still receive.

## Requirements

- Linux (developed on Arch; X11 and Wayland both work)
- A recent stable Rust toolchain
- An RTL-SDR dongle (RTL2832U), or none at all with `--sim`
- `rtl-sdr` tools (`rtl_tcp`, `rtl_test`), required for real hardware
- Optional: `rtl_433` (ISM page), SatDump (Meteor images), mpv / ffplay / VLC (watching TV)
- ALSA development headers for audio (`alsa-lib` on Arch, `libasound2-dev` on Debian/Ubuntu)

On Arch:

```bash
sudo pacman -S rust rtl-sdr alsa-lib
sudo pacman -S rtl_433                 # optional, ISM page
paru -S satdump                        # optional (AUR), turns Meteor recordings into images

# the DVB-T kernel driver grabs RTL2832U sticks, so blacklist it once:
echo 'blacklist dvb_usb_rtl28xxu' | sudo tee /etc/modprobe.d/rtl-sdr.conf
sudo rmmod dvb_usb_rtl28xxu 2>/dev/null; rtl_test -t   # should find your dongle
```

## Build and run

```bash
git clone https://github.com/klatooine/wave-scanner.git
cd wave-scanner
cargo run --release                     # GUI
cargo run --release -- --sim            # GUI with the RF simulator, no dongle needed
cargo run --release -- gui --page adsb --start
```

To install it for your user (binary in `~/.local/bin`, launcher entry and icon, scheduler unit not enabled):

```bash
contrib/install.sh
```

### CLI

```bash
wave-scanner check                         # external tools + dongle test
wave-scanner adsb                          # headless aircraft table
wave-scanner passes --hours 48 --min-el 20 # upcoming satellite passes
wave-scanner record-pass "METEOR-M2 3"     # wait for the next pass, record and decode it
wave-scanner schedule --dry-run            # tonight's plan: passes + airband in between
wave-scanner schedule --until 07:00        # run it (Ctrl-C stops cleanly)
wave-scanner tv-scan                       # headless DVB-T scan
wave-scanner meteor-decode <file>.cs16     # SatDump on a recorded Meteor baseband
wave-scanner apt-decode in.wav out.png
wave-scanner capture --freq 1090 --secs 2  # raw IQ capture + report
wave-scanner --help                        # everything else
```

Run the tests with `cargo test --release` (DSP, decoders, orbits, and simulator end-to-end tests).

## Configuration

Settings live in `~/.config/wave-scanner/config.toml` and can be edited on the Settings page.
Recordings, images, the TLE cache, map tiles and exported logs go to `~/wave-scanner-data/`.

**Set your station latitude and longitude in Settings.** The default is central Madrid. It's used for
ADS-B range and bearing, CPR position decoding and satellite passes.

`rtl_tcp` is started on `127.0.0.1:12345`. Untick *spawn local rtl_tcp* to use a dongle on another
machine (a Raspberry Pi, for example).

## Tips

- **Gain**: auto gain makes the dongle's AGC lift the noise. A fixed 38–40 dB works well for airband,
  ADS-B and satellites; FM broadcast near strong stations wants 0–10 dB.
- **ADS-B**: a ¼-wave ground plane (6.9 cm) placed high with a clear view of the sky beats the stock whip
  by a lot.
- **Meteor**: use a V-dipole (2 × 53 cm at 120°, horizontal, N–S) or a QFH outdoors. A good lock shows four
  tight dots in the constellation; a smeared ring means no signal or the wrong mode (try the 80k toggle or
  the other frequency).
- **Map**: tick *Map* on the ADS-B page. Tiles come from OpenFreeMap and are cached for 30 days. Any
  OpenMapTiles-schema TileJSON URL or `{z}/{x}/{y}.pbf` template works (Settings → map source).
- **DVB-T**: you need about 19 dB CNR for clean video. Use *Tune* and the live CNR chart to aim the antenna.
  If another mode acts oddly after TV, re-plug the dongle.
- **Radio scanner**: set the squelch a few dB above the noise first, then press *Scan*.

## Source layout

```
src/
  main.rs          CLI (clap) and GUI launch
  engine.rs        the single active worker, orbit data, auto-capture
  sched.rs         overnight scheduler            arm.rs        armed satellites
  recordings.rs    recordings index               survey.rs     band survey
  sdr/             rtl_tcp client, raw IQ capture, RF simulator
  dsp/             FFT, filters, NCO, demodulators, (O)QPSK receiver, RDS, CTCSS, noise reduction
  modes/           spectrum, sweep, adsb (+codec), weather (LRPT), apt, radio, ism, data, tv, atc
  decoders/        ACARS, AIS, APRS, POCSAG, DMR (+ shared DPLL / HDLC / CRC blocks)
  tv/              userspace RTL2832U DVB-T driver and MPEG-TS / PSI / SI demux
  orbit.rs         TLEs (Celestrak, cached), SGP4, look angles, Doppler, passes
  map.rs           OpenFreeMap vector tiles: MVT decoder, disk cache, projection
  ui/              theme, widgets (waterfall, radar, constellation, sky plot, globe), tray, docs
  ui/pages/        one file per page
contrib/           install script, .desktop entry, icon, systemd user unit
```

## Data sources

Satellite elements from [CelesTrak](https://celestrak.org), map tiles from
[OpenFreeMap](https://openfreemap.org) (© OpenMapTiles, © OpenStreetMap contributors), aircraft
database from [tar1090-db](https://github.com/wiedehopf/tar1090-db), optional online aircraft lookups
from [adsbdb](https://www.adsbdb.com). Online lookups can be turned off in the config.

## License

GPL-2.0-or-later, see [LICENSE](LICENSE). The DVB-T register sequences are derived from the Linux kernel
`rtl2832` and `dvb_usb_rtl28xxu` drivers (GPL-2.0-or-later), and the tuner is driven through librtlsdr
(GPL-2.0-or-later). The bundled Inter and JetBrains Mono fonts are under the SIL Open Font License 1.1
(see `assets/fonts/`).

Receiving is legal in most places, but what you may do with what you hear (airband, pagers, DMR) depends
on your country. Check your local rules.
