# Tejp — 8-track portastudio for macOS

A minimal multitrack tape recorder. You listen to the music instead of looking at it:
no waveforms, no timeline, just a tape counter and the transport.
The look and workflow take inspiration from vintage multitrack tape machines
(Tascam portastudios and 8-tracks, Studer studio decks), without copying any of them.

Status: draft. Open decisions are listed at the end.

## Principles

- **Low latency and rock-solid playback.** No memory allocation, locks or file I/O
  on the audio thread. Disk streaming runs on its own threads, connected by
  lock-free ring buffers.
- **Minimal display.** Tape counter, transport state, track status, and an input
  level meter for each armed track only (to avoid clipped takes), one line
  per armed track. The locate-point line only shows once a point is set.
- **Keyboard driven, latching transport.** Transport keys latch like a real deck:
  press fast forward and it winds until you press stop or another transport key.
  The stop key (`.`) stops; pressed again on a stopped tape it returns to where
  play last started, and once more to L (the song start).
- **Track info (Enter).** Since there are no waveforms, a panel shows where the
  tape has audio: one lane per track over the whole song (█ audio, · free) with
  L, R, the locate points and the counter marked, then the selected track's regions (merged takes)
  and whether the counter is on audio ("recording here replaces it") or free
  tape (and until when). ↑ ↓ change track, Enter / Esc close.
- **Panels take every key.** While one is open (settings, track info, share,
  phone remote, keys, a name), no key reaches the song underneath. Playback
  goes on, and remotes keep working.
- **Settings page (`,`).** ↑ ↓ choose a row, ← → change it, Esc closes.
  A new audio device or buffer size reopens the song with the tape where it
  stood, and the page still open. Preferences are
  for all songs and saved in the config (`~/Library/Application
  Support/Tejp/config.json`): highlight color and counter color (one of the
  theme's ANSI colors or its text color), wind sound and scrub sound volume
  (off, −30 to 0 dB, default −10), scrub speed (1× to 6×, default 2×). Song
  settings are saved in the song: tape saturation and monitor mode.
- **Sections and a keys legend.** ↑ ↓ move focus round the counter, the mixer
  and the transport, wrapping at both ends (focus starts on the transport); ← →
  choose a track in the mixer and nudge the tape ½ second on the counter. A
  nudge winds at a steady 2× with the wind sound (brighter when slow), like
  scrubbing, so you hear where a beat starts; nudges add up. Shift +
  arrows change the value under them: in the mixer ⇧↑ ⇧↓ level ±1 dB and ⇧← ⇧→
  pan ±10% (with option too, ⇧⌥: ±0.1 dB and ±1%); on the counter ⇧← ⇧→ locate to the previous / next marker (zero,
  L, R, locate points; during a locate it counts from where the tape is heading,
  so quick presses step on). A legend under the mixer always lists the focused section's keys,
  grouped in columns by what they do (play / record / song; track / level and
  pan / routing; move / locate / song and app). The
  counter and mixer boxes turn blue with focus; the transport has no box, and
  its keys are pressed with their shortcuts, shown under each key.
  Focus never disables a key: every shortcut works anywhere, at any time (set
  L while recording, etc.).
  `+` / `-` trim the level ±0.1 dB. `*` records and `0` stops (stopped: return
  to zero), so the numeric keypad works as a transport.
- **Works with built-in audio and with external interfaces.** The built-in mic and
  output handle quick demos; the main target is a multichannel interface
  (for example a MOTU 8pre).
- **Follows the terminal's theme.** The UI uses only the 16 ANSI colors, the
  theme's default text and background, dimming and reverse video, so it stays
  readable in light and dark themes. Red, yellow and green keep their meaning
  (recording, warnings, levels).
- **Engine and UI are separate.** The terminal UI is the first front end of several.

## v1 features

### Tracks and recording
- 8 mono tracks. Neighbouring tracks (1–2, 3–4, 5–6, 7–8) can be linked into a
  **stereo track** (`k`): still two mono takes on tape, but one strip in the
  mixer with one fader, pan, mute, solo and arm, recording two inputs side by
  side. Its pan moves the stereo picture: centered, the tracks are hard left and
  right; panned, the picture moves over and narrows against the side. Unlinked,
  each track keeps the pan it was heard at. The link is saved in the song.
- Each track has an **arm** switch (safe / armed), as on a tape machine. An armed
  track records when the transport is in record. Its record lamp is off (`○`) when
  safe, blinks red (`●`) when armed, and is steady red while recording.
- **Multitrack recording:** arm switches are independent (checkboxes, not radio
  buttons). Every armed track records at once, each from its own input, while
  the others play back. Takes recorded in one go form a **pass**; undo removes
  the whole pass. `A` disarms every track.
- **Input routing:** choose which interface input feeds each track. A new song
  gets them in order: input 1 on track 1, 2 on 2 and so on, starting over when
  there are fewer inputs than tracks. Only the input device's own count, not the
  computer's sound. Until its first take a song follows a change of device,
  unless inputs were chosen by hand.
- **Computer sound** (settings, per Mac, off by default; macOS 14.2+): a Core
  Audio process tap of everything the computer plays except Tejp, added to
  Tejp's private aggregate device as two more inputs (always the last two), so
  a stereo track can record a song from a music app or a video to practise
  along with. These inputs are never monitored, whatever the monitor switch
  says: the sound is heard already, and playing it again would double it (and,
  were Tejp not left out of the tap, feed back). The tap runs at 48 kHz,
  and Core Audio doesn't convert it: in a song at another rate it would fail
  all inputs, so the song opens without it, with a warning. The level check advises
  turning the playing app up or down.
- **Level check** (`g`): play for 5 seconds as hard as in a real take. Tejp keeps
  the loudest peak of each armed input and aims for peaks around −10 dBFS (good
  between −16 and −6). When macOS exposes the input's gain (the built-in mic,
  some interfaces), Tejp sets it. Otherwise, or past the end of the gain range,
  it says what to turn: "Decrease input 1 gain by 4.5 dB to avoid clipping".
  A clipped input has an unknown true level, so the advice is to lower it at
  least 6 dB and check again. Tejp never scales recorded audio to fix the gain:
  once the converter clips, no digital gain can repair it.
