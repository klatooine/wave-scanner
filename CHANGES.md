# wave-scanner — changes

## 29 Nov, night: arm several satellites, tray icon, delete recordings, installed

- **Why the armed recordings went wrong.** Only one satellite could be armed at a time, and
  arming another one silently replaced it. On the 29th Meteor-M2 4 was armed at 13:18:15 and
  ISS one second later, so only ISS passes were recorded (four of them) and the Meteor passes
  were skipped. Also, armed captures were started from the window's frame, and a window on a
  hidden workspace gets no frames on Wayland, so a pass could be missed while the window was
  out of sight.
- **Arm as many satellites as you like** (Satellites page, "arm" per satellite), or **Arm all
  satellites**, with "stop after N passes" (0 = no limit) and a minimum elevation. Overlapping
  passes go to the higher one. What is armed is kept in `armed.json` and comes back when the
  app restarts. Stopping a capture no longer disarms; "Disarm all" does. Armed captures wait
  while the overnight scheduler runs. `record-pass` uses the same code.
- **Engine ticks in the background** when the window gets no frames, so armed passes and the
  scheduler run with the window hidden.
- **Tray icon**: a satellite in the tray (waybar), green while something is armed or the
  overnight scheduler runs, grey otherwise. Tooltip: what is armed and the next pass. Menu:
  show the window, disarm all, stop the scheduler, quit.
- **Closing the window keeps it in the tray** while something is armed, the overnight scheduler
  runs or a pass is being recorded: recording carries on without a window. Left click on the
  icon (or "Show wave-scanner") opens the window again; "Quit" in the icon's menu quits. With
  nothing armed, closing the window quits as before.
- **Delete recordings** on the Recordings page: "Delete…" on a recording, or "Delete the N
  shown…" for everything the filters show. Files (audio and IQ) go to the desktop trash, after
  a confirmation.
- **Installed**: `contrib/install.sh` builds the release binary into `~/.local/bin`, adds a
  launcher entry with an icon (`wave-scanner` in the app launcher) and the scheduler's systemd
  user unit, which now runs `~/.local/bin/wave-scanner`.

## 28 Nov, night: overnight scheduler, recordings, plane → controller, more decoders

- **Overnight scheduler.** Records every good satellite pass by itself and, in between, scans
  the airband (118–137 MHz, 8.33 kHz, AM, auto squelch) with auto-record on. One dongle, so it
  is always one or the other; when two passes overlap it takes the higher one. Fixed gain 40 dB
  by default (given back when it stops). It runs inside the app (Recordings → Overnight
  scheduler, with the plan for the night) or headless, which is the one to leave running:
  `wave-scanner schedule --until 07:00` (`--dry-run` prints the plan, `--sats "METEOR-M2 3,ISS"`,
  `--min-el 30`, `--no-airband`, `--gain 38`, `--save` keeps the options as defaults).
  What it did goes to `wave-scanner-data/schedule/journal.log`. A systemd user unit is in
  `contrib/wave-scanner-schedule.service`. Starting anything by hand, or Stop, ends it.
- **Recordings tab.** Every airband/voice call, manual recording, satellite pass and Meteor
  capture in one list: play in the app (or in mpv), ★ star, tags (ATC, pilot, ATIS, ham,
  interesting, emergency, noise, keep, or your own), a note, filters (search, kind, today /
  last night / 7 days, minimum length, tag, starred), open folder, "listen live here". Tags
  are kept in `wave-scanner-data/recordings.json`.
- **Hear a plane's controller.** Select an aircraft on ADS-B: "Hear its controller" offers the
  likely ATC frequency from its phase of flight (ground, tower, approach, area control,
  121.5 when it squawks 7500/7600/7700) and ranks frequencies where you have recorded calls
  first. One click switches the dongle to the radio (AM, auto squelch); "Back to ADS-B" on
  the Radio page returns. The Madrid frequency table is a starting point: it is written to
  `wave-scanner-data/atc.json` so you can correct it.
