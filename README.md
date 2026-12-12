# Tape

An 8-track tape recorder for the terminal. See [SPEC.md](SPEC.md) for the design.

## Try the dev build

```bash
cargo run --bin tape -- my-song
```

This opens the song folder `my-song` (or creates it) using the system's default
input and output.

The first time, macOS asks whether your terminal may use the microphone. Allow it.
Until you answer, Tape waits at startup.

Useful flags:

```bash
cargo run --bin tape -- --list-devices
cargo run --bin tape -- my-song --input 1 --output 2 --buffer 128
```

Device and buffer choices are remembered in
`~/Library/Application Support/Tape/config.json`.

Press `?` in the app for all keys. The essentials:

| key | does |
|---|---|
| space | play / stop |
| r | record (from stop: record + play; while playing: punch in) |
| p | play (punches out while recording) |
| b / f | rewind / fast forward (latching) |
| 0 | return to zero |
| 1–8, ← → | select track (→ past 8 selects master) |
| a | arm track for recording (red lamp blinks) |
| ↑ ↓ | level; z / x / c pan; m mute; s solo |
| i | input channel for the track |
| o | monitor mode (auto / input / off) |
| l 1–4 / L 1–4 | go to / store locate point |
| u | undo last take |
| e | mix down to `mixdown/` |
| q | quit (everything is saved) |

## Layout

```
crates/tape-core     platform-independent: protocol, transport, mixer, song model
crates/tape-engine   macOS host: Core Audio, disk streaming, WAV files
crates/tape-tui      the terminal front end (binary: tape)
```

## Tests

```bash
cargo test
```

Engine smoke test on real audio hardware (records two seconds from the default
input with the output muted):

```bash
cargo run -p tape-engine --example smoke -- /tmp/tape-smoke
```
