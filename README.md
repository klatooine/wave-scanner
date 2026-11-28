# ▓▒░ WAVE//SCANNER

RTL-SDR multi-mode receiver for Linux. It's written in Rust, uses an egui GUI with a phosphor-terminal look, and has a CLI.
You only have one antenna and one dongle, so **only one mode runs at a time**. Clicking around the left menu never
changes what's running. Only the **START / STOP** button on each page does that.

| # | Mode | What it does | Backend |
|---|------|--------------|---------|
| 01 | **Spectrum** | Live FFT and waterfall. Every signal is logged with first/last seen. Click one to open the **signal analyzer** (bandwidth, SNR, envelope, frequency deviation, IQ, modulation guess, **RDS station name**) | native, via `rtl_tcp` |
| 02 | **Band sweep** | Surveys a range wider than 2.4 MHz (FM band, airband, 24–1700 MHz…), with peak hold. Refresh from continuous to every 30 s | native |
| 03 | **ADS-B sky** | Decodes Mode S and 1090ES (callsign, altitude, speed, track, squawk, CPR position). Shows a radar scope with trails | **native Rust decoder** |
| 04 | **Meteor sat** | Meteor-M2-3 / M2-4 LRPT at 137 MHz: pass prediction (SGP4), sky view, auto-capture at AOS, Doppler correction, live OQPSK constellation and lock, baseband recording, and SatDump to get the images. Also decodes APT .wav files | native + SatDump |
| 05 | **Radio RX** | WFM / NFM / AM with audio, squelch, presets, and a scanner that stops when squelch opens and logs hits | native |
| 06 | **ISM sensors** | 433 / 868 MHz weather stations, TPMS, remotes, meters… | `rtl_433` |
| 07 | **Digital data** | **ACARS** (airliner text messages, 3 channels at once), **AIS** (ships, both channels), **APRS** (ham packet), **POCSAG** (pagers, 512/1200/2400 bd), **DMR** (radio IDs, talkgroups, colour code; voice is AMBE+2 and not decodable) | **native** |
| 08 | **DVB-T TV** | Scans UHF for TV multiplexes and shows lock, CNR, modulation, the channel list with channel numbers, and what's on now/next (EPG). Watching pipes one channel to mpv/ffplay/VLC; REC saves a `.ts` file | **native userspace DVB-T driver** (+ optional mpv) |
| 09 | Logs | Filterable event console that can be exported | |
| 10 | Settings | Device, gain, ppm, bias-tee, station location, tools check | |
| 11 | Docs | In-app manual: radio 101, how every mode works, glossary | |

The **bottom bar** always shows the active mode, how long it has been running, the frequency and rate, a live mini-spectrum and
the last log line. It also has **⇢ GO TO ACTIVE** and a stop button. F1–F10 jump between pages. Any underlined frequency can be clicked to listen to it, inspect it or try a decoder. In SPECTRUM, set **LISTEN: AUTO** and click any signal to hear it without leaving the page.

> Why Meteor and not NOAA? NOAA-15/18/19 (APT) were all decommissioned in 2025. The Russian Meteor-M
> satellites (digital LRPT, 137.1 / 137.9 MHz) are the ones you can still receive.

## Install (Arch)

```bash
sudo pacman -S rtl-sdr                 # rtl_tcp, rtl_power, rtl_test (required)
sudo pacman -S rtl_433                 # optional, ISM page
paru -S satdump                        # optional (AUR), turns Meteor recordings into images

# the DVB-T kernel driver grabs RTL2832U sticks — blacklist it once:
echo 'blacklist dvb_usb_rtl28xxu' | sudo tee /etc/modprobe.d/rtl-sdr.conf
sudo rmmod dvb_usb_rtl28xxu 2>/dev/null; rtl_test -t   # should find your dongle
```

## Run

