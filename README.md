# Tejp

Tejp (Swedish for tape) was called Tape until 0.7. Its
first start moves Tape's settings, and songs in `~/Music/Tape`, to the new
names.

An 8-track tape recorder for the terminal. See [SPEC.md](SPEC.md) for the design.

![Recording a vocal: the counter, eight tracks with faders and meters, and the transport keys](docs/recording.png)

Tejp takes its colors from your terminal's theme. Above, Ghostty's default;
here it is in some others:

| Mixing · iTerm2 Default | Songs and albums · Catppuccin Mocha |
|---|---|
| ![The mixer with a track selected, playing](docs/mixing.png) | ![The song list with an album open](docs/songs.png) |
| **Track info · Tokyo Night** | **Settings · Gruvbox Dark** |
| ![Where each track has audio, and the takes of one](docs/track.png) | ![The settings page](docs/settings.png) |
| **Sharing a song · Dracula** | **The [phone remote](#phone-remote)** |
| ![A shared song's QR code, band page and link](docs/share.png) | <img src="docs/phone.png" width="270" alt="The phone remote while playing: counter, song map, locate points, tracks, a strip to drag and the transport keys"> |

## Install

For Apple Silicon and Intel Macs (2008 or later) on OS X 10.10 Yosemite or
newer. In Terminal:

```bash
curl -fsSL https://github.com/johanneshighspirits/tape/releases/latest/download/tejp-macos.tar.gz | tar -xz -C /tmp tejp && sudo install -d /usr/local/bin && sudo install -m 755 /tmp/tejp /usr/local/bin/tejp
```

Then run `tejp`. Or download `tejp-macos.tar.gz` from
[Releases](https://github.com/johanneshighspirits/tape/releases) and follow the
`INSTALL.txt` inside.

To get a newer Tejp later, run `tejp upgrade` (`sudo tejp upgrade` if it was
installed with sudo, as above). It downloads the latest release, checks it,
and puts it in place of the old one. Once a day Tejp checks for a new release
in the background and mentions it in the song list.

## Try the dev build

```bash
cargo run --bin tejp
```

The first time, Tejp asks where to keep songs (Enter accepts `~/Music/Tejp`).
Then it opens straight into a song: the one you had open last time, or with no
songs yet a new "Untitled" with track 1 armed, so `r` starts recording. When the
first take of an untitled song stops, Tejp asks what the song is called. In
Finder, the songs folder and every song folder Tejp opens wear its icon (made
from `assets/icon.svg` by `scripts/make-icon.sh`).

`q` in a song opens the song picker: choose a song with ↑↓ and Enter, `n` opens a
new "Untitled" ready to record (named after its first take, like the first time), `N` renames one (`N` in a song does too), `d` moves a song's whole folder (audio included) to the Trash, and `p`
purges takes a song no longer uses. Sizes in the list cover the
whole song folder; UNUSED is what a purge would free.

Songs can be kept in albums. Name a song `revolver/taxman`, after its first take
or with `N`, and it goes in the album "revolver", which is made if it isn't
there; tab completes an album's name, and `revolver/` alone keeps the song's own
name. An album is a folder in the songs folder and is gone with its last song.
A shared song shows ● and how many mixes of it are on the share server ("gone"
if it was deleted there). In the song picker:

| Key | |
|---|---|
| → / l | open an album, then go into it |
| ← / h | from a song up to its album, then close it |
| Enter | open the song, or open / close the album |
| / | find: type words from the song's or album's name, ↑ ↓ choose, Enter opens, Esc shows every song |
| m | move the song: type an album, new or not, or choose one with ↑ ↓ |
| s | share: the same panel as `e s` in the song, without opening it |
| N | rename: `album/song` moves it, just `song` takes it out of its album; on an album, the album itself |
| n, i | new song or import, in the album the cursor is in |
| j k, g G, ctrl-d ctrl-u | down and up, first and last, ten at a time |

`i` imports a song from another program: pick audio files, or a folder of
stems, in the Mac's file window (up to 8 tracks; WAV, AIFF, CAF, MP3, M4A and
FLAC). Each file becomes a track that starts at the top of the tape; a stereo
file becomes a stereo track on a pair (1–2, 3–4, 5–6 or 7–8), and so do two
files named "… L" and "… R". The song is named after the file when you pick
one, and after the folder for several (change it before importing). Track
names come from the file names: track numbers, the song name repeated in every
file and words like "Stem" or "120bpm" are dropped, and long names get the usual
studio short forms ("Lead Vocal" → LdVox, "Overheads" → OH). Stems at 44.1 or
48 kHz keep their rate; others are converted.

To open a song directly, name it: `cargo run --bin tejp -- my-song` opens or
creates `my-song` in the songs folder, and `my-album/my-song` one in an album.
Anything else with a `/` is a path (`./somewhere/my-song`).

Each song is a folder: `session.json`, every take in `audio/` as a 24-bit WAV,
and exports in `mixdown/` and `stems/`. Copy, rename or delete songs in Finder.

The first time, macOS asks whether your terminal may use the microphone. Allow it.
Until you answer, Tejp waits at startup.

### Record what the computer plays

To practise along with a song from a music app or a video: turn on **Computer
sound** in settings (`,`, macOS 14.2 or later). The audio restarts with two
more inputs carrying everything other apps play (Tejp's own playback is left
out). Make a stereo track (`k`), press `i` until it says `computer`, arm it
and record while the song plays in the other app. Then play it back and record
your instrument on top. The computer's inputs are never monitored, even with
`o` on: you hear the app already. macOS has to let your terminal record the
computer's audio, or the take is silent (Tejp warns when it can't). Terminals
that can ask do so the first time; others, such as iTerm2, never ask: add the
terminal by hand with `+` under System Settings › Privacy & Security › Screen &
System Audio Recording › System Audio Recording Only, then reopen the song.

Useful flags:

```bash
cargo run --bin tejp -- --list-devices
cargo run --bin tejp -- my-song --input 1 --output 2 --buffer 128
cargo run --bin tejp -- --songs-dir ~/Music/Tejp
```

The songs folder and device and buffer choices are remembered in
`~/Library/Application Support/Tejp/config.json`.

Press `?` in the app for all keys. The essentials:

The screen has three sections: counter, mixer and transport. ↑ / ↓ move
between them (Tejp starts on the transport) and ← / → choose a track in the
mixer. Under the mixer a legend always shows the keys for the section you are
in, a column for each kind of thing (playing, recording, locating, ...). Transport keys are pressed with their shortcuts, shown under each key.
Every key works whatever section has focus, so you can set L while recording.

| key | does |
|---|---|
| ↑ ↓ | section: counter / mixer / transport (wraps round) |
| ← → | mixer: choose a track · counter: nudge the tape ½ second, audibly, like scrubbing |
| ⇧ + arrows | change the value under them: mixer ⇧↑ ⇧↓ level ±1 dB (⇧⌥↑ ⇧⌥↓ ±0.1 dB), ⇧← ⇧→ pan ±10 (⇧⌥← ⇧⌥→ ±1); counter ⇧← ⇧→ previous / next marker (zero, L, R, locate points) |
| space | play / stop |
| r / * | record (from stop: record + play; while playing: punch in) |
| p | play (punches out while recording) |
| . | stop where you are; pressed when stopped: back to where play started, then the marker before (L, 1–4, R, zero), and so on back to zero |
| b / f | rewind / fast forward (latching; you hear the tape go by, quietly) |
| 0 | stop; when stopped, return to zero (locating winds there in at most a second; also Home) |
| 1–8 | select track (and focus the mixer); in the mixer → past 8 selects master |
| a | arm / disarm the track (red lamp blinks); arm several to record them together |
| A | disarm all tracks |
| g | level check: play for 5 s, then each armed input's gain is set (if macOS allows) or suggested |
| [ ] | the selected track's input volume on the audio device, before Tejp: lower it if CLIP shows. The level shows on the armed track's input meter line; devices macOS can't change (most interfaces) say "level on the device": use their gain knob |
| n | name the track, e.g. El.Bass (Enter saves, Esc cancels) |
| N | rename the song (when stopped): its folder gets the new name too; `album/song` puts it in an album |
| Enter | track info: where every track has audio, and whether the counter is on free tape (↑ ↓ change track, Esc closes) |
| + / - | fine level ±0.1 dB, as ⇧⌥↑ ⇧⌥↓; z / x pan ±10 (Z / X ±1); m mute; s solo |
| i | input channel for the track (with computer sound on in settings, the last two are what the computer plays: `computer` on a stereo track) |
| k | stereo: the track and its neighbour (1–2, 3–4, 5–6, 7–8) become one stereo track with one fader, pan, mute, solo and arm, recording two inputs side by side; k again makes them two mono tracks |
| o | monitor on / off: hear armed tracks' inputs through Tejp. Off by default (use your interface's direct monitoring, without the delay). A track that is recording never plays what was on it |
| , | settings: highlight and counter colors, wind and scrub sound volume, scrub speed, MIDI remote, screen rate (60, 30, 20 or 12 fps while anything moves; a still screen is never redrawn), performance mode (off, while recording or while playing: about one update a second, the counter in whole seconds (milliseconds held at 000), mixer meters only light up on clipping, input meters a steady green average; keys still answer at once), audio buffer (16–1024 samples: smaller is less delay; changes while stopped), input and output device (macOS default or any device; changes while stopped, and if the song won't open with it, it keeps the old one), computer sound (all songs); tape saturation and monitoring (this song) |
| w | phone remote: `s` in it turns it on and shows a QR code to scan; `n` makes a Wi-Fi network if there is none |
| l 1–4 / L 1–4 | go to / set locate point |
| < / > | set L / R, where the song starts and ends (again clears), as do `L l` / `L r`; `L a` sets both around the sound recorded; `l l` / `l r` go there |
| u | undo the last take (every track recorded in it); as many times as you like, even after closing the song |
| U | redo: put back the take undone last, where it was (until you record a new take or purge) |
| e e / e w / e m / e t / e s | export L–R: mix as WAV + 320 kbps MP3 / WAV only / MP3 only / stems for a DAW (one WAV per track) / share link (MP3 to your server) |
| q | back to the song list, or quit (everything is saved) |

## MIDI remote

Tejp follows **MIDI Machine Control (MMC)** from any MIDI input, such as the
MIDI in on an audio interface: play, stop, pause, rewind, fast forward, locate
to a time and locate points 1–4 (GP0–GP3). Nothing to set up; the settings page
(`,`) lists the inputs it hears. MMC record (punch in and out) works too; turn
off "Remote may record" there if a stray press could punch in. To try it without hardware:

```bash
cargo run -p tape-engine --example mmc -- play
```

## Phone remote

Press `w` for its panel, then `s` to turn it on and show a QR code (nothing
runs until you do; the info line shows PHONE while it's on, `s` turns it off).
Scan it with the phone's camera to get a remote page
with the counter, transport, RTZ, L, R and locate points. Nothing to install,
no internet needed, but the phone and the Mac must be on the same network.
No Wi-Fi in the studio? Press `n` in the panel to make a Wi-Fi network called
“Tejp” on the Mac, join it on the phone, then scan (macOS 10.15 and earlier;
on newer Macs, let the Mac join the phone's hotspot instead). The record and
punch-out buttons disappear when "Remote may record" is off in settings.

## Share a song

`e s` mixes L–R to an MP3 and uploads it to your own share server, which
answers with a link for the band, behind a password you choose (Tejp offers
the last one, so one password can cover all of a band's songs): they listen
on any phone, nobody else can. Songs shared with the same password make up a
band page that lists them all: Tejp shows it as a QR code and copies it, so
the band needs one link and one password, and new songs show up there (`c`
copies the song's own link instead). Sharing the song again updates the same
link. For a song that is shared already, `e s` shows the QR code and links at
once; if the song has changed since, `s` there shares the new mix. `p` there
shares it with another password, and `d` deletes the song from the server: its
link stops working and it leaves the band page. The password shows as dots; tab shows it. Passwords are kept in
`~/Library/Application Support/Tejp`, readable by your user only, and never in
the song folders, so a copied or zipped song doesn't give one away. Deleting a shared song from the song list asks about its link
too. The server is a small Vercel app in
[`web/`](web/README.md), with the songs in a private bucket you choose;
set it up once, then connect Tejp:

```bash
tejp --share-server https://<your-project>.vercel.app
```

## Layout

```
crates/tape-core     platform-independent: protocol, transport, mixer, song model
crates/tape-engine   macOS host: Core Audio, disk streaming, WAV files
crates/tape-tui      the terminal front end (binary: tape)
web                  share server: listening links (Vercel)
```

## Build for another Mac

```bash
rustup target add x86_64-apple-darwin aarch64-apple-darwin
make
```

`make` writes `dist/tejp`, one ad-hoc signed binary for Intel and Apple Silicon
that runs on OS X 10.10 Yosemite and later, plus `dist/INSTALL.txt` with the
install steps. Copy both to the other Mac. `make install` puts it in
`/usr/local/bin` on this Mac (`make install PREFIX=~` for `~/bin`).

To publish a release: raise `version` in `Cargo.toml`, commit and push, then
`make release`. It builds, packs `tejp-macos.tar.gz` with a checksum and
creates the GitHub release `v<version>` with the notes in
`scripts/release-notes.md`.

## License

MIT, see [LICENSE](LICENSE).

## Tests

```bash
cargo test
```

The pictures above are Tejp's own screens with a made-up song. After changing
how it looks, make them again with `scripts/screenshots.py` (needs Google
Chrome and Ghostty).

Engine smoke test on real audio hardware (records two seconds from the default
input with the output muted):

```bash
cargo run -p tape-engine --example smoke -- /tmp/tape-smoke
```
