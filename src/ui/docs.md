# Radio 101: what a radio wave is
Radio waves are electromagnetic waves, like light, only much longer. A transmitter makes electrons swing back and forth in an antenna millions of times per second, and that swinging spreads out as a wave at the speed of light.
## Frequency and wavelength
- Frequency = how many times per second the wave swings. 1 Hz = once a second, 1 kHz = a thousand, 1 MHz = a million, 1 GHz = a billion.
- Wavelength = how long one swing is in space. Rule of thumb: wavelength in metres = 300 / frequency in MHz. FM radio at 100 MHz → 3 m. ADS-B at 1090 MHz → 27.5 cm. DVB-T at 500 MHz → 60 cm.
- Antennas work best when their size matches the wavelength. A simple antenna is about a quarter wavelength long: 75 cm for FM, 6.9 cm for ADS-B. That is why one whip is never ideal for everything.
## Bands
- HF (3–30 MHz, "shortwave"): bounces off the ionosphere, can go around the world. Your dongle reaches it through the V4's built-in upconverter, but needs a long wire antenna.
- VHF (30–300 MHz): FM broadcast, airband, marine, 2 m ham, weather satellites. Travels roughly line-of-sight plus a bit.
- UHF (300 MHz–3 GHz): TV, walkie-talkies (PMR446), 70 cm ham, ADS-B, mobile phones. Line-of-sight: hills and buildings block it, height helps a lot.
- Your RTL-SDR covers roughly 0.5 MHz to 1.766 GHz.
What lives where in the dongle's range (hover a band for its limits):
```bandmap
87.5 108 FM 0
174 240 DAB 0
470 694 DVB-T TV 0
118 137 airband 1
144 146 2 m 1
156 162 marine 1
430 440 70 cm 1
446 446.2 PMR446 1
380 400 TETRA 1
131.4 131.9 ACARS 2
144.7 144.9 APRS 2
146 174 pagers / DMR 2
433 434.8 ISM 433 2
863 870 ISM 868 2
1089 1091 ADS-B 2
137 138 Meteor / NOAA 3
145.8 146 ISS / amateur sats 3
435 438 sat downlinks 3
1525 1660 Inmarsat 3
```
## Decibels (dB)
Radio signals cover a huge range of strengths, so they are measured on a logarithmic scale. +3 dB = twice the power, +10 dB = 10×, +20 dB = 100×, +30 dB = 1000×. A signal "20 dB above the noise" is 100 times stronger than the background hiss. dBFS = dB relative to the loudest signal the receiver can digitise (0 dBFS = full scale, so normal values are negative).
## Line of sight and the radio horizon
At VHF/UHF the earth's curve hides things. From a balcony 20 m up the radio horizon is ~18 km for something on the ground — but an aircraft at 10 km altitude is visible up to ~400 km away. That is why you hear planes from far away and walkie-talkies only nearby.

# Modulation: how information rides on a wave
A pure carrier wave carries no information. To send something, the transmitter changes (modulates) one property of the wave.
## AM: amplitude modulation
The strength of the wave goes up and down with the sound. Simple and old; still used by aircraft (118–137 MHz) because two stations talking at once are both heard instead of one wiping out the other. Our demodulator just measures the wave's strength (envelope).
## FM: frequency modulation
The frequency wobbles slightly up and down with the sound; the strength stays constant, so noise (which mostly changes strength) is ignored.
- WFM (wide FM): broadcast radio, ±75 kHz swing, ~200 kHz wide, high fidelity + stereo + RDS data.
- NFM (narrow FM): walkie-talkies, marine, taxis, ham repeaters. ±2.5–5 kHz swing, 12.5–25 kHz channels.
- We demodulate FM by measuring how fast the wave's phase rotates between consecutive samples.
## Digital modulation
Digital signals switch between a few fixed states, each state = some bits.
- FSK (frequency shift keying): two (or four) frequencies = 0/1. Pagers (POCSAG), AIS, DMR (4 levels), ISM sensors.
- AFSK: audio tones inside an FM signal (APRS, ACARS).
- PSK / QPSK: the phase jumps between 2 or 4 positions. Meteor satellites use (O)QPSK: the 4 dots in the constellation plot are the 4 phases.
- QAM: phase AND amplitude together, e.g. 64 positions = 6 bits per symbol (DVB-T).
- OFDM: thousands of slow sub-carriers side by side instead of one fast one; robust against echoes. DVB-T uses 6,817 sub-carriers ("8k mode").
- PPM: pulse position (ADS-B: a pulse in the first or second half of each microsecond).
## Bandwidth
More information per second needs more spectrum. Morse: ~100 Hz. Voice NFM: ~11 kHz. FM broadcast: ~200 kHz. Digital TV: 7.6 MHz. That is what the "width" column in SPECTRUM measures.