```bash
cd ~/Development/wave-scanner
cargo run --release                     # GUI
cargo run --release -- --sim            # GUI with the built-in RF simulator (no dongle needed)
cargo run --release -- gui --page adsb --start

# CLI
cargo run --release -- check            # tools + dongle test
cargo run --release -- adsb             # headless aircraft table
cargo run --release -- passes --hours 48 --min-el 20
cargo run --release -- tv-scan          # headless DVB-T scan (UHF 21–48), prints channels
cargo run --release -- schedule --dry-run          # tonight's plan: satellite passes + airband in between
cargo run --release -- schedule --until 07:00      # run it (records everything; Ctrl-C stops cleanly)
cargo run --release -- gui --page recordings       # every recording: play, tag, filter
cargo run --release -- meteor-decode ~/wave-scanner-data/meteor/<file>.cs16
cargo run --release -- apt-decode in.wav out.png
cargo test --release                    # decoder/DSP/orbit tests
```

Settings live in `~/.config/wave-scanner/config.toml`. Recordings, images, TLE cache and exported logs go to
`~/wave-scanner-data/`. **Set your station lat/lon in SETTINGS.** It defaults to central Madrid and is used for ADS-B
range and bearing, CPR decoding and pass predictions.

## Tips per mode

- **ADS-B**: auto gain is often poor at 1090 MHz. Try manual 40–49 dB. A ¼-wave ground plane (6.9 cm) placed high
  with a clear sky view beats the stock whip by a lot.
- **Meteor**: use a V-dipole (2 × 53 cm at 120°, horizontal, oriented N–S) or a QFH outdoors. Arm **AUTO-CAPTURE**,
  leave the app open, and it starts at AOS, stops at LOS, then runs SatDump. A good lock shows 4 tight dots in the
  constellation. If the dots smear into a ring there's no signal or the mode is wrong (try the 80k toggle or the
  other frequency, since Roscosmos changes them now and then).
- **Radar map**: tick **MAP** on the ADS-B page and use the opacity slider. It's drawn from OpenFreeMap vector tiles
  (coastline/water, rivers, motorways and main roads, rail, borders, runways, city and airport ICAO labels). Tiles are
  cached in `~/wave-scanner-data/tiles` for 30 days. You can point SETTINGS → map source at any OpenMapTiles-schema
  TileJSON URL or `{z}/{x}/{y}.pbf` template (for example, a self-hosted one).
- **DVB-T TV**: the RTL2832U contains a real DVB-T demodulator. wave-scanner switches it from SDR mode back to TV
  mode over USB, without the kernel driver and without root. Spain uses UHF 21–48 (64-QAM 2/3, 8k, GI 1/4), and you
  need ≈19 dB CNR for clean video. Use TUNE plus the live CNR chart to aim the antenna. Results are saved to
  `~/wave-scanner-data/tv_channels.json`. Recordings go to `~/wave-scanner-data/tv/`. If another mode acts oddly
  after TV, re-plug the dongle.
- **Radio scanner**: set the squelch a few dB above the noise first (the *set to signal+3* button on a quiet channel), then press **SCAN**.
- `rtl_tcp` is spawned on `127.0.0.1:12345`. Untick *spawn local rtl_tcp* to use a remote dongle (e.g. on a Pi).

## Layout

```
src/
  main.rs            CLI (clap) + GUI launch
  engine.rs          single active worker, orbit data, auto-capture
  sdr/               rtl_tcp client, RF simulator
  dsp/               FFT, FIR/decimators, NCO, FM/AM demod, (O)QPSK receiver
  modes/             spectrum, sweep, adsb(+codec), weather(LRPT), apt, radio, ism, data, tv
  tv/                userspace RTL2832U DVB-T driver (rtl.rs) + MPEG-TS/PSI/SI demux (ts.rs)
  map.rs             OpenFreeMap vector tiles: MVT decoder, disk cache, radar projection
  decoders/          ACARS, AIS, APRS, POCSAG, DMR (+ shared DPLL / HDLC / CRC blocks)
  orbit.rs           TLE (Celestrak, cached), SGP4, look angles, Doppler, passes
  ui/                theme, custom widgets (waterfall, radar, constellation, sky plot)
  ui/pages/          one file per page (spectrum, sweep, adsb, weather, radio, data, ism, tv, logs, settings, docs)
```

## License

GPL-2.0-or-later. The DVB-T register sequences are derived from the Linux kernel `rtl2832` and `dvb_usb_rtl28xxu`
drivers (GPL-2.0-or-later), and the tuner is driven through librtlsdr (GPL-2.0-or-later).