- **ACARS on the ADS-B map.** Decoded messages (ACARS, POCSAG, AIS, APRS, DMR) are now kept on
  disk in `wave-scanner-data/decoded/<date>.jsonl`. ADS-B matches the last 24 h of ACARS to the
  aircraft on the map by registration or flight number (IBE3456 ↔ IB3456): those get a magenta
  mark, and the selected aircraft lists its messages. ACARS still has to be collected on the
  Data page first (one dongle).
- **433/868 MHz weather stations.** The ISM page shows each weather station it hears as a card
  (temperature, humidity, wind, gusts, direction, rain, battery) with a 24 h temperature chart.
  Kept across restarts, plus a CSV per station in `wave-scanner-data/ism/weather/`. Tyre
  sensors and remotes are left out.

## 28 Nov, morning: TV in the simulator, and every page restyled

- **"TV doesn't work" was the simulator.** The last test ran with `--sim`, and the simulator's
  TV channels only carried channel lists, with no picture or sound. The real TV code hasn't
  changed. Now, when ffmpeg is installed, every simulated TV channel shows a test card with a
  tone, and simulated radio channels (RNE, Onda Madrid) play a tone. Each multiplex is made once
  (a few seconds) and cached.
- **Simulator signals no longer mix with real ones.** In simulator mode, found signals and
  learned station names are kept in `wave-scanner-data/simulator/`. Switching the simulator
  on or off in Settings swaps the lists.
- **The remaining pages are restyled** to match Spectrum, Scan and Inspect: sentence-case
  labels, segmented mode buttons, cyan primary and outlined red stop buttons, and quieter
  tables. Radio gets band shortcuts (FM, walkie-talkies, aircraft, air emergency, marine 16,
  ham 2 m, ISS) and a large monospaced frequency. The ADS-B map and radar are unchanged.

## 28 Nov: new interface

- **New look.** Dark neutral surfaces, one cyan accent, Inter for text and JetBrains Mono for
  numbers (both bundled under the SIL Open Font License, see `assets/fonts`). Pages are tabs
  along the top; the running mode, its clock and Stop sit top right.
- **Signals list, always on the right.** Everything Scan, Spectrum, the radio scanner and HUNT
  find goes here. Search, filter by type and minimum SNR, ★ favourites (kept across restarts),
  and ◆ "likely interesting" (rare, bursty or decoded; never broadcasts, phone or TV). On
  Radio, ADS-B, Satellites, ISM, Data and TV it shows only that section's signals ("Show all"
  to see everything). Click a row to go there; ↗ opens it in Inspect.
- **Spectrum** has band shortcuts (FM, walkie-talkies, aircraft voice, marine, ham 2 m,
  sensors) and a slim "selected signal" strip; the full analysis moved to Inspect.
- **Scan** combines "Find signals" (the whole-range discover pass) and "Panorama" (band sweep).
- **Inspect**, a full view of one signal: fine-tune in 10 Hz to 12.5 kHz steps, centre on the
  peak (or follow it automatically), listen as WFM/NFM/AM, measurements, a close-up spectrum you
  can click to move, envelope / frequency / IQ views, RDS, **every decoder at once** (ACARS,
  AIS, APRS, POCSAG, DMR) and the raw bits as hex, binary or text. Notes and favourites are
  saved with the signal. `wave-scanner gui --page inspect --freq 131.725` opens it directly.
- Fixed: the simulator could crash debug builds (integer overflow), which broke two tests.

## 27 Nov, night: hearing walkie-talkies and planes

- **Why you heard nobody:** the scanner tuned one channel at a time, about 4 per second. The
  airband has 760 channels (2,280 at 8.33 kHz), so one pass took 3 to 7 minutes, while a pilot
  talks for 3 to 5 seconds. It almost always arrived too late. It also stepped every 25 kHz,
  and in Spain most controllers are now on 8.33 kHz channels in between.
- **Fast scanner.** The dongle sees about 1 MHz at once, so the scanner now measures every
  channel in that block in one go and jumps straight to the active ones. On the simulator the
  whole airband at 8.33 kHz takes about 7 s per pass; PMR446 (16 channels) is checked 20 times
  a second. The level bars fill in for the whole block at once.