# What an SDR is
A software defined radio does in software what old radios did with coils and capacitors.
## Your hardware: RTL-SDR Blog V4 Lite
- Tuner chip (Rafael R820T family): picks a slice of spectrum around the frequency you choose and shifts it down to a low "intermediate" frequency.
- RTL2832U: a chip designed for DVB-T TV sticks. It digitises that slice with an 8-bit converter and sends the numbers over USB. In SDR mode it sends raw samples; in TV mode its built-in DVB-T demodulator decodes television itself (the TV page uses that).
- TCXO: a temperature-stable crystal, so the frequency is accurate to ~1 ppm (1 Hz per MHz).
- Bias tee: can send 4.5 V up the antenna cable to power an amplifier. Off by default — never enable it with a plain antenna connected to something that could short it.
## I/Q samples
The dongle delivers pairs of numbers (I and Q) per sample: together they describe both the strength and the phase of the signal, and let software tell frequencies above the centre from those below it. At 2.4 million samples/second you get a 2.4 MHz wide window of spectrum.
## Gain
Amplification before the converter. Too little: weak signals sink into the noise. Too much: strong signals overload the 8-bit converter and create fake signals all over the band ("intermod"). Auto works for most things; ADS-B usually likes 40–49 dB; near strong FM/TV transmitters lower it.
## Why only one mode at a time
One dongle = one tuner = one window of spectrum. ADS-B at 1090 MHz and Meteor at 137 MHz are too far apart to receive together. A second dongle (~30 €) would let two modes run at once.

