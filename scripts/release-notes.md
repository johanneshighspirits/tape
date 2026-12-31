## What's new in 0.29.0

- **Tejp.app, for old Macs without a good terminal.** The same Tejp in a window of its own, from OS X 10.10 Yosemite on: no terminal needed. It shares songs and settings with the terminal `tejp`. ⌘+ and ⌘− change the text size, ⌃⌘F fills the screen. How to get it is under Install below. It is new and not yet tried on Yosemite itself.
- **Made to keep the fan quiet.** The app only repaints what changes, 20 times a second, and nothing while its window is hidden. Performance mode in settings (`,`) calms it further.
- The terminal `tejp` works as before.

## What's new in 0.28.0

- **A new song has your interface's inputs ready.** Input 1 is on track 1, input 2 on track 2 and so on: arm the tracks and record. With fewer inputs than tracks they start over, and the computer's sound is left out. A song with nothing recorded yet follows when you plug in an interface, unless you chose its inputs yourself.
- **Keys stay in the open panel.** With settings, track info, sharing or the phone remote open, no key reaches the song underneath. A song that plays keeps playing, but `space` no longer starts or stops it from there: close the panel first.
- **Fixed: the tape wound when you changed the audio device.** The song now opens again right where it was. Settings also stay open when the audio reconnects.
- After a failed share, `s` tries again (it was `e s`).

## What's new in 0.27.1

- **Fixed: silent takes in 44.1 kHz songs.** With Computer sound on, no input worked in a song that isn't at 48 kHz. Now it opens without the computer's inputs, says so, and your interface records as usual.
- **A warning when no sound can come in.** If Tejp can't read the inputs, it says so instead of recording silence.

## What's new in 0.27.0

- **Tejp tells you when the audio device stops.** If the interface stops responding or disconnects, a red message at the bottom of the screen says so until the sound is back.
- **The take is saved up to there.** The tape stops at once. Before, a take could go on after the gap, with everything after it out of time.
- **It reconnects by itself.** Plug the interface back in and the song opens again as it was, with the same tracks armed and the tape where it stopped. Or choose another device in settings (`,`).

## What's new in 0.26.0

- **Record what the computer plays.** Turn on **Computer sound** in settings (`,`, macOS 14.2 or later) and everything other apps play comes in as two more inputs: make a stereo track (`k`), press `i` until it says `computer`, and record along with a song or a video. Tejp's own playback is left out, and the computer's inputs are never monitored, so you don't hear it twice. macOS has to allow your terminal under System Settings › Privacy & Security › Screen & System Audio Recording.
- **L and R set themselves after the first take.** When a new song's first take is done, L goes just before the song starts and R where it ends. Clicks, a count-in and the silence after are left out: only sound that goes on counts.
- **`L a` sets L and R around the sound** at any time, replacing the ones set.

## What's new in 0.25.0

- **A shared song shows its QR code and links at once.** `s` in the song list, or `e s` in the song. If the song has changed since you shared it, `s` there shares the new mix behind the same links; `p` changes the password.
- **Key hints in columns.** Related keys sit together on every screen, in the same order, and nothing is cut off in smaller windows.
- **A clearer keys page.** `?` shows the keys by topic in two columns, and scrolls with `↑ ↓` in a short window.
- After `e`, `l` or `L`, the choices show under the mixer. Long messages go on in a second line.
- `s` tries again after a failed share from the song list.

## What's new in 0.24.0

- **See what's shared.** The song list shows ● and how many mixes of a song are on your share server, or "gone" if it was deleted there. The counts need the latest share site: deploy `web/` again if you run your own.
- **Share from the song list.** `s` on a song opens the same share panel as `e s` in the song, without opening it: no audio interface needed.
- **The share password is hidden.** It shows as dots; `tab` shows it.
- **Passwords stay out of the song folders.** They are kept in one file in Tejp's own folder that only your user can read, so a copied or zipped song doesn't give one away. Songs shared before are moved over by themselves.
- Sharing a song again after it was deleted on the server gives it a new link, instead of saying nothing changed.

