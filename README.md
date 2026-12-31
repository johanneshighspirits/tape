# Tejp

An 8-track tape recorder for the Mac terminal. Plug in, press `r`, play.

![Recording a vocal: the counter, eight tracks with faders and meters, and the transport keys](docs/recording.png)

## Install

```bash
curl -fsSL https://github.com/johanneshighspirits/tape/releases/latest/download/tejp-macos.tar.gz | tar -xz -C /tmp tejp && sudo install -d /usr/local/bin && sudo install -m 755 /tmp/tejp /usr/local/bin/tejp
```

Then run it, and let the terminal use the microphone when macOS asks:

```bash
tejp
```

Works on Apple Silicon and Intel Macs, from OS X 10.10 on.

**An old Mac without a good terminal?** Get `Tejp.app` instead, the same Tejp in
a window of its own:

```bash
curl -fsSL https://github.com/johanneshighspirits/tape/releases/latest/download/Tejp-app.tar.gz | tar -xz -C /Applications
```

## Record something

The first start opens a new song with track 1 armed.

| Press | |
|---|---|
| `r` | record; `space` stops, then name the song |
| `.` | go back to where you started; `space` plays |
| `A`, `2`, `a` | disarm track 1, choose track 2 and arm it; `r` records it while track 1 plays |
| `u` | undo the last take |
| `e` `e` | export the mix as WAV and MP3 |
| `?` | every key |

## What it does