# How wave-scanner works inside
## The pipeline
1. rtl_tcp (from the rtl-sdr package) owns the USB dongle and streams I/Q samples over a local network socket. For TV we talk to the chip directly instead (see DVB-T).
2. The active mode (one worker thread) reads the samples.
3. DSP (digital signal processing), all written in Rust in this app:
- FFT: turns a block of samples into a spectrum (signal strength per frequency) → the graphs and waterfalls.
- NCO / mixer: shifts a chosen channel to the centre.
- Filters and decimation: cut away everything except that channel and lower the sample rate (e.g. 2.4 Msps → 48 kHz) so the decoders have less work.
- Demodulators: AM, FM, QPSK (with timing and carrier recovery loops), FSK slicers.
4. Decoders turn bits into messages: ADS-B, RDS, ACARS, AIS, APRS, POCSAG, DMR, DVB tables — each checks its own checksum (CRC) so garbage is rejected.
5. The GUI (egui) reads a shared state 25 times a second and draws it.
## Architecture
Everything that touches the antenna goes through one worker thread at a time; the interface and the command line only read the shared state and send commands.
```mermaid
flowchart TD
  ANT([Antenna]) --> DONGLE[RTL-SDR dongle<br>R820T + RTL2832U]
  DONGLE -->|USB| RTLTCP{{rtl_tcp}}
  DONGLE -->|USB, TV only| TVRTL[tv::rtl]
  RTLTCP -->|u8 I/Q over TCP| SRC[sdr::IqSource]
  SIM[sdr::sim<br>simulated RF] -.->|--sim| SRC
  SRC --> WORKER[mode worker thread<br>modes::*]
  TVRTL --> WORKER
  ENGINE[engine::Engine<br>start, stop, tick] -->|one at a time| WORKER
  WORKER --> DSP[dsp + decoders]
  DSP --> SHARED[(Shared state)]
  DSP --> FILES[(~/wave-scanner-data)]
  WORKER -.-> EXT[rtl_433, SatDump, ffmpeg]
  SHARED --> UI[ui pages, egui]
  UI -->|START / STOP| ENGINE
  UI -.->|tune, gain, squelch| WORKER
  CLI[command line] --> ENGINE
```
## One mode at a time
STARTing a mode stops the running one first (the dongle is released), then a new worker thread opens the source. The engine's tick, called by the interface and the command line, reaps a worker that died and starts armed satellite recordings at AOS (several satellites can be armed, or all of them, optionally only for N passes). When the window gets no frames (hidden on Wayland) a background thread ticks the engine instead, and also keeps the tray icon up to date (green = armed or scheduler running). Closing the window while something is armed keeps the app in the tray: the engine is handed back to main and keeps running without a window until Show (new window, same engine) or Quit in the tray menu.
```mermaid
flowchart LR
  START([START pressed]) --> STOP[stop the running worker<br>max 4 s]
  STOP --> OPEN[open source<br>spawn rtl_tcp, send rate, freq, gain]
  OPEN -->|fails| ERR[error + cause and fix<br>shown on the page and in LOGS]
  OPEN --> LOOP{read a block<br>of I/Q}
  LOOP --> PROC[DSP, decode,<br>publish to Shared]
  PROC --> CMDS[apply commands<br>from the UI]
  CMDS --> LOOP
  CMDS -->|STOP| REL([release the dongle])
```
## Source code map
- main.rs — command line (gui, adsb, tv-scan, passes, survey, capture, iq-analyse, check…).
- engine.rs — owns the single worker, orbit data and satellite arming.
- sdr/ — sample sources: rtl_tcp client, simulator, raw IQ capture and analysis.
- dsp/ — FFT, filters, decimators, NCO, FM/AM demodulators, PSK recovery, RDS, CTCSS, blind signal probe.
- modes/ — one worker per page: spectrum, sweep, discover, radio (+ fast scanner), adsb, data (ACARS, AIS, APRS, POCSAG, DMR, HUNT), ism, weather, tv.
- decoders/ — the bit-level protocol decoders.
- tv/ — DVB-T via the chip's own demodulator, transport-stream parser.
- orbit.rs — TLEs and SGP4 pass prediction. survey.rs — the unattended band tour.
- ui/ — egui pages, theme, widgets, these diagrams (ui/diagram.rs draws the Mermaid sources in docs.md).
## External tools
- rtl_tcp — streams samples (required).
- rtl_433 — the ISM page; decodes 200+ device types.
- SatDump — turns Meteor recordings into images.
- ffmpeg — decodes the TV picture and sound, and converts recordings to H.265.
- mpv (optional) — external TV window.
## Files
- Settings: ~/.config/wave-scanner/config.toml
- Data: ~/wave-scanner-data/ — logs/, meteor/ (recordings + images), tv/ (TV recordings), radio/ (WAV recordings), tiles/ (map), tle/ (orbits), adsbdb/ (aircraft lookup cache), aircraft.csv.gz (offline aircraft database), tv_channels.json, stations.json, discoveries.json (your findings and favourites).