- **Monitoring** (`o`, shown as MON under the input meters), on or off:
  - *Off* (the default): armed tracks' inputs are not heard through Tejp, since
    the round trip through the computer lags; use the interface's direct
    monitoring.
  - *On:* armed tracks play their input while stopped or recording.
  - Either way, an armed track that is recording never plays what was on it:
    from the punch-in it is silent (off) or its input (on). While playing, armed
    tracks play their tape, to hear where to punch in.
- **Latency compensation:** recordings are shifted by the measured round-trip
  latency so overdubs line up. Default comes from the device's reported latency;
  an optional loopback calibration measures it exactly.
- **Undo the last take:** recording feels destructive, but the previous take is
  kept so it can be restored. Undo removes every track recorded in the last pass.

### Audio files
- **WAV, 24-bit integer PCM, mono, one file per take.** Lossless, readable by every
  DAW and editor, and plays in Finder/Quick Look.
- Sample rate is chosen when a project is created and is fixed for it
  (44.1 / 48 / 96 kHz, depending on the device).
- Crash safety: the WAV header is rewritten regularly while recording (every
  second or so), so a crash loses at most the last moment of the take. A recovery
  step repairs any file whose header is still out of date.

### Mixer
- Per track: volume, pan, mute, solo.
- Master stereo bus with volume.
- Constant-power pan law (−3 dB at center).
- **Tape saturation** for the whole song, on the settings page: off → light →
  hot → distorted (saved in
  the song; new and older songs start on light). Each track's playback goes
  through it before the fader, so how hard a take hits the tape depends on its
  recorded level, as on a real machine; the files stay clean. The model
  (tape-core `tape.rs`): record pre-emphasis (high shelf above 3 kHz), a soft
  asymmetric curve at 2× oversampling, play de-emphasis, a head bump near
  65 Hz, a slight high roll-off, a DC blocker. Quiet material passes at unity.
  Light and hot are meant to be subtle: at the level check's −10 dBFS target
  light squashes about 0.3 dB, hot 0.6 dB and distorted 1.6 dB (at −6 dBFS:
  0.7, 1.4 and 3.4 dB), loud highs more. No noise, wow or flutter. Exports go
  through it too (stems for a DAW included). It costs about 3% of one core for
  8 tracks and delays playback by 15 frames (0.3 ms) while on.