## What's new in 0.23.0

- **Albums.** Name a song `revolver/taxman`, after its first take or with `N`, and it goes in the album "revolver", made if it isn't there. An album is a folder in your songs folder, and is gone with its last song. `m` in the song list moves a song to an album, or out of one.
- **A song list to move around in.** Albums open with `→` and close with `←`, `/` finds songs by words from the song's or album's name, and `j k`, `g G`, `ctrl-d ctrl-u` work as in vim. Tab completes album names, and the keys shown are those for the line you're on.
- **New songs go straight to the tape.** `n` opens an untitled song with track 1 armed: `r` records, and Tejp asks for the name after the first take, as the first time you opened it.
- **One imported file names the song.** Import a single file and the song is called what the file is; several files still take their folder's name.
- `tejp album/song` on the command line now means a song in an album. For a path, write `./folder/song`.

## What's new in 0.22.1

- **Songs open when the audio interface is off.** If the input or output chosen in settings isn't connected, the song now opens with the Mac's default device instead of failing, and the status line says so. The choice is kept: once the interface is back, the next song you open uses it again.

## What's new in 0.22.0

- **Track keys on the hardware remote.** Tap a track key on the Tejp remote to arm the track for recording, and hold it to solo the track. Tejp also takes the standard MMC track arm and mute messages, so other controllers can do the same.
- **Track lights on the remote.** Tejp sends the remote which tracks are armed, muted and soloed, and how loud each one is, so a track's light shows green while it plays sound (or, armed, while its input does), like the phone remote.

## What's new in 0.21.0

- **A hardware remote over USB-MIDI.** Tejp now talks to the Tejp remote, a box of transport keys, locators and a counter. Its locators L and R go to the song's start and end, and holding a locator key stores the current position there (MMC Move). Tejp sends the remote its position, whether it's playing or recording, and which locators are set, about ten times a second, to any MIDI device whose name starts with "Tejp remote". Turn on the MIDI remote in settings (`,`).
- **"remote connected"** in the status line, since the phone page isn't the only remote any more.

## What's new in 0.20.0

- **Input volume from the keyboard.** `[` and `]` turn the selected track's input down and up on the audio device itself, before the sound reaches Tejp: that's where clipping happens, so that's where to lower it. The level shows at the end of the armed track's input meter line, so you watch the meter as you turn it. Works where macOS allows it, like the Mac's own mic; for interfaces with a gain knob, the line says to use the knob.
- **`o` (monitor) is in the transport's keys** now, next to recording.

## What's new in 0.19.0