# Spectrum and band sweep
## Spectrum
Shows a 1–2.5 MHz slice live. The top graph is strength vs frequency; the waterfall below is history (time flows down, colour = strength). Every signal more than 12 dB above the noise is logged with first/last time seen. Click one to open the analyzer: it zooms in, measures width and strength, guesses the modulation from how the envelope and frequency behave, decodes RDS on FM stations, and with LISTEN on lets you hear it.
## Discover and findings
The DISCOVER tab of SPECTRUM walks everything the dongle can tune (24–1766 MHz), 2 MHz at a time: at each step it listens for LISTEN ms, keeps both the average and the strongest moment (so short bursts count), and saves every signal more than MIN dB above the noise. A full pass at 250 ms takes about 6 minutes; it then starts again, and each pass updates "last seen" and the hit count, so things that are always there (broadcast, pagers, repeaters) build up hits while one-off bursts stay at 1×.
The FINDINGS list is fed by DISCOVER, the live spectrum, the radio scanner (with its voice/digital verdict) and HUNT. It is saved to discoveries.json and survives restarts. Mark a finding as a favourite (FAV) and give it a note; REFRESH clears everything except favourites, so you can rebuild the list from a fresh pass. Any frequency link in the app also has "add to favourites".
Some findings are not real transmissions: the dongle's own 28.8 MHz clock leaks at its multiples (marked "spur"), and very strong stations can show up again as faint copies elsewhere.
## Band sweep
To see more than 2.4 MHz, the tuner hops across the range, takes a spectrum at each step and stitches them together. Use it to find where activity is, then go to SPECTRUM or RADIO to look closer.

# ADS-B: aircraft
## What is broadcast
Airliners and most aircraft carry a Mode S transponder that, about twice a second, broadcasts on 1090 MHz: a unique 24-bit address (ICAO), callsign, barometric altitude, GPS position, speed, heading, vertical rate and squawk code. Nobody needs to ask — it is "automatic dependent surveillance – broadcast".
## How we decode it
```mermaid
flowchart LR
  IQ[I/Q 2 Msps] --> MAG[magnitude]
  MAG --> PRE{8 µs preamble?}
  PRE -->|yes| BITS[56 / 112 bits]
  BITS --> CRC{CRC ok?}
  CRC -->|no| DROP([dropped])
  CRC -->|yes| CPR[CPR even + odd<br>→ position]
  CPR --> AC[(aircraft table)]
  AC --> RADAR([radar + map])
  AC --> DB[offline DB / adsbdb]
```
Each message is 56 or 112 bits sent as pulses at 1 Mbit/s. We look for the fixed 8 µs preamble pattern, read the bits, and verify a 24-bit CRC. Position is sent in a compact form (CPR) split into "even" and "odd" frames; combining both (or one frame plus your own location) gives latitude/longitude. That is why your location setting matters.
## Range
Aircraft at cruise altitude can be heard 200–400 km away with a good outdoor antenna; indoors maybe 50 km.
## Lookups
Registration/type come from the offline database (download it once on the ADS-B page). Operator, route and photo come from adsbdb.com when online lookups are on.

# Meteor-M weather satellites
## The satellites
Meteor-M N2-3 and N2-4 are Russian polar-orbiting weather satellites about 830 km up. They circle the earth every ~101 minutes passing near both poles, and the earth turns underneath, so each one passes over Spain 2–4 times a day (some passes are low on the horizon). They continuously transmit what they see (LRPT): 72 kbit/s QPSK on 137.9 or 137.1 MHz.
## How orbits are predicted
- NORAD/Space-Force tracks every satellite with radar and publishes its orbit as a TLE ("two-line element set"): a compact description of the orbit's shape, tilt and position at a given moment.
- We download fresh TLEs from Celestrak (cached for a day; built-in fallback when offline).
- The SGP4 model (the standard one, also used by NORAD) predicts where the satellite will be at any time, accounting for the earth's flattening and atmospheric drag.
- For your location we compute, every few seconds of the next 36 h, the satellite's direction (azimuth) and height above your horizon (elevation). A pass = the time it is above 0°. AOS = rises, TCA = highest, LOS = sets.
- Accuracy: within seconds for a few days after the TLE date. Older TLEs drift (minutes after weeks), so refresh orbits occasionally.
## Will every pass give an image?
No. You need: a high pass (above ~25–30° is good, below ~15° is mostly noise because the signal crosses more atmosphere and hits buildings/trees), an outdoor antenna with open sky (V-dipole or QFH), and the satellite actually transmitting (they occasionally switch off or change frequency). Daylight passes give colour images; night passes only infrared (clouds).
## Doppler
The satellite moves at ~7 km/s, so its frequency appears up to ±3 kHz shifted (higher while approaching, lower while leaving). We predict and correct this from the orbit.
## Getting the image
```mermaid
flowchart LR
  TLE[(TLE from Celestrak)] --> SGP4[SGP4 orbit model]
  SGP4 --> PASS[passes for your station]
  PASS --> ARM{armed?}
  ARM -->|AOS - 20 s| REC[tune 137.x MHz,<br>doppler correction]
  REC --> QPSK[QPSK demodulator<br>constellation]
  QPSK --> CS16[(.cs16 baseband)]
  CS16 --> SD{{SatDump}}
  SD --> IMG([images])
```
During the pass we demodulate the QPSK signal (the 4 tight dots in the IQ plot = locked) and record it (.cs16). SatDump then does the error correction and image assembly. Recordings stay in ~/wave-scanner-data/meteor and can be decoded later from the RECORDINGS list.