- **Squelch below the noise no longer stalls the scanner** (found by the new tests): it only
  stops on channels that stand out from the noise of the block it just measured.
- A channel that stays on for 20 s (a carrier or beacon) is skipped for a minute, instead of
  stopping the scan again on every pass.
- **Airband** range is now 8.33 kHz steps (it also covers the old 25 kHz channels). A typed
  "8.33" no longer drifts 7 kHz off by the end of the band. The AM filter is narrower (±4 kHz)
  so neighbouring 8.33 kHz channels don't bleed in.
- **New range: military air**, 225 to 400 MHz UHF AM. Military aircraft often talk in the
  clear there. Military ground radio is encrypted.
- **auto-record** (checkbox in SCANNER): every transmission gets its own files in
  `~/wave-scanner-data/radio/transmissions/<date>/`:
  - `HHMMSS_<freq>MHz_<mode>.wav`: what you hear, 48 kHz mono.
  - `..._iq48k.wav`: the channel's raw IQ (48 kHz stereo, I = left, Q = right), to replay or
    decode later. For NFM the audio WAV is the raw FM discriminator output, which is what
    digital-voice decoders such as dsd-fme expect (unencrypted DMR/dPMR/NXDN).
  - Blips under 0.4 s are deleted. It works while scanning or just listening.
- Not possible, and not added: police, Guardia Civil and emergency services use SIRDEE
  (TETRA, 380 to 400 MHz), which is encrypted.

### To do
- Rebuild, put the antenna by a window (or outside), RADIO → SCANNER → **airband** → tick
  **auto-record** → » SCAN. Set the squelch with "just above noise" first.
- PMR446 only reaches 1 to 3 km, so you'll hear it only when someone nearby uses one.

## 25 Nov, later: DISCOVER and saved findings

- **SPECTRUM now has two tabs: LIVE (as before) and DISCOVER.**
  - **▶ DISCOVER** walks the whole range the dongle covers (24–1766 MHz, or a preset or custom
    part of it), 2 MHz at a time, and saves every signal that stands out of the noise.
  - It keeps looping until you press STOP. A pass takes about 6 minutes at the default 250 ms
    per step.
  - LISTEN (time per step) and MIN (dB over noise) are adjustable.
  - The bar chart shows the strongest signal at each step; click it to jump to LIVE at that
    frequency.
- **FINDINGS list, saved between sessions** in `~/wave-scanner-data/discoveries.json`.
  - It is fed by DISCOVER, the live spectrum, the radio scanner and HUNT. Repeated sightings
    merge into one entry, with a hit count and first/last seen.
  - **FAV** marks a favourite. **REFRESH** (asks to confirm) deletes everything except
    favourites.
  - Filter, "favourites only", and sorting by frequency, strength, most seen or newest.
  - Click a row for details, a note you can edit, favourite/delete. Click the frequency to
    listen, inspect or decode.
  - Every frequency link elsewhere in the app has **add to favourites**.
  - The list is saved every few seconds while it changes, and when the app closes. If the
    file ever can't be read, it is copied to `discoveries.unreadable.json` instead of being
    overwritten.
- Nothing to install for this. Just rebuild.

## Morning of 25 Nov

- **Spectrum "moving by itself" fixed.** This was a bug in the new tuning slider: it nudged
  the frequency 2 kHz every frame (7,131 retunes in your log). It now only acts while you
  drag it.
- **Radio scanner: tuning by hand pauses instead of stopping.** Clicking the spectrum, using
  the tune slider, clicking a level bar or pressing "tune" on a hit pauses the scan there.
  **▶ RESUME** continues from where it was.
- **Amateur radio voice search.** New scan presets: "2 m ham voice", "2 m repeaters",
  "70 cm ham voice", "70 cm repeaters".
  - **voice only** (ticked automatically for ham presets): each transmission is analysed for
    ~1 s, and digital ones (DMR, dPMR, data) are skipped.
  - The TRANSMISSION panel shows the analysis, e.g. "analog FM (voice?)" or
    "4-FSK · 4800 sym/s".