- **Eight tracks** with faders, pan, mute, solo and stereo pairs, and light tape saturation
- **Punch in and out**, locate points, undo for every take
- **[Import](#import)** songs and stems, export a mix or stems
- **[Phone remote](#phone-remote)**: scan a code, nothing to install; or a [MIDI remote](#midi-remote)
- **[Share a song](#share-a-song)** with the band as a private link
- **[Record what the computer plays](#record-what-the-computer-plays)**, to practise along with it
- **Your terminal's colors**, whatever the theme

| Mixing · iTerm2 Default | Songs and albums · Catppuccin Mocha |
|---|---|
| ![The mixer with a track selected, playing](docs/mixing.png) | ![The song list with an album open](docs/songs.png) |
| **Track info · Tokyo Night** | **Settings · Gruvbox Dark** |
| ![Where each track has audio, and the takes of one](docs/track.png) | ![The settings page](docs/settings.png) |
| **Sharing a song · Dracula** | **The [phone remote](#phone-remote)** |
| ![A shared song's QR code, band page and link](docs/share.png) | <img src="docs/phone.png" width="270" alt="The phone remote while playing: counter, song map, locate points, tracks, a strip to drag and the transport keys"> |

---

# Details

[Songs and albums](#songs-and-albums) · [Import](#import) · [Keys](#keys) ·
[Settings](#settings) · [Computer sound](#record-what-the-computer-plays) ·
[Phone remote](#phone-remote) · [MIDI remote](#midi-remote) ·
[Share a song](#share-a-song) · [Command line](#command-line) ·
[Update](#update) · [Development](#development)

## Songs and albums

`q` in a song opens the song list. Each song is a folder in `~/Music/Tejp` (or
where you chose at the first start): every take in `audio/` as a 24-bit WAV, and
exports in `mixdown/` and `stems/`. Copy, rename or delete songs in Finder if
you like.

Name a song `revolver/taxman` and it goes in the album "revolver", which is made
if it isn't there. An album is gone with its last song. A shared song shows ●
and how many mixes of it are on the share server.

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
| d | move the song's folder, audio included, to the Trash |
| p | purge takes the song no longer uses (UNUSED in the list is what that frees) |

## Import

`i` in the song list imports audio files, or a folder of stems: up to 8 tracks
of WAV, AIFF, CAF, MP3, M4A or FLAC. Each file becomes a track from the top of
the tape. Stereo files, and files named "… L" and "… R", become stereo tracks.

Track names come from the file names, shortened the usual studio way ("Lead
Vocal" → LdVox). Stems at 44.1 or 48 kHz keep their rate; others are converted.

## Keys

The screen has three sections: counter, mixer and transport. ↑ / ↓ move between
them, and a legend shows the keys for the one you are in. Every other key works
whatever section has focus, so you can set L while recording.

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
| i | input channel for the track. A new song has input 1 on track 1, input 2 on track 2 and so on (with computer sound on in settings, the last two are what the computer plays: `computer` on a stereo track) |
| k | stereo: the track and its neighbour (1–2, 3–4, 5–6, 7–8) become one stereo track with one fader, pan, mute, solo and arm, recording two inputs side by side; k again makes them two mono tracks |
| o | monitor on / off: hear armed tracks' inputs through Tejp. Off by default (use your interface's direct monitoring, without the delay). A track that is recording never plays what was on it |
| , | [settings](#settings) |
| w | phone remote: `s` in it turns it on and shows a QR code to scan; `n` makes a Wi-Fi network if there is none |
| l 1–4 / L 1–4 | go to / set locate point |
| < / > | set L / R, where the song starts and ends (again clears), as do `L l` / `L r`; `L a` sets both around the sound recorded; `l l` / `l r` go there |
| u | undo the last take (every track recorded in it); as many times as you like, even after closing the song |
| U | redo: put back the take undone last, where it was (until you record a new take or purge) |
| e e / e w / e m / e t / e s | export L–R: mix as WAV + 320 kbps MP3 / WAV only / MP3 only / stems for a DAW (one WAV per track) / share link (MP3 to your server) |
| q | back to the song list, or quit (everything is saved) |

## Settings

`,` opens them. For all songs:

- **Colors** for the highlight and the counter
- **Wind and scrub** sound volume, and scrub speed
- **Remotes**: MIDI remote on or off, and whether a remote may record
- **Screen rate**: 60, 30, 20 or 12 fps while anything moves
- **Performance mode**, while recording or playing: the screen updates about
  once a second and meters only light up on clipping; keys still answer at once
- **Audio**: buffer (16–1024 samples, smaller is less delay), input and output
  device, and computer sound; these change while stopped

For the open song: tape saturation and monitoring.

## If the audio device stops

When the interface stops responding or disconnects, Tejp stops the tape, saves
the take up to there and says so at the bottom of the screen until the sound is
back. It opens the device again by itself once it is reconnected; the tape stays
stopped. If it keeps happening, plug the interface straight into the Mac, not
through a display or hub, and try another cable.

## Record what the computer plays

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
macOS gives the computer's sound at 48 kHz: a song at another rate (an import
at 44.1 kHz) opens without the computer's inputs, and Tejp says so.

## Phone remote

Press `w`, then `s`, and scan the QR code with the phone's camera. The page has
the counter, transport keys, locate points and track arming. The phone and the
Mac must be on the same network; no internet needed.

No Wi-Fi? Press `n` in the panel to make a network called "Tejp" on the Mac,
join it on the phone, then scan (macOS 10.15 and earlier). On newer Macs, let the
Mac join the phone's hotspot instead.

Turn off "Remote may record" in settings to hide the record keys.

## MIDI remote

Tejp follows **MIDI Machine Control (MMC)** from any MIDI input, such as the
MIDI in on an audio interface: play, stop, pause, rewind, fast forward, locate
to a time and locate points 1–4 (GP0–GP3). Nothing to set up; the settings page
(`,`) lists the inputs it hears. MMC record (punch in and out) works too; turn
off "Remote may record" there if a stray press could punch in. To try it without hardware:

```bash
cargo run -p tape-engine --example mmc -- play
```

## Share a song

`e s` mixes L–R to an MP3, uploads it to your own share server and gives you a
link behind a password you choose. Songs shared with the same password make up a
band page, so the band needs one link and one password, and new songs show up
there.

`e s` on a shared song shows its QR code and links again:

| Key | |
|---|---|
| s | share the new mix behind the same link, if the song has changed |
| c | copy the song's own link instead of the band page |
| p | share with another password |
| d | delete it from the server: the link stops working |
| tab | show the password |

Passwords are kept in `~/Library/Application Support/Tejp`, readable by your user
only, and never in the song folders.

The server is a small Vercel app in [`web/`](web/README.md), with the songs in a
private bucket you choose. Set it up once, then connect Tejp:

```bash
tejp --share-server https://<your-project>.vercel.app
```

## Command line

```bash
tejp my-song                  # open or create a song (or my-album/my-song)
tejp ./somewhere/my-song      # anything else with a / is a path
tejp --list-devices
tejp my-song --input 1 --output 2 --buffer 128
tejp --songs-dir ~/Music/Tejp
```

The songs folder and the device and buffer choices are remembered in
`~/Library/Application Support/Tejp/config.json`.

## Update

```bash
sudo tejp upgrade
```

Once a day Tejp looks for a new release and mentions it in the song list. You
can also download one from
[Releases](https://github.com/johanneshighspirits/tape/releases); the steps are
in its `INSTALL.txt`.

## Development

```bash
cargo run --bin tejp
cargo test
```

See [SPEC.md](SPEC.md) for the design.

```
crates/tape-core     platform-independent: protocol, transport, mixer, song model
crates/tape-engine   macOS host: Core Audio, disk streaming, WAV files
crates/tape-tui      the terminal front end (binary: tejp)
web                  share server: listening links (Vercel)
```

The pictures above are Tejp's own screens with a made-up song. After changing how
it looks, make them again with `scripts/screenshots.py` (needs Google Chrome and
Ghostty). `scripts/make-icon.sh` makes the song folders' icon from
`assets/icon.svg`.

Smoke test on real audio hardware (records two seconds from the default input
with the output muted):

```bash
cargo run -p tape-engine --example smoke -- /tmp/tape-smoke
```

### Build and release

```bash
rustup target add x86_64-apple-darwin aarch64-apple-darwin
make
```

`make` writes `dist/tejp`, one ad-hoc signed binary for Intel and Apple Silicon
that runs on OS X 10.10 Yosemite and later, plus `dist/INSTALL.txt` with the
install steps. Copy both to the other Mac. `make install` puts it in
`/usr/local/bin` on this Mac (`make install PREFIX=~` for `~/bin`).

### Tejp.app, for old Macs

`make app` builds `dist/Tejp.app`: the same Tejp in a window of its own, for a
Mac too old for a good terminal (OS X 10.10 and later). `make release` publishes
it too, but the terminal `tejp` has nothing of it. Without a release: copy
`dist/Tejp-app.tar.gz` to the other Mac, unpack it and put Tejp in Applications;
the first time, right-click it and choose Open. It shares settings and songs
with the terminal `tejp`, so don't have the same song open in both.
⌘+ and ⌘− change the text size, ⌃⌘F fills the screen, ⌘V pastes. To update it,
install it again (`tejp upgrade` is for the terminal one).

It draws 20 times a second unless you choose otherwise. If the Mac's fan still
starts, turn on performance mode in the settings (`,`).

To publish a release: raise `version` in `Cargo.toml`, commit and push, then
`make release`. It builds, packs `tejp-macos.tar.gz` and `Tejp-app.tar.gz` with
checksums and creates the GitHub release `v<version>` with the notes in
`scripts/release-notes.md`.

## License

MIT, see [LICENSE](LICENSE).