- **Delete a shared song.** In the share panel (`e s`), `d` takes the song off your share server, after asking: its link stops working, every mix of it there goes, and it leaves the band page. The song on your Mac stays.
- **Deleting a song asks about its link.** Delete a shared song from the song list and Tejp asks whether to delete it from the share server too.
- **Every mix is kept on the share site.** The band page lists each song with all its mixes under it, so the band can hear how a song grew; the song page switches between mixes from the same place. Both pages work from the keyboard. (Needs no new Tejp: it's on the server already.)

## What's new in 0.18.0

- **Choose the input and output in settings.** Settings (`,`) has Input and Output rows: macOS's default or any device, with ← →. The song reopens with the new device; if it won't work, Tejp keeps the one you had.
- **Songs open during a call.** With Bluetooth headphones in a Teams (or other) call, macOS uses their mic at 16 kHz and Tejp couldn't open a song. Now it records from the Mac's own microphone instead, and plays through the headphones.
- **Help when the audio won't open.** The message says how to pick other devices: `tejp --list-devices`, then `tejp --input <#> --output <#>`.

## What's new in 0.17.0

- **Performance mode.** In settings (`,`), choose to calm the screen while recording or while playing. Tejp then redraws about once a second, leaving more of the Mac to the audio: the counter counts whole seconds, the mixer meters stay dark and only light up red on clipping, and the input meters show a steady green average of the last second. Keys still answer at once. Good on older Macs, and on any Mac if you'd rather listen than watch.

## What's new in 0.16.1

- **Clearer lamps on the phone remote.** An armed track's lamp blinks between two reds, never green, and is steady red while recording. A track that isn't armed has a dark lamp that lights green when it has sound.

## What's new in 0.16.0

- **`tejp upgrade`** gets the newest Tejp: it downloads the latest release, checks it, and puts it in place of the old one, then shows what's new. If Tejp was installed with sudo (as the install command does), run `sudo tejp upgrade`. This first time, install 0.16.0 the usual way; from then on `tejp upgrade` does it.
- **New release note.** Once a day Tejp checks for a new release in the background and mentions it in the song list.

## What's new in 0.15.0

- **Signal lights on the phone remote.** Each track's lamp glows green when it has sound, brighter the louder. An armed track shows what's coming in, so you can check a mic from the phone. Armed with sound, the lamp blinks red and green; while recording, the sound is a green ring around the red.
- **Bluetooth headphones work.** Headphones that won't change their sample rate no longer stop a song from opening. The other device keeps time and macOS converts the headphones. (Use the Mac's microphone or your interface as the input, not the headphones' own.)
- **The info line fits.** The line under the song name shortens device names and drops details as needed, so the tape setting and PHONE always show.
- **Quitting leaves iTerm2 clean.** Since 0.12.1, iTerm2 and other modern terminals could keep showing Tejp's last screen after quitting. Fixed.

## What's new in 0.14.0

- **Redo.** `U` puts back the take you undid last, exactly where it was, every track of it. Press it again to keep going. Like undo, it works after closing and reopening the song. Recording a new take or purging unused takes ends what can be redone.

## What's new in 0.13.0

- **Rename songs.** `N` renames a song, in the song list or inside the song (while stopped). Its folder gets the new name too, and a song open in Tejp comes back just as it was. A shared song keeps its link and shows the new name the next time it's shared.

## What's new in 0.12.1

- **Smoother, lighter drawing in modern terminals.** Tejp now sends each screen update as one finished frame. Ghostty, iTerm2, kitty, WezTerm and Alacritty paint it once, with no half-drawn meters, and do less work. The built-in Terminal ignores this and works as before; for a quiet fan, a GPU terminal such as Ghostty (free) is the better choice.

## What's new in 0.12.0

- **Shared songs show their waveform.** The listening page draws a lo-res waveform in its progress bar, so a song's parts (intro, verse, chorus, a break) are easy to find; tap or drag on it to go there. Tejp measures it while mixing the share, at no extra cost. Songs shared before get it the next time their mix changes.
- **Song details** on the listening page: length, when it was mixed, which mix it is, and the file. The band page shows each song's length.
- **The share site has the remote's look:** a green terminal screen and tape-machine keys.
- **Stop stops where you are.** While the tape moves, stop (`.`, the phone, MIDI) just stops. Pressed when stopped, it goes back to where play started, then to the marker before, and on back to zero.
- **Phone remote:**
  - The screen stays on more reliably.
  - The L, R or 1–4 marker the tape has passed lights up, as in Tejp.
  - When Tejp isn't reachable, the page says how to connect.

## What's new in 0.11.0

- **A new phone remote.** It looks like Tejp now: a terminal screen up top and tape-machine keys below that light up while latched.
  - **Song map:** L, R, locate points and the playhead on a bar. Tap or drag on it to go there.
  - **Drag to wind:** slide sideways on the tape strip. The further you drag, the faster it winds; let go and it stops.
  - **Hold to set:** hold L, R or 1–4 to set it where the tape is.
  - **Arm tracks** from the phone. Each track has a red lamp that blinks when armed.
  - **Play turns into pause** while playing. **REC** punches in, and pressed again punches out and plays on. **Hold stop** to go to zero.
  - The screen tries to stay on while the remote is open, and "Add to Home Screen" gets the Tejp icon.
- **Stop goes back.** Stop (`.`, the phone, MIDI) now goes back to where play started; pressed again, to the marker before (L, 1–4, R), and on back to zero. Space stops where you are.
- **Screen rate setting:** 60, 30, 20 or 12 frames a second while anything moves, for slower Macs. A still screen is never redrawn, which takes the load off the terminal while stopped.
- **Audio buffer setting:** 16 to 1024 samples. Smaller means less delay but more work for the Mac. Change it while stopped.
- **Keys named in hints are bold**, so they're easy to spot.
- A stereo track is one column wider than a mono one, for its R meter.

## What's new in 0.10.0

- **Tejp has an icon:** two tape reels over a `>_` prompt, green on black. In Finder, the songs folder and every song folder Tejp opens show it (songs you already have get it the first time you open them). A folder that already has a custom icon of yours keeps it. The share site uses it too, in the browser tab and on an iPhone home screen.
- INSTALL.txt now names the file `tejp`, not `tape`.

## What's new in 0.9.0

- **Stereo tracks.** `k` makes a track and its neighbour (1 + 2, 3 + 4, 5 + 6, 7 + 8) one stereo track: one strip, as wide as the others, with two meters and one fader, pan, mute, solo and arm, recording two inputs side by side. On tape it is still two mono tracks; `k` again splits it. Its pan moves the stereo picture.
- **Stereo imports stay stereo.** A stereo file becomes a stereo track, and so do two files named "… L" and "… R". `e t` exports a stereo track as one stereo stem.
- **Monitoring is on or off.** MON now sits under the input meters and is OFF by default, since most interfaces monitor directly without Tejp's delay. `o` turns it on to hear armed tracks' inputs through Tejp.
- **Recording silences the track.** An armed track never plays what was on it while recording.

## What's new in 0.8.0

- **Straight into a song.** Tejp opens the song you had open last time. With no songs yet it opens a new "Untitled" with track 1 armed and selected, so `r` records at once; when its first take stops, Tejp asks what the song is called. `q` still opens the song list.
- **Import stems.** `i` in the song list opens the Mac's file window: pick up to 8 audio files (WAV, AIFF, CAF, MP3, M4A, FLAC) or a folder of stems, and each becomes a track. Track names come from the file names: track numbers, the song name and words like "Stem" or "120bpm" are dropped, long names get studio short forms ("Lead Vocal" becomes LdVox), and "… L" / "… R" files are panned. Stereo files are mixed to mono.
- **Delete a song.** `d` in the song list moves the song's whole folder, audio included, to the Trash, after asking.
- **Export choices.** `e e` exports the mix as WAV + MP3, `e w` WAV only, `e m` MP3 only, `e t` stems for a DAW (now in the song's `stems/` folder) and `e s` shares it.
- **Locating.** The locate points sit in the counter box, with L, R and the length in its top border, and the marker the counter last passed is lit. `l l` / `l r` go to L / R, and `L l` / `L r` set them.
- The pan handle of the selected track is drawn in the selection color, and the counter has more room around it.

## What's new in 0.7.0

- **Tape is now Tejp** (Swedish for tape). The command is `tejp`, songs live in `~/Music/Tejp`, and every screen, the phone remote and the listening pages say Tejp. The first start moves Tape's settings, and songs in `~/Music/Tape`, to the new names. Remove the old command with `sudo rm /usr/local/bin/tape` (`make install` does it for you).
- **The share server moved to a new address.** Point Tejp at yours with `tejp --share-server <address>`. Links shared at an old address stop working: share the song again for a new one.

## What's new in 0.6.0

- **Share the band page.** The share panel now leads with the band page: its QR code, and it's what gets copied. The password and the song's own link follow (`c` copies the other link). Send the band page once and new songs show up there.
- **No mixing or uploading when nothing changed.** Tape remembers a fingerprint of the shared mix (takes, levels, pans, mutes, solos, tape mode, L–R, title). Sharing an unchanged song shows the links at once, marked "up to date".
- **One file per song.** Sharing writes `mixdown/share.mp3`, replaced each time, instead of a new numbered mixdown. `e m` still makes numbered mixdowns to keep.
- **From a song back to the band page.** The listening page links to "all songs", and a song's password opens the band page too (the share server update is already live).

## What's new in 0.5.0

- **Band pages.** Every song you share with the same password belongs to one band, with a page listing all its songs, newest first. The band types the password once there, and every song plays without asking again, including songs you share later. The share panel shows the band page under the password, and `c` copies it. Songs you shared before join their band the next time you share them (`e s`).
- **The listening page hides the password as you type it.**
- The share server is now written in TypeScript (the server update is already live).

## What's new in 0.4.0

- **Fine level and pan with ⇧⌥.** In the mixer ⇧⌥↑ ⇧⌥↓ change the level by 0.1 dB and ⇧⌥← ⇧⌥→ the pan by 1, beside ⇧↑ ⇧↓ (1 dB) and ⇧← ⇧→ (10). PgUp/PgDn and `c` (center pan) are gone; `+` and `-` still trim the level by 0.1 dB.
- **The keys legend is grouped by what the keys do**, a column each: playing, recording and the song on the transport; the track, level and pan, and routing in the mixer; moving, locating and the rest on the counter. The help screen (`?`) has a LOCATE section of its own.
- **Shared songs show their name** in the browser tab, on the lock screen and in link previews, before the password (the share server update is already live).

## What's new in 0.3.1

- **Works with the updated share server**, which now limits storage so it stays within the free tier (100 MB a mix, 9 GB in all) and refuses strangers before they cost anything. Tape 0.3.0 can't share to it: update.
- When the server refuses an upload, Tape shows why (too large, server full, password too short).
- Tape's config file, which holds the upload key, is now readable by your user only.
- The listening page: stop keeps the position (stop again goes back to the start), and the timeline can be tapped or dragged to locate.

## What's new in 0.3.0

- **Share a song as a listening link.** `e s` mixes L–R to a 320 kbps MP3, uploads it and shows a link (also as a QR code, and copied) for the band to listen on any phone, with lock-screen controls. Sharing the song again puts the new mix behind the same link.
- **Your own password.** Tape asks for the password before mixing, filled in with the song's own or the last one used, so a band can have one password for all its songs. Nobody without it can play or download the MP3.
- **Your own server.** Songs go to a small Vercel app (in `web/` in the repository) with a private S3-compatible bucket you choose, such as Cloudflare R2. Set it up once (see `web/README.md`), then connect Tape with `tape --share-server https://<your-project>.vercel.app`.

An 8-track tape recorder for the terminal, for macOS: one file, `tejp`, for
Apple Silicon and Intel Macs (2008 or later) on OS X 10.10 Yosemite or newer.

## Install

In Terminal:

```bash
curl -fsSL https://github.com/johanneshighspirits/tape/releases/latest/download/tejp-macos.tar.gz | tar -xz -C /tmp tejp && sudo install -d /usr/local/bin && sudo install -m 755 /tmp/tejp /usr/local/bin/tejp
```

Then run `tejp`.

**An old Mac without a good terminal?** Get `Tejp.app` instead, the same Tejp in
a window of its own:

```bash
curl -fsSL https://github.com/johanneshighspirits/tape/releases/latest/download/Tejp-app.tar.gz | tar -xz -C /Applications
```

Downloaded in a browser instead? Unpack `tejp-macos.tar.gz` and follow
`INSTALL.txt` inside. The binary is not notarized by Apple, so macOS may
refuse to open it; clear that once with:

```bash
xattr -d com.apple.quarantine /usr/local/bin/tejp
```

`tejp-macos.tar.gz.sha256` holds the checksum: `shasum -a 256 -c tejp-macos.tar.gz.sha256`.
The same goes for `Tejp-app.tar.gz`; if macOS refuses to open the app, right-click
it and choose Open.