- Smoothed parameter changes (no zipper noise).

- Each track can have a **name** of up to 7 characters (such as "El.Bass"), shown
  under its number in the mixer and saved in the song. Press `n` on a track to
  type it; Enter saves, an empty name clears it, Esc cancels. Audio files stay
  named by track number (`take-0003-t2.wav`), so renaming never touches them.

### Transport
- Latching play, stop, record, rewind, fast forward.
- Record is entered as on a deck: record + play (or punch into record while playing).
- Wind speed for rewind and fast forward: fixed, for example 10× (configurable later).
- Return to zero.
- Locate points: set and recall four memory positions (like an auto-locator).
- **L and R markers** mark where the song starts and ends; every export covers
  L to R. `<` sets L at the current position and `>` sets R; pressing it again at
  the same position clears it. Without markers L is the start of the tape and R
  is where the last audio ends. L must be before R. `l l` and `l r` go to them.
  Both are saved in the song and shown in the counter box (dimmed when automatic).
  When a new song's first take is done (as it asks for the song's name), L is
  set 0.1 s before the first sound and R where the last sound ends, so the
  count-in and the silence after are left out. Sound is anything peaking above
  −40 dBFS in 10 ms windows, on any track; quieter is the recording's noise.
  The song is sound that goes on: L's first sound is followed by sound in at
  least half of the next 0.25 s and of the next 1 s, and R's last sound is
  preceded by the same. Clicks, a cable going in or sticks counting in are
  short bursts with silence between, so they are left out.
  Markers already set are kept, and a take with no such sound sets none.
  `L a` does the same at any time, replacing L and R already set.
- Wind (rewind / fast forward) accelerates like a tape transport: it starts slow
  and speeds up to about 30× while held latched.
- **Wind sound.** While winding you hear the tape go by, as with the heads
  against the tape on a studio machine: the music around the moving position,
  sped up (higher pitch the faster it goes, from 2× for a nudge to 12×),
  muffled more the faster it goes, and about 10 dB down,
  through the faders, mutes and pan. The reader thread makes short grains of it
  ahead of the audio thread; tracks without audio there stay silent.
- **Locating winds there, quickly.** Return to zero, locate points, L and R and
  the stop key's returns wind to the spot instead of jumping: the counter runs,
  REW or FF lights, the wind sound plays, and the tape speeds up and brakes. It
  takes a twentieth of the distance, between 0.3 s and 1 s; hops under 50 ms
  just jump. Playing plays on after it. Stop halts it where it is, a wind key
  turns it into a normal wind, and the stop key during a locate steps on to the
  next return (play start, then L).
- **MIDI remote (MMC).** Tejp listens for MIDI Machine Control on every MIDI
  input (an interface's MIDI in, USB controllers, network MIDI), with no setup,
  and picks up devices plugged in later. Each command works like its key: stop
  (stepping back through its returns like `.`), play, deferred play, pause
  (toggles play), rewind, fast forward, record strobe and record exit (punch in
  and out), locate to a time code, and locate to GP0–GP3 = locate points 1–4.
  Remote record (MIDI and phone) is on by default; turned off, record presses
  are ignored so a stray one can't punch in. Both are switched in settings, which also lists the MIDI inputs heard. CoreMIDI is
  bound by hand with calls from Mac OS X 10.0, so it runs on Yosemite.
  `cargo run -p tape-engine --example mmc -- play` sends MMC without hardware.
- **Phone remote.** `w` opens its panel; `s` there turns it on and shows a QR
  code (opening the panel alone starts nothing); the phone's camera opens
  a page served by Tejp itself (no app, no internet) with the counter, play,
  stop, wind, RTZ, L, R, locate points 1–4, and record / punch out when remote
  record is allowed. The page polls the status a few times a second and runs
  the counter smoothly in between (and asks only every 2 s while the phone's
  screen is off). The server runs from `s` until `s` again or quit, on port
  7474 (or the next free one up to 7484); the info line shows PHONE meanwhile.
  It sleeps until a phone connects and the status is only prepared while one is. Every request but the page needs a secret that is in the QR code; it
  is kept in the config, so a saved page keeps working while the address stays.
  Phone and Mac must share a network. Without Wi-Fi, `n` in the panel makes the
  Mac's own open Wi-Fi network “Tejp” (computer-to-computer, self-assigned
  169.254 addresses): macOS 10.15 and earlier only; on newer macOS the panel
  says so and suggests letting the Mac join the phone's hotspot. `n` also turns
  the remote on. Stopping it (`n` or `s` again, or quitting) lets the Mac rejoin
  its usual Wi-Fi.