# Radio receiver
## FM broadcast and RDS
Besides the audio, FM stations hide extra signals above the hearing range: a 19 kHz pilot tone (stereo) and RDS data at 57 kHz — station name, programme type and "now playing" text, decoded here.
## Airband
118–137 MHz, AM. Towers, approach and pilots. Barajas is very active; you hear mostly the aircraft side (they are high up), the ground side only if close.
## Walkie-talkies (PMR446)
16 channels at 446.00625–446.19375 MHz, NFM, licence-free in Europe, 0.5 W — range a few km. Analog ones are plain FM voice: you simply hear them. Many add a CTCSS "privacy code": a low tone (67–254 Hz) the radios use to mute unwanted users — it does not encrypt anything; we detect and show it. Digital variants (dPMR446/DMR446) sound like buzzing; their IDs can be decoded, the voice codec (AMBE) can't.
## Squelch
```mermaid
flowchart LR
  IQ[I/Q 1.152 Msps] --> NCO[NCO: shift channel<br>to 0 Hz]
  NCO --> D1[decimate ÷4<br>288 kHz]
  D1 --> D2[channel filter ÷6<br>48 kHz]
  D2 --> DEM{AM / NFM / WFM<br>demodulator}
  DEM --> SQ[squelch]
  SQ --> AUDIO([speaker])
  SQ --> WAV[(recording)]
  D1 -->|WFM| RDS[RDS 57 kHz]
  DEM -->|NFM| CT[CTCSS, DMR, POCSAG]
```
Mutes the speaker unless the signal is stronger than a threshold, so you don't listen to hiss. Set it a few dB above the noise. For AM and NFM the receiver also measures the noise on the channels next to yours and never lets the squelch sit less than 6 dB above it, so a squelch left too low (or a gain on Auto, which lifts the noise to about -30 dB in a channel) still keeps plain hiss muted. Prefer a fixed gain: Auto turns on the dongle's automatic gain, which raises the noise to a loud, fixed level.
## The scanner
```mermaid
flowchart TD
  RANGE[scan range] --> WIN[split into ~1 MHz windows<br>avoiding the DC spike]
  WIN --> MEAS[measure every channel of the window<br>from one FFT]
  MEAS --> ACT{any channel above<br>noise + 8 dB?}
  ACT -->|no| NEXT[next window]
  NEXT --> MEAS
  ACT -->|yes, strongest first| LISTEN[tune there, open squelch,<br>classify voice / digital]
  LISTEN --> REC[(auto-record:<br>WAV + 48 kHz IQ)]
  LISTEN -->|quiet 1.5 s| MEAS
```
Automatic: it tunes channel after channel (~5 per second) and stops by itself where someone transmits (squelch opens), stays while they talk, waits 1.5 s for a reply, then continues. It learns the noise level of the band and never uses a squelch lower than noise + 8 dB, so a too-low squelch can't stall it. Skip moves on, lock out skips a channel for the session.