- **TV player.**
  - **Smaller by default**, with a bigger/smaller toggle.
  - **Radio channels** show a live 32-band audio spectrum with peak markers, and don't
    start a video decoder at all.
- **Meteor / SatDump.** Your decodes "finished" in 0.4 s with 0 images, and the reason was
  invisible: SatDump writes its errors to stderr, which the app didn't read, and it exits
  with success even when the pipeline fails.
  - Its full output now goes to `<recording>_decoded/satdump.log`.
  - Errors appear in the app's log, and "no images" now comes with the reason.

### To do
- Rebuild, then decode one recording again and send me the logs. Or run SatDump by hand and
  paste what it prints:
  ```
  satdump meteor_m2-x_lrpt baseband ~/wave-scanner-data/meteor/20261124_213341_METEOR-M2-3_137.900MHz_256000sps.cs16 /tmp/sd_test --samplerate 256000 --baseband_format cs16
  ```
- The overnight auto-capture worked: it started at 06:21 for Meteor-M2-4. It recorded only
  66 s because it was stopped at 06:22, and that pass only reached 11°, which rarely gives
  an image.

---

# Night of 24 → 25 Nov 2026

## To do on your side

1. **ISM sensors (rtl_433)**: rtl_433 is installed but crashes at start because the
   library it needs is missing: `libSoapySDR.so.0.8`, from the `soapysdr` package that
   failed to download from the broken mirror. Run these:
   ```
   sudo sed -i '/krfoss/s/^Server/#Server/' /etc/pacman.d/mirrorlist
   sudo pacman -Syu soapysdr
   ```
   The app now explains missing-library errors like this one itself.
2. **SatDump** (to turn Meteor recordings into images). It's in the AUR and you don't have
   `yay`. Building takes 10–20 min:
   ```
   sudo pacman -S --needed base-devel git cmake
   git clone https://aur.archlinux.org/satdump.git ~/Development/aur-satdump
   cd ~/Development/aur-satdump && makepkg -si
   ```
   Then go to METEOR SAT → RECORDINGS → DECODE on last night's captures.
3. **Rebuild**: `pkill -9 rtl_tcp; cd ~/Development/wave-scanner && cargo run --release`
4. Optional: ADS-B → OFFLINE DATA → download the aircraft database (9 MB) and a map pack.
5. Set your exact antenna location: ADS-B → MY LOCATION → SAVE. Orbits and positions use it.

## What changed

### TV (DVB-T)
- Plays **inside the app** (▶ watch), with the external mpv window still available (↗).
  - Decoding runs through ffmpeg in the background, using the GPU when available.
  - Video plays at a steady 25 fps through a frame pacer, kept in sync with the audio.
  - Sound is now stereo, with a 1 s buffer.
- **Why the first version felt worse than mpv:** frames were shown the instant ffmpeg
  produced them, and they arrive in bursts that follow the USB reads. On top of that, audio
  was mono with a 300 ms buffer that dropped sound, and decoding was CPU-only.
- mpv: added a workaround flag for the Hyprland error "CM Surface already exists" that
  caused the black window and closing (not reproduced here, so unconfirmed). Switching
  channels now really closes the old window.
- Recording: optional **convert to H.265** when a recording finishes. It tries the NVIDIA
  GPU, then VAAPI, then the CPU. The output is an .mkv about 3–5× smaller; the .ts is deleted
  only if the conversion succeeds.
- Scan waits up to 8 s per channel that locks, to get the network name and channel numbers.

### Radio RX
- Clicking the spectrum tunes exactly there. There's also a **TUNE slider** (±50 steps) for
  quick moves.
- **Scanner** explained on the page, with a live status (scanning / stopped on activity /
  waiting for a reply), skip and lock-out buttons, and a per-channel level bar chart.
  - **Why it seemed not to be automatic:** your squelch (−45 dB) was below the noise
    (≈ −40 dB). It stopped on noise and waited forever.
  - It now learns the band's noise level and never uses a squelch below noise + 8 dB.
  - A channel that never goes quiet releases after 20 s.