- **Remotes cost nothing until used.** None of the remote code runs on the
  audio thread: commands go through the engine's queue like keys. MIDI runs
  only while it is on in settings, and its thread sleeps until a device comes
  or goes; the phone remote runs only after `s`.
- When play starts after a jump, the transport waits a moment until the tracks are
  cued (like a capstan spinning up) before the counter starts moving.

### Tape counter
- Format **MM:SS:mmm** (minutes, seconds, milliseconds), always zero-padded so the
  digits never shift: `00:00:000` … `99:59:999`.
- This is the minutes:seconds clock DAWs use for audio. (SMPTE timecode,
  HH:MM:SS:FF, counts video frames and is only needed for syncing to picture.)
- An optional 000–999 counter mode is a later idea.

### Export
`e` then a letter exports the song from L to R, faster than real time. Pressing
`e` twice does the usual thing:
- `e` **mix, WAV + MP3**: the master bus, with the current faders, pans, mutes
  and solos, to a stereo 24-bit WAV at the song's rate,
  `mixdown/mixdown-NNN.wav`, plus `mixdown/mixdown-NNN.mp3`: 320 kbps constant
  bit rate, joint stereo, LAME at its best quality setting, the song name as its
  title. Songs above 48 kHz are resampled to 48 kHz for the MP3.
- `w` **mix, WAV only**.
- `m` **mix, MP3 only**.
- `t` **stems for a DAW**: one 24-bit WAV per track (stereo for a stereo track) in
  `stems/stems-NNN/`, named by number and name (`02 El.Bass.wav`,
  `03 Track 3.wav`). Unprocessed (no fader, pan, mute or solo), all starting at
  L and the same length, with silence where nothing is recorded, so they line up
  when dropped into a DAW at the same point. Tracks with no audio between L and R
  are left out. Samples are written exactly as recorded.

### Sharing

- `e s` shares the song as a listening link: L–R mixed to a 320 kbps MP3
  (tape processing included, no WAV), uploaded to the user's own share server
  (`web/`, a Vercel app) on a thread of its own. The panel shows progress,
  then the link (also as a QR code, and copied) and the song's password.
- Before mixing, Tejp asks for the password: the song's own when it has been
  shared, else the last one used (kept in the config), so a band can have one
  password for all its songs. At least 6 characters; case, spaces and dashes
  don't matter. A new password signs out devices that knew the old one.