# ISM sensors
ISM bands (433.92 MHz and 868 MHz in Europe) are licence-free: weather stations, car keys, doorbells, tyre-pressure sensors, alarms, utility meters. They send short bursts of OOK (on/off) or FSK data. rtl_433 knows the formats of 200+ devices and turns them into readings (temperature, humidity, IDs). Often you will see your neighbours' weather stations.

# Digital data
- ACARS: short text messages between airliners and their airline (positions, weather, maintenance, "arrived at gate"). AM + 2400 baud MSK on 131.525/131.725/131.825 MHz.
- AIS: ships broadcast name, position, course and destination on 161.975/162.025 MHz (GMSK 9600 baud). Rare inland.
- APRS: ham radio positions, weather stations and messages on 144.800 MHz (AFSK 1200 baud).
- POCSAG: pager messages (hospitals, fire brigades, industry), FSK 512/1200/2400 baud.
- DMR: digital two-way radio (business, security, ham repeaters). We decode colour code, slot, radio IDs and talkgroups; voice uses the proprietary AMBE+2 codec and isn't decoded.
- HUNT: sweeps a band 1 MHz at a time, finds active narrow channels by their energy and runs the DMR and POCSAG decoders on each. Channels nothing decoded get a blind analysis: how many frequency levels (analog voice = continuous, 2-FSK, 4-FSK), the symbol rate (found from the spectral line the symbol transitions make, confirmed with an "eye" test), a guess of the system (DMR/P25, dPMR/NXDN, pager…) and the raw bits as hex. Click a channel for all that; click any frequency to listen to it, inspect it or try a decoder.
- These modes listen to fixed channels from one 1.2 MHz capture, all decoded in parallel; they are not scanning (except HUNT).

