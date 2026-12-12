# Tape — 8-track portastudio for macOS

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
  level meter for the armed track only (to avoid clipped takes).
- **Keyboard driven, latching transport.** Transport keys latch like a real deck:
  press fast forward and it winds until you press stop or another transport key.
- **Works with built-in audio and with external interfaces.** The built-in mic and
  output handle quick demos; the main target is a multichannel interface
  (for example a MOTU 8pre).
- **Engine and UI are separate.** The terminal UI is the first front end of several.

## v1 features

### Tracks and recording
- 8 mono tracks.
- Each track has a **SAFE / READY** switch, as on a tape machine. A READY track
  records when the transport is in record. Status lamps: READY blinks, REC is solid.
- One track can be READY at a time in v1, while the other tracks play back.
  (The engine must not hard-code this; the limit lives in the UI.)
- **Input routing:** choose which interface input feeds the armed track.
- **Monitoring modes** (from tape machines' input/sync/repro):
  - *Auto:* the armed track monitors its input while recording or stopped, and
    playback otherwise.
  - *Input:* always monitor the input.
  - *Off:* use the interface's direct monitoring instead.
- **Latency compensation:** recordings are shifted by the measured round-trip
  latency so overdubs line up. Default comes from the device's reported latency;
  an optional loopback calibration measures it exactly.
- **Undo the last take:** recording feels destructive, but the previous take is
  kept so it can be restored.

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
- Smoothed parameter changes (no zipper noise).

### Transport
- Latching play, stop, record, rewind, fast forward.
- Record is entered as on a deck: record + play (or punch into record while playing).
- Wind speed for rewind and fast forward: fixed, for example 10× (configurable later).
- Return to zero.
- Locate points: store and recall four memory positions (like an auto-locator).
- Wind (rewind / fast forward) accelerates like a tape transport: it starts slow
  and speeds up to about 30× while held latched. No audio while winding.
- When play starts after a jump, the transport waits a moment until the tracks are
  cued (like a capstan spinning up) before the counter starts moving.

### Tape counter
- Format **MM:SS:mmm** (minutes, seconds, milliseconds), always zero-padded so the
  digits never shift: `00:00:000` … `99:59:999`.
- This is the minutes:seconds clock DAWs use for audio. (SMPTE timecode,
  HH:MM:SS:FF, counts video frames and is only needed for syncing to picture.)
- An optional 000–999 counter mode is a later idea.

### Mixdown
- Bounce the master bus to a stereo WAV file (24-bit, project sample rate).

### Projects
- One folder per song: track audio files plus a small JSON session file
  (sample rate, mixer state, locate points, take history).

### Audio devices
- Works with the built-in input and output. On Macs these are two separate devices;
  the app combines them (a private aggregate device with drift correction, created
  by the app) so they share one clock.
- Works with a single external interface for both input and output (preferred).
- Pick the device and buffer size from the app; the choice is remembered.
- Warn when the output is a Bluetooth device (high latency).

## Terminal UI

A single screen, no scrolling, in three zones: **counter at the top, mixer in the
middle, transport at the bottom.** Rough layout:

```
 TAPE  my-song            48 kHz · MOTU 8pre · buf 128 · rt 7.9 ms · MON auto
 ┌──────────────────────────────────────────────────────────────────────────┐
 │                  ███ ███   ███ ███   ███ ███ ███                          │
 │                  █ █ █ █ █   █ █ █ █ █ █ █ █ █      big counter           │
 │                  ███ ███   ███ ███   ███ ███ ███    MM:SS:mmm             │
 └──────────────────────────────────────────────────────────────────────────┘

        1      2      3      4      5      6      7      8      MASTER
  IN    1      2      3      4      5      6      7      8
  ARM   SAFE   SAFE   REC    SAFE   SAFE   SAFE   SAFE   SAFE
  VOL   +0.0   -3.0   +0.0   -12    ...                         +0.0
        ▮▮▮▮▯  ▮▮▮▯▯  ...                                       ▮▮▮▮▯
  PAN   C      L30    R20    C      ...
        M S    M S    M S    M S    ...

  IN 3 ▕██████████████        ▏ -9 dB          LOC 1 00:00:000  2 01:12:400

   [◀◀ REW]  [▶ PLAY]  [■ STOP]  [▶▶ FF]  [● REC]  [0 RTZ]      ← lit = latched
   status messages                                              ? = keys
```

- Large digits for the counter (drawn with block characters).
- Keys use only letters, digits, arrows, Space and Enter, so they work the same on
  Swedish and US keyboards.
- Lamps rather than text where possible: REC red, READY blinking, latched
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
  studio iMac.

## Designed for later (not in v1)

- **Storage model:** each track is stored as a list of audio segments, even though
  the UI behaves like a continuous tape. This makes punch-in, undo and bouncing cheap.
  (v1 already uses this model internally.)
- **Automatic punch in/out:** pre-roll, punch points, short crossfades (a few ms)
  at the boundaries.
- **Effects:** per-track insert slots (empty in v1) before the fader, plus aux sends
  to shared effects (reverb, delay) returning to the master bus.
  Planned built-in effects: compressor, EQ, delay, reverb.
- Recording a stereo pair onto two tracks.
- Bounce / ping-pong tracks onto a free track.
- Varispeed (speed and pitch together, like tape).
- MIDI controller for transport and faders.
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

- Minimum macOS version: the studio iMac was last updated 5–7 years ago
  (probably macOS 10.14–10.15). Check it on the next studio visit. Rust supports
  Intel Macs back to 10.12, so this is not expected to be a problem.
- MOTU 8pre model and connection (FireWire vs USB). The original FireWire 8pre
  works on the studio iMac but not on macOS 26 and later, which dropped FireWire.