- After each hop it now waits 150 ms. It used to wait 50 ms, while rtl_tcp still had old
  samples queued, so it could stop on the wrong channel.
- **Walkie-talkies** (NFM): a TRANSMISSION panel shows:
  - analog vs digital
  - the CTCSS tone, e.g. "88.5 Hz = privacy code 8"
  - the PMR channel
  - DMR / POCSAG messages decoded on the same channel
- **● REC** records what you hear to `~/wave-scanner-data/radio/*.wav`.

### Spectrum
- Clicking inspects exactly where you click. It used to jump to the middle of nearby wide
  signals.
- **■ STOP AUDIO** button; "close" also stops the audio. Auto-identify is now silent, which
  was the source of "closing starts another".
- The signal list is stable. FM stations sit on a fixed 50 kHz grid and no longer merge into
  600 kHz blobs.
- Frequencies are clickable (see below).

### Band sweep
- The band appeared to shift right with each hop. The cause was that each hop sometimes drew
  the previous hop's samples. It now waits 150 ms after each retune (was 45 ms). This is
  untested on your dongle, so tell me if it still moves.

### Digital data
- New **HUNT** mode, with presets for 70 cm ham, PMR446, UHF business and VHF pagers.
  1. It sweeps the band 1 MHz at a time.
  2. It finds active narrow channels and runs DMR + POCSAG on each.
  3. For channels nothing decoded, it runs a **blind analysis**:
     - analog voice vs 2-FSK vs 4-FSK
     - symbol rate
     - a guess at the system and why it didn't decode (e.g. "4-FSK 2400 sym/s → dPMR/NXDN,
       not supported")
     - the raw bits as a **hex dump**, which you can copy
  - Click a channel for details. Buttons: listen, or decode only this channel as DMR/POCSAG.
- Entity rows (aircraft, ships, talkgroups…) are clickable, with details and their messages.

### Clickable frequencies everywhere
Underlined cyan frequencies (in the spectrum list, radio activity, messages, HUNT) open a
menu:
- ▶ listen now (radio, with the mode guessed from the band)
- ◎ inspect in SPECTRUM with audio
- decode as DMR / POCSAG
- copy

### Frequency sliders
Next to the frequency fields (spectrum, radio, sweep, ISM, POCSAG/DMR) there's a tuning
slider. Drag it to sweep around the current frequency; it re-centres when you let go.

### ADS-B / offline
- MY LOCATION editor (lat / lon / altitude) with SAVE, plus "use map centre". Saving
  recomputes the satellite passes.
- OFFLINE DATA panel:
  - **aircraft database** (~650k airframes, registration/type, works offline)
  - **map packs**: around me (~4,000 tiles ≈ 100 MB), Spain + Portugal (~45 MB),
    Canaries (~15 MB), Europe overview (~20 MB). These are estimates; the app shows real
    progress while downloading.
  - toggle for online lookups (adsbdb.com: operator, route, photo)

### Meteor
- Click a pass for details:
  - rise, highest and set times with directions
  - duration
  - day/night
  - Doppler
  - whether it's likely to give an image, and how long
  - a button to capture it
- **RECORDINGS** list with DECODE buttons. Your .cs16 file wasn't listed before because the
  list didn't exist; it does now.
- The decode path field accepts `~/…` and fixes doubled paths.

### DOCS page (11)
An in-app manual with a search box: radio 101 (waves, bands, dB), modulation, what an SDR is,
how the app works inside, every mode, how orbits are predicted, DVB-T, offline use, legal
note and glossary.

## What needs internet
- Map tiles, unless you download a map pack.
- Aircraft operator, route and photo from adsbdb.com. Registration/type work offline with the
  database.
- Satellite orbit updates from Celestrak. They're cached and there's a built-in fallback;
  refresh weekly.
- Everything that receives and decodes radio works offline.

## Map storage (for reference)
- Whole planet, full detail: ~84 GB (OpenFreeMap).
- The radar only needs the zoom levels it draws:
  - around you, 400 km: ~100 MB
  - Spain + Portugal: ~45 MB
  - Europe overview: ~20 MB

  These are estimates at ~25 KB per tile.