- Every song shared with one password is a band: the server derives the
  band's ID from the password (scrypt, salted with its secret) and answers
  each upload with the band page's link (`/b/<id>`). The panel leads with
  it: its QR code, copied, then the password and the song's own link (`c`
  copies the other link). The band page asks for the password once, lists
  the band's songs newest first, and its cookie opens each of them; a song's
  password opens the band page too, and the player links to it ("all
  songs"). Re-sharing with another password moves the song to that band.
- Sharing mixes to `mixdown/share.mp3`, replaced each time (`e m` keeps
  numbered mixdowns). `share.json` keeps a fingerprint of the shared mix:
  the takes, the mixer (levels, pans, mutes, solos, master), the tape mode,
  L–R and the title. Sharing again with the same fingerprint, server and
  password skips mixing and uploading and shows the links at once ("up to
  date").
- The listening page (`/s/<id>`) is named after the song before the
  password (title, heading, link preview); only the mix is protected.
- The server keeps only the password's hash; a
  correct password earns a signed cookie for that song only; the MP3 lives in
  a private S3-compatible bucket and is handed out as a link that expires.
  Tejp uploads straight to the bucket with a signed link, so size limits of
  serverless functions don't apply; the link takes only an MP3 of the size
  Tejp announced.
- Cost limits on the server: 100 MB a mix and 9 GB in all (R2's free tier),
  both adjustable; requests without a valid pass are refused before storage
  is read. Tejp shows the server's reason when it refuses (too large, full,
  password too short).
- The config file, which holds the upload key, is readable by its user only.
- The song remembers its link in `share.json`: sharing again puts the new mix
  behind the same link. A song the server no longer has gets a
  new link.
- `tejp --share-server URL` sets the server and asks for its upload key
  (hidden); `off` forgets it. HTTPS uses rustls with its own root
  certificates, so old macOS with an outdated certificate store works too.
- Tejp doesn't quit while an upload is running.

### Projects
- One folder per song: track audio files plus a small JSON session file
  (sample rate, mixer state, locate points, take history).
- Songs live in a **songs folder** (default `~/Music/Tejp`). The first time Tejp
  starts it asks where that folder should be: Enter accepts the default, or type
  another path. Change it later with `--songs-dir`.
- Tejp was called Tape until 0.7. On start it renames Tape's settings folder
  (`~/Library/Application Support/Tape`) and, if it was the songs folder,
  `~/Music/Tape` to the new names, unless something is there already, and
  says so in the song picker. The share server's settings (`TAPE_*`) and
  cookie names keep their names, so nothing on the server changes.
- `tejp` with no argument opens the **song picker**: every song in the songs
  folder, most recently changed first, with its length, when it changed, its size
  on disk (the whole folder, takes and exports included) and how much of that is
  unused takes. A total line sums all songs. Keys: ↑↓ choose, Enter open, `n` new
  song, `p` purge, `r` refresh, `q` quit. Leaving a song with `q` returns to the
  picker; Ctrl-C leaves Tejp.
- `tape <name>` opens or creates a song in the songs folder; anything with a `/`
  is a path to a song folder anywhere.
- **No take is deleted while you work.** Undo and recording over a take keep the
  old file. Takes that are never heard are **unused**: undone, too short to keep,
  or completely recorded over by newer takes on the same track (a take still heard
  anywhere, even for a moment, is kept). **Purge** gets rid of a song's unused takes after a y/n question
  that names how many and how big: they go to the Trash, or, when the song is on
  a drive without a usable Trash, are deleted for good (the question says so).
  Recorded-over takes are also taken off the song, so undoing the take on top
  afterwards leaves silence there instead of bringing the old take back.
  Takes waiting for crash recovery and exports are never purged.

### Audio devices
- Works with the built-in input and output. On Macs these are two separate devices;
  the app combines them (a private aggregate device with drift correction, created
  by the app) so they share one clock.
- Works with a single external interface for both input and output (preferred).
- Pick the device and buffer size from the app; the choice is remembered.
- Warn when the output is a Bluetooth device (high latency).

## Terminal UI

A single screen, no scrolling: a title line (TAPE and the song name), an info line
(sample rate, device, buffer, latency, tape), then three zones:
**counter at the top, mixer in the middle, transport at the bottom.** Layout at
80×40:

```
 TAPE   my-song
 48.0 kHz · 24-bit · MOTU 8pre · buf 128 · rt 7.9 ms · MON auto
╭──────────────────────────────────────────────────────────────────────────────╮
│                       ███ ███   ███ ███   ███ ███ ███                        │
│                       █ █ █ █ ▀ █ █ █ █ ▀ █ █ █ █ █ █                        │
│                       █ █ █ █   █ █ █ █   █ █ █ █ █ █                        │
│                       █ █ █ █ ▀ █ █ █ █ ▀ █ █ █ █ █ █                        │
│                       ███ ███   ███ ███   ███ ███ ███                        │
╰──────────────────────────────────────────────────────────────────────────────╯

         1       2       3       4       5       6       7       8     MASTER
       Drums  El.Bass   Gtr      —       —       —       —       —
  IN    in 1    in 2    in 3    in 4    in 5    in 6    in 7    in 8
  ARM    ○       ○       ●       ○       ○       ○       ○       ○
  +6     │   ▇   │   ╎   │   ╎   │   ╎   │   ╎   │   ╎   │   ▃   │   █  │   ▁╎
         │   █   │   ▇   │   ╎   │   ╎   │   ╎   │   ╎   │   █   │   █  │   █▄
   0    [0]  █  ╶┼╴  █  [0]  ▆  [0]  ╎  [0]  ╎  [0]  ╎  [0]  █  [0]  █ [0]  ██
         │   █   │   █   │   █   │   ▂   │   ╎   │   ╎   │   █   │   █  │   ██
 -10     │   █ [-10] █   │   █   │   █   │   ╎   │   ▁   │   █   │   █  │   ██
         │   █   │   █   │   █   │   █   │   ╎   │   █   │   █   │   █  │   ██
  -∞     │   █   │   █   │   █   │   █   │   ╎   │   █   │   █   │   █  │   ██
  PAN ───┃─── ───┃─── ┃──┼─── ───┼─┃─ ───┃─── ───┃─── ───┃─── ───┃───
         C       C      L100    R50      C       C       C       C
        M  S    M  S    M  S    M  S    M  S    M  S    M  S    M  S

  IN  in 3 → 3  ▕████████████··················▏  -18.0 dB
  LOC 1 --:--:---   2 --:--:---   3 --:--:---   4 --:--:---

   ◀◀ REW    ▶ PLAY    ■ STOP    ▶▶ FF    ● REC    0 RTZ      ← lit = latched
  status messages / key hints                                  ? = keys
```

- Large digits for the counter (drawn with block characters). In terminals shorter
  than 28 rows the counter becomes a single letter-spaced line so the faders keep room.
- **Channel strips like a console, drawn as a caricature:** a short vertical fader
  with a level meter beside it. The handle *is* the value (`[0]`, `[+1]`, `[-12]`,
  `[OFF]`), so every 1 dB step shows even when the handle stays on the same row.
  The fader has a console-style taper (most travel around unity, +6 dB at the top,
  off at the bottom), a 0 dB tick `╶┼╴` and a dB scale on the left. Fader height
  grows with the terminal from 3 to 9 rows.
- **Selection** is shown only by the inverted track number (and the selected
  fader handle); there is no column background.
- **Meters:** each channel shows its level after the fader (before pan), from
  −48 dBFS to 0 dBFS, green / yellow above −12 / red above −3, with smooth tops
  (eighth blocks). The master shows left and right. Muted channels read empty.
- **Pan** is shown as a marker on a short line (`───┃───`, center tick `┼`) with
  the value below it (C, L30, R100).
- Keys use only letters, digits, arrows, Space and Enter, so they work the same on
  Swedish and US keyboards.
- Lamps rather than text where possible: record lamps (blinking red when armed,
  steady while recording), latched
  transport key lit.
- Key map shown on demand (`?`), not permanently.
- Redraws at a modest rate (about 30 fps), independently of the audio thread.

## Architecture

A Cargo workspace with the engine split from the front ends. Every front end talks to
the engine only through one **control protocol**: commands in, state and events out.

```
 tape-core      Pure Rust. No OS or audio-API dependencies; compiles to wasm32.
                Track/segment model, mixer, transport, DSP, the control protocol
                (Command / Event / StateSnapshot types, serde-serializable).

 tape-engine    The macOS host. Core Audio I/O (duplex callback), aggregate device
                setup, disk streaming threads, WAV reading/writing, project folders,
                latency calibration. Runs tape-core on the audio thread.

 tape-tui       The terminal front end (ratatui + crossterm). Sends commands,
                draws state snapshots. Holds no audio logic.
```

**Tejp.app** is tape-tui built with its `window` feature (`make app`), for the studio
iMac, where no good terminal runs. The screens are the same ratatui cells;
`window.rs` paints them in a plain AppKit view and turns key presses into the
events a terminal gives. `screen.rs` chooses between the two when compiling, so the
terminal build has none of it. It must never be what starts the fan: no timers, no
GPU code, only changed cells are painted, nothing at all while the window can't be
seen, and 20 frames a second by default.

Later front ends reuse the same protocol:
- **tape-app:** a native macOS .app with a graphical UI, embedding tape-engine.
- **tape-web:** tape-core compiled to WebAssembly running in an AudioWorklet, driven
  by a JavaScript controller. The browser host replaces tape-engine (Web Audio
  instead of Core Audio, browser storage instead of folders). Expect higher latency
  than native.
- **Remote control:** the protocol can also be carried over a socket (for example
  WebSocket or OSC), so a browser page or a MIDI bridge can drive the native engine.

Rules that keep this split possible:
- tape-core has no file, thread or Core Audio code; the host supplies audio buffers
  and file streams through traits.
- Communication between threads uses lock-free queues and atomics.
- UI state is always derived from engine snapshots; the UI never owns the truth.

## Build and install

- Build from the project root with one command:

  ```
  make
  ```

  This builds release binaries for Apple Silicon and Intel, combines them into one
  universal binary with `lipo`, ad-hoc signs it, and writes `dist/tape` plus
  `dist/INSTALL.txt`.
- When the build finishes it prints the install notes, including:
  - copying `dist/tape` to `/usr/local/bin` (or `~/bin`),
  - removing the quarantine flag if the file arrived by download or AirDrop:
    `xattr -d com.apple.quarantine tape`,
  - approving the microphone prompt for Terminal on first run.
- `make install` copies the binary into place on the current Mac and clears the
  quarantine flag.
- The minimum macOS version is set at build time so the binary runs on the older
  studio iMac, which runs OS X 10.10 Yosemite. Current Rust supports macOS 10.12
  and up; the only newer system function its standard library uses is
  `clock_gettime`, which `crates/tape-tui/src/compat.rs` provides (it calls the
  system's when there is one). The Makefile checks that the Intel slice no
  longer imports it, then lowers the slice's minimum version to 10.10 with
  `vtool`. The Apple Silicon slice needs macOS 11.
- Rust's Intel baseline uses SSE4.1, so Intel Macs from 2008 on (Penryn or
  newer). A 2007 iMac (Merom) would stop with an illegal instruction.

## Designed for later (not in v1)

- **Storage model:** each track is stored as a list of audio segments, even though
  the UI behaves like a continuous tape. This makes punch-in, undo and bouncing cheap.
  (v1 already uses this model internally.)
- **Automatic punch in/out:** pre-roll, punch points, short crossfades (a few ms)
  at the boundaries.
- **Effects:** per-track insert slots (empty in v1) before the fader, plus aux sends
  to shared effects (reverb, delay) returning to the master bus.
  Planned built-in effects: compressor, EQ, delay, reverb.
- Bounce / ping-pong tracks onto a free track.
- Varispeed (speed and pitch together, like tape).
- MIDI controller for faders (transport is done: MMC).
- 000–999 tape counter display mode.
- Graphical .app front end and browser/WebAssembly front end (see Architecture).

## Technology

- Language: **Rust**.
- Audio: Core Audio through Rust bindings (`coreaudio-rs` / `objc2-core-audio`),
  not `cpal`, so input and output arrive in one duplex callback.
- Files: WAV through `hound` or a small custom writer.
- Threads: `rtrb` ring buffers and atomics; `assert_no_alloc` in debug builds.
- UI: `ratatui` + `crossterm`.
- Targets: Apple Silicon and Intel Macs (universal binary).
- Distribution: personal use on the author's own Macs; no paid signing or
  notarization.

## Open decisions

- The studio iMac runs OS X 10.10 Yosemite (decided: the build targets 10.10, see
  Build and install). It is a late 2008 iMac, 3.06 GHz Core 2 Duo (Penryn, so
  SSE4.1 is there) with 8 GB: new enough. Not yet tried on it.
- MOTU 8pre model and connection (FireWire vs USB). The original FireWire 8pre
  works on the studio iMac but not on macOS 26 and later, which dropped FireWire.