# DVB-T: digital television
## How TV is broadcast
Each 8 MHz UHF channel carries a "multiplex": one digital stream (~20 Mbit/s) containing 4–8 TV and radio channels. In Spain: UHF 21–48 (470–694 MHz) since the 700 MHz band went to 5G in 2020. The signal is COFDM: 6,817 sub-carriers, 64-QAM, error correction (Viterbi + Reed-Solomon) — very robust against echoes from buildings.
## How we receive it without a kernel driver
Your dongle was originally a TV stick: its RTL2832U chip contains a full DVB-T demodulator. Normally Linux's kernel driver programs it. We instead: open the dongle with librtlsdr (which drives the tuner), then write the same register settings the kernel driver uses over USB to switch the chip back into TV mode, and read the decoded MPEG transport stream from USB. No root, no kernel module.
## The transport stream
188-byte packets, each tagged with a PID (stream number). Tables tell what is inside: PAT (list of programs) → PMT (which PIDs are video/audio of a program) → SDT (channel names) → NIT (network name, channel numbers) → EIT (programme guide: what's on now/next). The channel list and "now" column come from these.
## Signal quality
- CNR (carrier-to-noise): 64-QAM 2/3 needs ~19 dB for a perfect picture; below ~17 dB blocks and freezes appear.
- Uncorrectable errors: packets the error correction couldn't fix; should be 0.
- AGC: how much the chip amplifies; higher reading = stronger signal.
## Watching and recording
The selected channel's packets are passed to ffmpeg, which decodes video (H.264, deinterlaced) and audio; frames are shown in the page. Recordings save the original stream (.ts, plays everywhere); optionally converted afterwards to H.265 (.mkv, ~3–5× smaller) with the GPU if available.

# Diagnostics and survey
## Raw IQ captures
When a band only gives noise, record exactly what the dongle delivers and look at the numbers instead of guessing: `wave-scanner capture --freq 145.5,446.1 --gain auto,20,40 --secs 2`. Each capture is a .cu8 file (the dongle's raw unsigned 8-bit I/Q, readable by GQRX, SDR++, inspectrum or numpy), a .json with the tuning (frequency, gain, sample rate, ppm, time), a .txt report and a .png spectrum + waterfall. `wave-scanner iq-analyse file.cu8` reads one again.
- RMS level: how many of the 256 ADC steps the noise uses. Below ~3 the converter only sees a few bits (gain far too low or no antenna signal); 8–40 is healthy; near 0/255 it clips.
- Clipping: samples stuck at 0 or 255 — overload; lower the gain.
- Noise floor and carriers: what stands out of the noise, with its width. Evenly spaced narrow carriers are interference (USB, power supplies, the 28.8 MHz clock), not stations.
- DC spike: the receiver's own leak at the exact centre; the app always tunes channels off-centre.
```mermaid
flowchart LR
  CAP[capture] --> CU8[(.cu8 raw I/Q)]
  CAP --> JSON[(.json tuning)]
  CU8 --> AN[analyse: levels, clipping,<br>spectrum, carriers]
  AN --> TXT[.txt verdict]
  AN --> PNG[.png spectrum + waterfall]
```
## Survey
`wave-scanner survey` tours everything worth receiving around Madrid by itself — ADS-B, ACARS, airband voice, PMR446, 2 m and 70 cm ham, APRS, marine, the DMR/POCSAG hunt, ISM sensors and FM broadcast — with auto-record on, and writes report.md (and report.json) in ~/wave-scanner-data/survey/: what you can listen to (with the WAV files), read (decoded messages) and see (aircraft, sensors), plus a raw IQ health check of every band. `--list` shows the targets, `--only airband,pmr` picks some, `--scale 0.3` makes it quicker, `--gain 35` fixes the gain.
```mermaid
flowchart LR
  PLAN[target list] --> T{next target}
  T --> IQ[0.5 s raw IQ<br>health capture]
  IQ --> RUN[run the mode<br>for its time]
  RUN --> H[collect findings:<br>recordings, messages,<br>aircraft, sensors]
  H --> T
  H --> REP[(report.md + report.json)]
```

# Internet use and offline
- Needs internet: map tiles (radar background), adsbdb.com aircraft details/photos/routes, Celestrak orbit updates.
- Works offline: everything that receives and decodes radio (all modes), the built-in fallback orbits, cached map tiles and cached aircraft lookups.
- To go fully offline: ADS-B page → OFFLINE DATA → download a map pack and the aircraft database, then untick online lookups. Orbits: refresh while online every week or so; the cache keeps working offline (accuracy slowly degrades).

# Legal note (Spain / EU)
Receiving radio is generally allowed, and broadcast, amateur, ADS-B, AIS and satellite signals are meant for everyone. Private communications (business radio, pagers, police/emergency, phone calls) are protected by the secrecy of communications: don't record, share, publish or act on what you overhear. Never transmit. When in doubt, check the current rules (Ley General de Telecomunicaciones).

# Glossary
- AOS / TCA / LOS: acquisition of signal (satellite rises), time of closest approach (highest), loss of signal (sets).
- CNR / SNR: carrier/signal to noise ratio, in dB — how far a signal stands above the noise.
- CRC: checksum that detects corrupted messages.
- Constellation (IQ plot): each received symbol drawn as a dot; clean digital signals form tight clusters.
- Decimation: reducing the sample rate after filtering to a narrower band.
- Demodulation: extracting the information (audio or bits) from a modulated wave.
- Doppler: frequency shift caused by motion (satellites, aircraft).
- FFT: fast Fourier transform, turns samples over time into strength per frequency.
- ICAO address: unique 24-bit transponder id of an aircraft.
- I/Q: in-phase and quadrature samples, the complex numbers an SDR delivers.
- Multiplex: several TV/radio channels sharing one transmitter frequency.
- NCO: numerically controlled oscillator, the software mixer that shifts frequencies.
- PPM: parts per million (frequency error) — or pulse position modulation (ADS-B).
- Squelch: mutes audio when there is no signal.
- TLE: two-line element set, the published description of a satellite orbit.
- Waterfall: spectrum history, newest line at the top.
