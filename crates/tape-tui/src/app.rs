//! UI state and key handling. The UI owns no machine state: every key turns into
//! protocol commands computed from the latest engine snapshot.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tape_core::{Command, ExportKind, Meters, NUM_TRACKS, Snapshot, TransportState, VOL_MAX_DB, VOL_MIN_DB};
use tape_engine::{EngineInfo, Notice, album};

use crate::prefs::{Pref, Prefs};
use tape_core::remote::Remote;

/// Sharing a song as a listening link (e s): what its panel shows.
#[derive(Debug, Clone, PartialEq)]
pub enum ShareView {
    /// Typing the password for the band (filled in with the song's own, or
    /// the last one used); `error` says why the last try won't do.
    Password {
        input: String,
        error: Option<String>,
        /// The song is shared already: ctrl-d can take it off the server.
        shared: bool,
        /// The password can be read (tab); dots otherwise.
        visible: bool,
    },
    /// Mixing L–R to an MP3.
    Mixing,
    /// Sending it to the share server.
    Uploading,
    Done {
        link: String,
        /// The band page: every song shared with this password.
        band: Option<String>,
        password: String,
        /// Which link is on the clipboard: the band page (or, from servers
        /// without one, the song's), or with c the other one.
        copied: Option<Copied>,
        /// The shared mix's fingerprint, and how the song is now next to it.
        mix: Option<String>,
        state: Shared,
        /// The password can be read (tab); dots otherwise.
        visible: bool,
    },
    Failed(String),
    /// Asking before taking the song off the share server.
    ConfirmDelete,
    /// Taking it off.
    Deleting,
    /// Off the server: its link no longer works.
    Deleted,
    /// It couldn't be taken off: why.
    DeleteFailed(String),
}

/// A shared song next to the mix the server has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shared {
    /// This mix was sent just now.
    Sent,
    /// The song is still as it was shared.
    UpToDate,
    /// The song would sound different now: a new mix can be shared.
    Changed,
}

/// What a key did in the share panel.
#[derive(Debug, PartialEq)]
pub enum ShareKey {
    /// Nothing: it isn't the panel's.
    Ignored,
    Used,
    /// Mix the song and share it with this password.
    Share(String),
    /// Take the song off the share server.
    Unshare,
    /// Asked, but it stays there.
    Kept,
}

impl ShareView {
    /// What e s opens: the links of a song that is on `server`, else the
    /// question for a password. Tell it the song's mix with [`Self::compare`].
    pub fn open(song_dir: &std::path::Path, server: &str, last: &str) -> Self {
        match crate::share::ShareRecord::load(song_dir) {
            Some(r) if r.server == server && r.mixes != Some(0) => ShareView::links(r, Shared::UpToDate),
            _ => ShareView::ask(song_dir, last),
        }
    }

    /// `mix` is the fingerprint of the song as it is now.
    pub fn compare(&mut self, now: &str) {
        if let ShareView::Done { mix, state, .. } = self {
            *state = match *state {
                _ if mix.as_deref() != Some(now) => Shared::Changed,
                Shared::Changed => Shared::UpToDate,
                same => same,
            };
        }
    }

    fn links(r: crate::share::ShareRecord, state: Shared) -> Self {
        ShareView::Done {
            link: r.link,
            band: r.band,
            password: r.password,
            copied: None,
            mix: r.mix,
            state,
            visible: false,
        }
    }

    /// Asking for the password: the song's own if it was shared before, else
    /// `last`, the last one used (one per band, typically).
    pub fn ask(song_dir: &std::path::Path, last: &str) -> Self {
        let record = crate::share::ShareRecord::load(song_dir);
        let shared = record.is_some();
        let input = record.map(|r| r.password).filter(|p| !p.is_empty()).unwrap_or_else(|| last.to_string());
        ShareView::Password { input, error: None, shared, visible: false }
    }

    /// The links after sharing: the band page goes on the clipboard (the
    /// song's link, from a server without band pages).
    pub fn shared(r: crate::share::ShareRecord, state: Shared) -> Self {
        let mut view = ShareView::links(r, state);
        view.copy();
        view
    }

    /// Copy the band page, or the song's own link if that was copied last.
    fn copy(&mut self) {
        if let ShareView::Done { link, band, copied, .. } = self {
            let (text, which) = match band {
                Some(band) if *copied != Some(Copied::Band) => (band, Copied::Band),
                _ => (link, Copied::Link),
            };
            *copied = crate::share::copy_to_clipboard(text).then_some(which);
        }
    }

    /// A key while the panel shows `view` (None: closed).
    pub fn key(view: &mut Option<Self>, key: KeyEvent) -> ShareKey {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match view {
            None => return ShareKey::Ignored,
            Some(ShareView::Password { visible, .. } | ShareView::Done { visible, .. }) if key.code == KeyCode::Tab => {
                *visible = !*visible;
            }
            Some(ShareView::Password { input, error, shared, .. }) => match key.code {
                KeyCode::Char('d') if ctrl && *shared => *view = Some(ShareView::ConfirmDelete),
                KeyCode::Enter => match crate::share::password_problem(input) {
                    Some(why) => *error = Some(why),
                    None => {
                        let password = input.trim().to_string();
                        *view = Some(ShareView::Mixing);
                        return ShareKey::Share(password);
                    }
                },
                KeyCode::Esc => *view = None,
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char('u') if ctrl => input.clear(),
                KeyCode::Char(c) if !ctrl && !c.is_control() && input.chars().count() < crate::share::PASSWORD_MAX => {
                    input.push(c)
                }
                _ => {}
            },
            // y takes it off the share server, any other key keeps it.
            Some(ShareView::ConfirmDelete) => {
                if key.code == KeyCode::Char('y') {
                    *view = Some(ShareView::Deleting);
                    return ShareKey::Unshare;
                }
                *view = None;
                return ShareKey::Kept;
            }
            Some(ShareView::Done { .. }) if key.code == KeyCode::Char('d') => *view = Some(ShareView::ConfirmDelete),
            // Closed, an upload goes on and shows its link when done.
            Some(_) if matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) => *view = None,
            Some(done @ ShareView::Done { .. }) if key.code == KeyCode::Char('c') => done.copy(),
            // s shares the new mix behind the same links, p asks for another
            // password first (as s does if this Mac doesn't know it).
            Some(ShareView::Done { password, state, .. }) if matches!(key.code, KeyCode::Char('s' | 'p')) => {
                let password = password.clone();
                if key.code == KeyCode::Char('p') || (*state == Shared::Changed && password.is_empty()) {
                    *view = Some(ShareView::Password { input: password, error: None, shared: true, visible: false });
                } else if *state == Shared::Changed {
                    *view = Some(ShareView::Mixing);
                    return ShareKey::Share(password);
                }
            }
            Some(_) => return ShareKey::Ignored,
        }
        ShareKey::Used
    }
}

/// What the share panel put on the clipboard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Copied {
    Link,
    Band,
}

/// The phone remote panel's facts, from the main loop.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhoneView {
    /// The phone remote's server is running (only after `s` or `n`).
    pub on: bool,
    /// The address the QR code holds; None while the Mac has no network.
    pub url: Option<String>,
    /// A phone has the page open.
    pub connected: bool,
    /// The Mac's own Wi-Fi network, by name, while it runs.
    pub own_network: Option<String>,
    /// Why the server or the network didn't start.
    pub error: Option<String>,
}

/// Where a remote command came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteFrom {
    Midi,
    Phone,
}

impl RemoteFrom {
    pub fn label(self) -> &'static str {
        match self {
            RemoteFrom::Midi => "MIDI",
            RemoteFrom::Phone => "Phone",
        }
    }
}

/// Column index of the master strip.
pub const MASTER: usize = NUM_TRACKS;

/// Longest track name: it has to fit a mixer column.
pub const NAME_MAX: usize = 7;
/// Longest song name ("album/song") typed in the app.
pub const SONG_NAME_MAX: usize = 100;

/// The dialog naming an untitled song, or renaming one (`N`).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct NameSong {
    pub input: String,
    pub error: Option<String>,
    /// Renaming a song that has a name (not naming an untitled one).
    pub renaming: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prefix {
    Locate,
    Store,
    Export,
}

/// The song's extent as the engine knows it, refreshed every frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SongView {
    /// Where the last audio ends (growing while a take runs past it).
    pub length: u64,
    /// L and R markers as set; None means automatic.
    pub start: Option<u64>,
    pub end: Option<u64>,
}

impl SongView {
    /// L: the marker, or the start of the tape.
    pub fn l(&self) -> u64 {
        self.start.unwrap_or(0)
    }
    /// R: the marker, or where the last audio ends.
    pub fn r(&self) -> u64 {
        self.end.unwrap_or(self.length)
    }
}

/// A row of the settings page: a preference (all songs) or a song setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsRow {
    Pref(Pref),
    /// The audio buffer, for this Mac (in the config, not the prefs).
    Buffer,
    /// The audio devices, for this Mac (in the config).
    Input,
    Output,
    /// Record the computer's own sound, for this Mac (in the config).
    Computer,
    Tape,
    Monitor,
}

/// An audio device to choose in settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub uid: String,
    pub name: String,
}

/// A change to the audio setup, chosen in settings: the song closes and
/// opens again with it. A device of None follows macOS's default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioChange {
    Buffer(u32),
    Input(Option<String>),
    Output(Option<String>),
    Computer(bool),
}

/// The choice after `now` (None: macOS's default, first) among `devices`,
/// one step up or down. `now` is the saved choice: a device's uid or name
/// (or a number or part of a name typed after --input), and `opened` the
/// device it found.
pub fn step_device(devices: &[Device], now: Option<&str>, opened: &str, up: bool) -> Option<String> {
    let at = match now {
        None => 0,
        Some(c) => devices
            .iter()
            .position(|d| d.uid == c || d.name.eq_ignore_ascii_case(c))
            .or_else(|| devices.iter().position(|d| d.name == opened))
            .map_or(0, |i| i + 1),
    };
    let next = if up { (at + 1).min(devices.len()) } else { at.saturating_sub(1) };
    next.checked_sub(1).map(|i| devices[i].uid.clone())
}

/// Audio buffer sizes to choose from, in samples: smaller is less delay and
/// more work for the computer.
pub const BUFFER_SIZES: [u32; 7] = [16, 32, 64, 128, 256, 512, 1024];

/// The next buffer size up or down from `now` (which the device may have
/// rounded to a size not in the list).
pub fn step_buffer(now: u32, up: bool) -> u32 {
    if up {
        BUFFER_SIZES.iter().copied().find(|&b| b > now).unwrap_or(now)
    } else {
        BUFFER_SIZES.iter().rev().copied().find(|&b| b < now).unwrap_or(now)
    }
}

impl SettingsRow {
    pub const ALL: [SettingsRow; 15] = [
        SettingsRow::Pref(Pref::Highlight),
        SettingsRow::Pref(Pref::Accent),
        SettingsRow::Pref(Pref::Wind),
        SettingsRow::Pref(Pref::Scrub),
        SettingsRow::Pref(Pref::ScrubSpeed),
        SettingsRow::Pref(Pref::MidiRemote),
        SettingsRow::Pref(Pref::RemoteRecord),
        SettingsRow::Pref(Pref::ScreenRate),
        SettingsRow::Pref(Pref::Performance),
        SettingsRow::Buffer,
        SettingsRow::Input,
        SettingsRow::Output,
        SettingsRow::Computer,
        SettingsRow::Tape,
        SettingsRow::Monitor,
    ];
}

/// The section the arrow keys move around in. Every other key works whatever
/// has focus; focus only decides what ← → do and what the legend shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Counter,
    Mixer,
    /// Shows the transport keys in the legend. Not drawn as selected, and its
    /// keys are not chosen: they are pressed with their shortcuts.
    Transport,
}

impl Focus {
    /// ↑ ↓ go round: counter, mixer, transport, and back to the counter.
    fn up(self) -> Self {
        match self {
            Focus::Transport => Focus::Mixer,
            Focus::Mixer => Focus::Counter,
            Focus::Counter => Focus::Transport,
        }
    }

    fn down(self) -> Self {
        match self {
            Focus::Counter => Focus::Mixer,
            Focus::Mixer => Focus::Transport,
            Focus::Transport => Focus::Counter,
        }
    }
}

/// The transport keys, left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKey {
    Rewind,
    Play,
    Stop,
    FastForward,
    Record,
    Zero,
}

/// A marker the stop key can step back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Zero,
    L,
    R,
    /// Locate point 1–4 (0–3).
    Point(u8),
}

/// Where the stop key sends a stopped tape (moving, it just stops where it
/// is): back to where play last started, then, pressed again, to the marker
/// before it, and the one before that, down to zero. Never forwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReturn {
    PlayStart(u64),
    Marker(u64, Mark),
}

impl StopReturn {
    /// Where the next press goes, if anywhere: nowhere while the tape moves.
    pub fn next(snap: &Snapshot, song: &SongView) -> Option<Self> {
        use TransportState::*;
        let here = snap.position;
        match snap.transport {
            Playing | Recording | Rewinding | FastForwarding => None,
            // Always backwards: the play start if the tape is past it, else
            // the marker before, so presses walk back towards zero.
            Stopped => match snap.play_start {
                Some(p) if p < here => Some(StopReturn::PlayStart(p)),
                _ => {
                    // The nearest marker before the tape; where two meet, the
                    // first named here (L before a locate point before zero).
                    let marks = song
                        .start
                        .map(|l| (l, Mark::L))
                        .into_iter()
                        .chain(
                            snap.locates.iter().enumerate().filter_map(|(i, p)| p.map(|p| (p, Mark::Point(i as u8)))),
                        )
                        .chain(song.end.map(|r| (r, Mark::R)))
                        .chain([(0, Mark::Zero)]);
                    let mut best: Option<(u64, Mark)> = None;
                    for (at, mark) in marks.filter(|&(at, _)| at < here) {
                        if best.is_none_or(|(b, _)| at > b) {
                            best = Some((at, mark));
                        }
                    }
                    best.map(|(at, mark)| StopReturn::Marker(at, mark))
                }
            },
        }
    }

    pub fn position(self) -> u64 {
        match self {
            StopReturn::PlayStart(p) | StopReturn::Marker(p, _) => p,
        }
    }

    /// What the next press does, in a word or two: "back", "to L".
    pub fn says(self) -> &'static str {
        match self {
            StopReturn::PlayStart(_) => "back",
            StopReturn::Marker(_, m) => match m {
                Mark::Zero => "to zero",
                Mark::L => "to L",
                Mark::R => "to R",
                Mark::Point(i) => ["to 1", "to 2", "to 3", "to 4"][i as usize % 4],
            },
        }
    }
}

pub struct App {
    /// The selected track (or MASTER): what the mixer keys change.
    pub selected: usize,
    pub focus: Focus,
    pub prefix: Option<Prefix>,
    pub help: bool,
    /// How far the keys page is scrolled, and how far it can be (from the last
    /// draw: 0 where it all fits).
    pub help_scroll: std::cell::Cell<(u16, u16)>,
    /// The track info panel is open (enter): where the tracks have audio.
    pub track_info: bool,
    /// The settings page is open, on this row (see `SettingsRow`).
    pub settings: Option<usize>,
    /// Preferences (all songs). The main loop applies and saves them when
    /// `prefs_changed` is set.
    pub prefs: Prefs,
    pub prefs_changed: bool,
    /// The share server's address, if one is set up (`tejp --share-server`).
    pub share_server: Option<String>,
    /// The share panel (e s), while open.
    pub share: Option<ShareView>,
    /// The password to share with: the last one chosen (the main loop fills
    /// it in from the config and uploads with it).
    pub share_password: String,
    /// `y` in the share panel's delete question: the main loop takes the
    /// song off the share server.
    pub unshare_request: bool,
    /// The input device's own volume for each armed track's input (None:
    /// set on the device only), read by the main loop twice a second.
    pub input_volumes: std::collections::BTreeMap<u16, Option<tape_engine::InputVolume>>,
    /// `[` `]`: an input's new device volume, for the main loop to set.
    pub input_volume_request: Option<(u16, f32)>,
    /// The phone remote panel (w) is open.
    pub phone_panel: bool,
    /// What the panel shows, filled in by the main loop.
    pub phone: PhoneView,
    /// `n` in the panel: make (true) or stop (false) the Mac's own Wi-Fi network.
    pub own_network_request: Option<bool>,
    /// `s` in the panel: turn the phone remote on (true) or off (false).
    pub phone_request: Option<bool>,
    /// MIDI inputs listened to for MMC (from the main loop), or why not.
    pub midi_sources: Vec<String>,
    pub midi_error: Option<String>,
    /// Per track: where it has audio and how many takes it holds. Filled by
    /// the main loop while the track info panel is open.
    pub audio: [(Vec<(u64, u64)>, usize); NUM_TRACKS],
    pub status: Option<(Notice, Instant)>,
    /// The audio isn't running: why, shown until it is (from the main loop).
    pub audio_trouble: Option<String>,
    /// Displayed meter levels (linear), with fall-back. Inputs are per track
    /// and only move for armed tracks.
    pub input_levels: [f32; NUM_TRACKS],
    pub track_levels: [f32; NUM_TRACKS],
    pub master_levels: [f32; 2],
    pub input_clip_until: [Option<Instant>; NUM_TRACKS],
    pub track_clip_until: [Option<Instant>; NUM_TRACKS],
    pub master_clip_until: Option<Instant>,
    /// Performance mode is on now (set by the main loop): the screen shows
    /// whole seconds, clip lights and input averages, and nothing blinks.
    pub perf: bool,
    /// Each armed track's input level averaged over about a second (linear),
    /// for performance mode.
    pub input_avg: [f32; NUM_TRACKS],
    input_sum: [f32; NUM_TRACKS],
    input_reads: u32,
    avg_at: Option<Instant>,
    pub quit: bool,
    /// Ctrl-C: leave Tape even when q would go back to the song list.
    pub quit_all: bool,
    /// The song was opened from the song list, so q goes back to it.
    pub back_to_songs: bool,
    /// Track names as saved in the song.
    pub names: [String; NUM_TRACKS],
    /// The name being typed for the selected track.
    pub naming: Option<String>,
    /// A finished rename for the engine: (track, name).
    pub renamed: Option<(usize, String)>,
    /// Asking for an untitled song's name, after its first take.
    pub song_name: Option<NameSong>,
    /// The name given: the song folder is renamed to it.
    pub song_renamed: Option<std::path::PathBuf>,
    /// The folder the song's name is a path from: the songs folder, or for a
    /// song opened by its path the folder it is in (None: that one).
    pub song_root: Option<std::path::PathBuf>,
    /// The albums there, for tab to complete.
    pub albums: Vec<String>,
    /// A new audio buffer size chosen in settings: the song reopens with it.
    pub audio_change: Option<AudioChange>,
    /// Devices to choose from (filled by the main loop), and the saved
    /// choices (None: macOS's default).
    pub inputs: Vec<Device>,
    pub outputs: Vec<Device>,
    pub input_choice: Option<String>,
    /// The first of the computer's two inputs, when its sound is tapped.
    pub computer_input: Option<u16>,
    pub output_choice: Option<String>,
    pub song: SongView,
    /// Seconds left in a running level check.
    pub checking: Option<f32>,
    started: Instant,
    /// When the meters last fell back (they fall by time, not by frame).
    meters_at: Option<Instant>,
}

impl App {
    pub fn new() -> Self {
        Self {
            selected: 0,
            focus: Focus::Transport,
            prefix: None,
            help: false,
            help_scroll: Default::default(),
            track_info: false,
            settings: None,
            prefs: Prefs::default(),
            prefs_changed: false,
            share_server: None,
            share: None,
            share_password: String::new(),
            unshare_request: false,
            input_volumes: Default::default(),
            input_volume_request: None,
            phone_panel: false,
            phone: PhoneView::default(),
            own_network_request: None,
            phone_request: None,
            midi_sources: Vec::new(),
            midi_error: None,
            audio: Default::default(),
            status: None,
            audio_trouble: None,
            input_levels: [0.0; NUM_TRACKS],
            track_levels: [0.0; NUM_TRACKS],
            master_levels: [0.0; 2],
            input_clip_until: [None; NUM_TRACKS],
            track_clip_until: [None; NUM_TRACKS],
            master_clip_until: None,
            perf: false,
            input_avg: [0.0; NUM_TRACKS],
            input_sum: [0.0; NUM_TRACKS],
            input_reads: 0,
            avg_at: None,
            quit: false,
            quit_all: false,
            back_to_songs: false,
            names: Default::default(),
            naming: None,
            renamed: None,
            song_name: None,
            song_renamed: None,
            song_root: None,
            albums: Vec::new(),
            audio_change: None,
            inputs: Vec::new(),
            outputs: Vec::new(),
            input_choice: None,
            computer_input: None,
            output_choice: None,
            song: SongView::default(),
            checking: None,
            started: Instant::now(),
            meters_at: None,
        }
    }

    /// True during the "on" half of the lamp blink cycle (always, in
    /// performance mode: nothing blinks).
    pub fn blink_on(&self) -> bool {
        self.perf || (self.started.elapsed().as_millis() / 400).is_multiple_of(2)
    }

    pub fn notify(&mut self, n: Notice) {
        self.status = Some((n, Instant::now()));
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.notify(Notice::Info(text.into()));
    }

    pub fn status_text(&self) -> Option<&Notice> {
        self.status.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(8)).map(|(n, _)| n)
    }

    pub fn update_meters(&mut self, snap: &Snapshot, meters: &Meters) {
        let now = Instant::now();
        // Meters fall back by 0.82 every 33 ms, however often they are drawn.
        let dt = self.meters_at.map_or(0.033, |at| now.duration_since(at).as_secs_f32()).min(1.0);
        self.meters_at = Some(now);
        let fall = 0.82f32.powf(dt / 0.033);
        self.fall_meters(snap, meters, fall, now);
        self.average_inputs(meters, now);
    }

    /// Adds a reading to the input averages; about once a second they are
    /// shown and start over. Each reading is the peak since the one before.
    fn average_inputs(&mut self, meters: &Meters, now: Instant) {
        for (sum, input) in self.input_sum.iter_mut().zip(meters.input) {
            *sum += input;
        }
        self.input_reads += 1;
        let since = *self.avg_at.get_or_insert(now);
        if now.duration_since(since) >= Duration::from_millis(950) {
            let n = self.input_reads as f32;
            for (avg, sum) in self.input_avg.iter_mut().zip(&mut self.input_sum) {
                *avg = std::mem::take(sum) / n;
            }
            self.input_reads = 0;
            self.avg_at = Some(now);
        }
    }

    fn fall_meters(&mut self, snap: &Snapshot, meters: &Meters, fall: f32, now: Instant) {
        const FLOOR: f32 = 1e-4;
        for t in 0..NUM_TRACKS {
            let input = if snap.tracks[t].armed { meters.input[t] } else { 0.0 };
            self.input_levels[t] = settle(input.max(self.input_levels[t] * fall), FLOOR);
            if input >= tape_core::level::CLIP_LEVEL {
                self.input_clip_until[t] = Some(now + Duration::from_secs(2));
            }
        }
        for (t, (shown, new)) in self.track_levels.iter_mut().zip(meters.track).enumerate() {
            *shown = settle(new.max(*shown * fall), FLOOR);
            if new >= tape_core::level::CLIP_LEVEL {
                self.track_clip_until[t] = Some(now + Duration::from_secs(2));
            }
        }
        for (shown, new) in self.master_levels.iter_mut().zip(meters.master) {
            *shown = settle(new.max(*shown * fall), FLOOR);
        }
        if meters.master.iter().any(|&m| m >= 0.999) {
            self.master_clip_until = Some(now + Duration::from_secs(2));
        }
    }

    /// Whether a meter is still showing something (falling back included).
    pub fn meters_moving(&self) -> bool {
        self.track_levels.iter().chain(&self.master_levels).chain(&self.input_levels).any(|&l| l > 0.0)
    }

    pub fn input_clipping(&self, track: usize) -> bool {
        self.input_clip_until[track].is_some_and(|t| Instant::now() < t)
    }

    /// Reopen the song with a new buffer or device, once stopped.
    fn change_audio(&mut self, change: AudioChange, snap: &Snapshot) {
        if snap.transport == TransportState::Stopped {
            self.audio_change = Some(change);
        } else {
            self.info("Stop first: the audio restarts with the change");
        }
    }

    pub fn track_clipping(&self, track: usize) -> bool {
        self.track_clip_until[track].is_some_and(|t| Instant::now() < t)
    }

    pub fn master_clipping(&self) -> bool {
        self.master_clip_until.is_some_and(|t| Instant::now() < t)
    }

    fn song_root(&self, info: &EngineInfo) -> std::path::PathBuf {
        self.song_root.clone().unwrap_or_else(|| info.project_dir.parent().unwrap_or(&info.project_dir).into())
    }

    /// The album the song is in, if any.
    pub fn album(&self, info: &EngineInfo) -> Option<String> {
        album::album_of(&self.song_root(info), &info.project_dir)
    }

    /// Ask what an untitled song is called: in its album, when it is in one.
    pub fn ask_song_name(&mut self, info: &EngineInfo) {
        let input = self.album(info).map(|a| format!("{a}/")).unwrap_or_default();
        self.song_name = Some(NameSong { input, ..Default::default() });
    }

    /// The input `[` `]` turn: the selected track's, or with the master
    /// selected the first armed track's (else track 1's).
    pub fn volume_input(&self, snap: &Snapshot) -> u16 {
        let track = if self.selected < NUM_TRACKS { self.selected } else { snap.armed_tracks().next().unwrap_or(0) };
        snap.tracks[track].input
    }

    pub fn handle_key(&mut self, key: KeyEvent, snap: &Snapshot, info: &EngineInfo) -> Vec<Command> {
        let mut cmds = Vec::new();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        // Option (⌥): terminals report it as Alt or Meta; Terminal.app's
        // ⇧⌥-arrows (ESC [1;10A) arrive as Super.
        let option = key.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::META | KeyModifiers::SUPER);

        if ctrl && key.code == KeyCode::Char('c') {
            self.quit = true;
            self.quit_all = true;
            return cmds;
        }
        let root = self.song_root(info);
        if let Some(dialog) = &mut self.song_name {
            let input = &mut dialog.input;
            match key.code {
                KeyCode::Enter => match album::renamed_song_dir(&root, &info.project_dir, input) {
                    Ok(Some(new)) => {
                        self.song_renamed = Some(new);
                        self.song_name = None;
                    }
                    Ok(None) => {
                        self.song_name = None;
                        self.info(format!("Kept as {}", info.project_name));
                    }
                    Err(e) => dialog.error = Some(e),
                },
                KeyCode::Esc => {
                    self.song_name = None;
                    self.info(format!("Kept as {}", info.project_name));
                }
                KeyCode::Backspace => {
                    input.pop();
                    dialog.error = None;
                }
                KeyCode::Tab => {
                    if let Some(done) = album::complete(input, &self.albums) {
                        *input = done;
                        dialog.error = None;
                    }
                }
                KeyCode::Char('u') if ctrl => input.clear(),
                KeyCode::Char('w') if ctrl => crate::picker::erase_word(input),
                KeyCode::Char(c) if !ctrl && !c.is_control() && input.chars().count() < SONG_NAME_MAX => {
                    input.push(c);
                    dialog.error = None;
                }
                _ => {}
            }
            return cmds;
        }
        if let Some(name) = &mut self.naming {
            match key.code {
                KeyCode::Enter => {
                    let name = name.trim().to_string();
                    self.renamed = Some((self.selected, name));
                    self.naming = None;
                }
                KeyCode::Esc => self.naming = None,
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char('u') if ctrl => name.clear(),
                KeyCode::Char(c) if !ctrl && !c.is_control() && name.chars().count() < NAME_MAX => name.push(c),
                _ => {}
            }
            return cmds;
        }
        if matches!(self.share, Some(ShareView::Password { .. })) {
            if let ShareKey::Share(password) = ShareView::key(&mut self.share, key) {
                self.share_password = password;
                cmds.push(Command::Export(ExportKind::Share));
            }
            return cmds;
        }
        if self.help {
            let (at, more) = self.help_scroll.get();
            let to = match key.code {
                KeyCode::Up | KeyCode::Char('k') => at.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => at + 1,
                KeyCode::PageUp => at.saturating_sub(10),
                KeyCode::PageDown | KeyCode::Char(' ') => at + 10,
                _ => u16::MAX,
            };
            self.help = more > 0 && to != u16::MAX;
            self.help_scroll.set((if self.help { to.min(more) } else { 0 }, more));
            return cmds;
        }
        // The settings page: ↑ ↓ choose a row, ← → change it, esc / , / q /
        // enter close it. Every other key works as usual underneath (play to
        // hear a change).
        if let Some(row) = self.settings {
            match key.code {
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char(',' | 'q') => {
                    self.settings = None;
                    return cmds;
                }
                KeyCode::Up | KeyCode::Down => {
                    let n = SettingsRow::ALL.len();
                    self.settings = Some(if key.code == KeyCode::Up { (row + n - 1) % n } else { (row + 1) % n });
                    return cmds;
                }
                KeyCode::Left | KeyCode::Right => {
                    let up = key.code == KeyCode::Right;
                    match SettingsRow::ALL[row] {
                        SettingsRow::Pref(pref) => {
                            self.prefs.step(pref, up);
                            self.prefs_changed = true;
                        }
                        SettingsRow::Buffer => {
                            let frames = step_buffer(info.buffer_frames, up);
                            if frames != info.buffer_frames {
                                self.change_audio(AudioChange::Buffer(frames), snap);
                            }
                        }
                        SettingsRow::Input => {
                            let next = step_device(&self.inputs, self.input_choice.as_deref(), &info.input_name, up);
                            if next != self.input_choice {
                                self.change_audio(AudioChange::Input(next), snap);
                            }
                        }
                        SettingsRow::Output => {
                            let next = step_device(&self.outputs, self.output_choice.as_deref(), &info.output_name, up);
                            if next != self.output_choice {
                                self.change_audio(AudioChange::Output(next), snap);
                            }
                        }
                        SettingsRow::Computer => {
                            let on = info.computer_input.is_some();
                            if up != on {
                                if up && !tape_engine::ca::SystemTap::available() {
                                    self.info("Recording the computer's sound needs macOS 14.2 or later");
                                } else {
                                    self.change_audio(AudioChange::Computer(up), snap);
                                }
                            }
                        }
                        SettingsRow::Tape => {
                            cmds.push(Command::SetTape(if up { snap.tape.next() } else { snap.tape.prev() }))
                        }
                        SettingsRow::Monitor => {
                            cmds.push(Command::SetMonitor(if up { snap.monitor.next() } else { snap.monitor.prev() }))
                        }
                    }
                    return cmds;
                }
                _ => {}
            }
        }
        // The share panel; keys it has no use for work as usual.
        match ShareView::key(&mut self.share, key) {
            ShareKey::Ignored => {}
            ShareKey::Unshare => {
                self.unshare_request = true;
                return cmds;
            }
            ShareKey::Kept => {
                self.info("Kept on the share server");
                return cmds;
            }
            ShareKey::Share(password) => {
                self.share_password = password;
                cmds.push(Command::Export(ExportKind::Share));
                return cmds;
            }
            ShareKey::Used => return cmds,
        }
        // The phone remote panel: s turns the remote on or off; n makes or
        // stops the Mac's own Wi-Fi network (and turns the remote on);
        // w / enter / esc / q close it. Other keys work as usual.
        if self.phone_panel {
            match key.code {
                KeyCode::Char('w' | 'q') | KeyCode::Enter | KeyCode::Esc => {
                    self.phone_panel = false;
                    return cmds;
                }
                KeyCode::Char('s') => {
                    self.phone_request = Some(!self.phone.on);
                    return cmds;
                }
                KeyCode::Char('n') => {
                    let make = self.phone.own_network.is_none();
                    if make && !self.phone.on {
                        self.phone_request = Some(true);
                    }
                    self.own_network_request = Some(make);
                    return cmds;
                }
                _ => {}
            }
        }
        // The track info panel: ↑ ↓ choose the track, enter / esc / q close it.
        // Every other key works as usual underneath.
        if self.track_info {
            match key.code {
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') => {
                    self.track_info = false;
                    return cmds;
                }
                KeyCode::Up | KeyCode::Down if !shift => {
                    let last = NUM_TRACKS - 1;
                    self.selected = match (key.code, self.selected) {
                        (KeyCode::Up, 0) | (KeyCode::Up, MASTER) => last,
                        (KeyCode::Up, t) => t - 1,
                        (_, t) if t >= last => 0,
                        (_, t) => t + 1,
                    };
                    return cmds;
                }
                _ => {}
            }
        }
        if let Some(prefix) = self.prefix.take() {
            if prefix == Prefix::Export {
                let kind = match key.code {
                    // e e: the usual one, WAV and MP3.
                    KeyCode::Char('e') => ExportKind::MixAndMp3,
                    KeyCode::Char('w') => ExportKind::Mix,
                    KeyCode::Char('m') => ExportKind::Mp3,
                    KeyCode::Char('t') => ExportKind::Tracks,
                    KeyCode::Char('s') if self.share_server.is_none() => {
                        self.info("Set up sharing first: run tejp --share-server <your server's address>");
                        return cmds;
                    }
                    KeyCode::Char('s') => {
                        self.track_info = false;
                        self.settings = None;
                        self.phone_panel = false;
                        self.share = Some(ShareView::open(
                            &info.project_dir,
                            self.share_server.as_deref().unwrap_or_default(),
                            &self.share_password,
                        ));
                        return cmds;
                    }
                    _ => return cmds,
                };
                cmds.push(Command::Export(kind));
                self.info("Exporting…");
                return cmds;
            }
            if prefix == Prefix::Locate {
                match key.code {
                    KeyCode::Char('l') => cmds.push(Command::Locate(self.song.l())),
                    KeyCode::Char('r') => cmds.push(Command::Locate(self.song.r())),
                    _ => {}
                }
            }
            // L l / L r: set L or R here, like < and > (again clears).
            // L a: set both around the sound recorded.
            if prefix == Prefix::Store {
                let here = snap.position;
                match key.code {
                    KeyCode::Char('a' | 'A') => cmds.push(Command::MarkSound),
                    KeyCode::Char('l' | 'L') => {
                        cmds.push(Command::SetSongStart(if self.song.start == Some(here) { None } else { Some(here) }))
                    }
                    KeyCode::Char('r' | 'R') => {
                        cmds.push(Command::SetSongEnd(if self.song.end == Some(here) { None } else { Some(here) }))
                    }
                    _ => {}
                }
            }
            if let KeyCode::Char(c @ '1'..='4') = key.code {
                let slot = c as u8 - b'1';
                match prefix {
                    Prefix::Locate => {
                        if snap.locates[slot as usize].is_some() {
                            cmds.push(Command::RecallLocate(slot));
                        } else {
                            self.info(format!(
                                "Locate point {} is empty (set it with `L` then `{}`)",
                                slot + 1,
                                slot + 1
                            ));
                        }
                    }
                    Prefix::Store => {
                        cmds.push(Command::StoreLocate(slot));
                        self.info(format!("Set locate point {}", slot + 1));
                    }
                    Prefix::Export => unreachable!("handled above"),
                }
            }
            return cmds;
        }

        // A stereo pair is one strip: it is selected by its first track.
        if self.selected < NUM_TRACKS && snap.is_stereo(self.selected) {
            self.selected = tape_core::pair_of(self.selected);
        }
        let sel = self.selected;
        let track = (sel < NUM_TRACKS).then_some(sel as u8);
        let current_db = if sel == MASTER { snap.master_db } else { snap.tracks[sel].volume_db };
        let set_volume = |db: f32| {
            // Tenths of a dB, so nudges never drift.
            let db = ((db * 10.0).round() / 10.0).clamp(VOL_MIN_DB, VOL_MAX_DB);
            match track {
                Some(track) => Command::SetVolume { track, db },
                None => Command::SetMasterVolume(db),
            }
        };

        match key.code {
            // Transport.
            KeyCode::Char(' ') => {
                cmds.push(if snap.transport == TransportState::Stopped { Command::Play } else { Command::Stop })
            }
            KeyCode::Char('p') => self.press(TransportKey::Play, snap, &mut cmds),
            // Stop where it is; stopped, back to where play started, then the
            // marker before.
            KeyCode::Char('.') => self.press(TransportKey::Stop, snap, &mut cmds),
            KeyCode::Char('r' | '*') => self.press(TransportKey::Record, snap, &mut cmds),
            KeyCode::Char('b') => self.press(TransportKey::Rewind, snap, &mut cmds),
            KeyCode::Char('f') => self.press(TransportKey::FastForward, snap, &mut cmds),
            // 0 stops; when already stopped, back to zero.
            KeyCode::Char('0') => match snap.transport {
                TransportState::Stopped => self.press(TransportKey::Zero, snap, &mut cmds),
                _ => cmds.push(Command::Stop),
            },
            KeyCode::Home => self.press(TransportKey::Zero, snap, &mut cmds),
            KeyCode::Char('l') => self.prefix = Some(Prefix::Locate),
            KeyCode::Char('L') => self.prefix = Some(Prefix::Store),

            // Arrows move around; shift + arrows change the value under them,
            // and with option too, finely. Mixer: ⇧↑ ⇧↓ level ±1 dB (⇧⌥ ±0.1
            // dB), ⇧← ⇧→ pan ±10% (⇧⌥ ±1%).
            KeyCode::Up | KeyCode::Down if shift => {
                if self.focus == Focus::Mixer {
                    let step = if option { 0.1 } else { 1.0 };
                    let up = key.code == KeyCode::Up;
                    cmds.push(set_volume(if up { step_up(current_db, step) } else { current_db - step }));
                }
            }
            KeyCode::Left | KeyCode::Right if shift => {
                let right = key.code == KeyCode::Right;
                match self.focus {
                    Focus::Mixer => match track {
                        Some(track) => {
                            let step = if option { 0.01 } else { 0.1 };
                            let pan = snap.tracks[track as usize].pan + if right { step } else { -step };
                            cmds.push(Command::SetPan { track, pan: round_pan(pan) });
                        }
                        None => self.info("The master has no pan"),
                    },
                    // Counter: ⇧← ⇧→ previous / next marker.
                    Focus::Counter => {
                        if let Some(to) = self.next_marker(snap, right) {
                            cmds.push(Command::Locate(to));
                        }
                    }
                    Focus::Transport => {}
                }
            }
            // Fine level trim, from anywhere (as ⇧⌥↑ ⇧⌥↓, for terminals that
            // keep option to themselves).
            KeyCode::Char('+' | '=') => cmds.push(set_volume(step_up(current_db, 0.1))),
            KeyCode::Char('-') => cmds.push(set_volume(current_db - 0.1)),

            // Sections: ↑ ↓ move between counter, mixer and transport; ← →
            // choose a track in the mixer and nudge the tape on the counter.
            KeyCode::Up => self.focus = self.focus.up(),
            KeyCode::Down => self.focus = self.focus.down(),
            KeyCode::Left | KeyCode::Right if self.focus == Focus::Mixer => {
                let right = key.code == KeyCode::Right;
                let width = if sel < NUM_TRACKS && snap.is_stereo(sel) { 2 } else { 1 };
                let next = if right { (sel + width) % (MASTER + 1) } else { (sel + MASTER) % (MASTER + 1) };
                self.selected = if next < NUM_TRACKS && snap.is_stereo(next) { tape_core::pair_of(next) } else { next };
            }
            KeyCode::Left | KeyCode::Right if self.focus == Focus::Counter => {
                if snap.transport == TransportState::Recording {
                    self.info("Stop recording first");
                } else {
                    let half = info.sample_rate as i64 / 2;
                    cmds.push(Command::Nudge(if key.code == KeyCode::Right { half } else { -half }));
                }
            }
            KeyCode::Char(c @ '1'..='8') => {
                let t = (c as u8 - b'1') as usize;
                self.selected = if snap.is_stereo(t) { tape_core::pair_of(t) } else { t };
                self.focus = Focus::Mixer;
            }
            // k: the selected track and its neighbour (1–2, 3–4, 5–6, 7–8)
            // become one stereo track, or two mono tracks again.
            KeyCode::Char('k') => match track {
                None => self.info("Select a track to make stereo with `1–8`"),
                Some(_) if snap.transport == TransportState::Recording => self.info("Stop recording first"),
                Some(t) => {
                    let first = tape_core::pair_of(t as usize);
                    let on = !snap.is_stereo(first);
                    cmds.push(Command::SetLink { track: first as u8, on });
                    self.selected = first;
                    self.info(if on {
                        format!("Tracks {} + {} are one stereo track", first + 1, first + 2)
                    } else {
                        format!("Tracks {} and {} are mono again", first + 1, first + 2)
                    });
                }
            },

            // Per-track controls.
            KeyCode::Char(c @ ('z' | 'x' | 'Z' | 'X' | 'm' | 's' | 'a' | 'i' | 'I')) => {
                match track {
                    None => self.info("That control is for tracks; select one with `1–8`"),
                    Some(track) => {
                        let ts = snap.tracks[track as usize];
                        match c {
                            'z' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan - 0.1) }),
                            'x' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan + 0.1) }),
                            // Shift nudges by 1%.
                            'Z' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan - 0.01) }),
                            'X' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan + 0.01) }),
                            'm' => cmds.push(Command::SetMute { track, on: !ts.mute }),
                            's' => cmds.push(Command::SetSolo { track, on: !ts.solo }),
                            // Arming is per track: arm as many as you want to record at once.
                            'a' => cmds.push(Command::SetArm { track, armed: !ts.armed }),
                            _ => {
                                // A stereo pair takes two inputs side by side,
                                // not one of the device's and one of the computer's.
                                let pair = u16::from(snap.is_stereo(track as usize));
                                let n = (info.input_channels as u16).saturating_sub(pair).max(1);
                                let step = |ch: u16| if c == 'i' { (ch + 1) % n } else { (ch + n - 1) % n };
                                let mut channel = step(ts.input);
                                if pair == 1 && info.computer_input.is_some_and(|comp| channel + 1 == comp) {
                                    channel = step(channel);
                                }
                                cmds.push(Command::SetInput { track, channel });
                            }
                        }
                    }
                }
            }

            KeyCode::Char('n') => {
                if self.selected < MASTER {
                    self.naming = Some(self.names[self.selected].clone());
                } else {
                    self.info("The master can't be renamed: select a track with `1–8`");
                }
            }
            KeyCode::Char('N') => {
                if snap.transport == TransportState::Stopped {
                    let input = album::full_name(&self.song_root(info), &info.project_dir);
                    self.song_name = Some(NameSong { input, error: None, renaming: true });
                } else {
                    self.info("Stop first to rename the song");
                }
            }
            KeyCode::Char('A') => {
                if snap.transport == TransportState::Recording {
                    self.info("Stop recording first");
                } else {
                    for t in snap.armed_tracks() {
                        cmds.push(Command::SetArm { track: t as u8, armed: false });
                    }
                }
            }
            KeyCode::Char('g') => cmds.push(Command::CheckLevels),
            // [ ]: the input's own volume on the audio device, before Tejp
            // (what clips can only be turned down there).
            KeyCode::Char(c @ ('[' | ']')) => {
                let input = self.volume_input(snap);
                if info.is_computer(input) {
                    self.info("The computer's sound is set in the app playing it");
                    return cmds;
                }
                match self.input_volumes.get(&input).copied() {
                    Some(Some(v)) => {
                        let step = if c == ']' { v.step() } else { -v.step() };
                        self.input_volume_request = Some((input, (v.db + step).clamp(v.min_db, v.max_db)));
                    }
                    Some(None) => {
                        self.info(format!("Input {}'s level is set on the device: turn its gain knob", input + 1))
                    }
                    None => self.info(format!("Arm a track on input {} to set its volume", input + 1)),
                }
            }
            KeyCode::Char('o') => cmds.push(Command::SetMonitor(snap.monitor.next())),
            KeyCode::Char(',') => {
                self.track_info = false;
                self.phone_panel = false;
                self.settings = Some(0);
            }
            KeyCode::Char('w') => {
                self.track_info = false;
                self.settings = None;
                self.phone_panel = true;
            }
            KeyCode::Char('u') => cmds.push(Command::UndoLastTake),
            KeyCode::Char('U') => cmds.push(Command::RedoTake),
            KeyCode::Char('e') => self.prefix = Some(Prefix::Export),
            // L and R: set at the current position, or clear when already there.
            KeyCode::Char('<') => {
                let here = snap.position;
                cmds.push(Command::SetSongStart(if self.song.start == Some(here) { None } else { Some(here) }));
            }
            KeyCode::Char('>') => {
                let here = snap.position;
                cmds.push(Command::SetSongEnd(if self.song.end == Some(here) { None } else { Some(here) }));
            }
            KeyCode::Char('?') | KeyCode::Char('h') => self.help = true,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Enter => {
                // The panel is about tracks: from master, start at track 1.
                if self.selected == MASTER {
                    self.selected = 0;
                }
                self.track_info = true;
            }
            KeyCode::Esc => {}
            _ => {}
        }
        cmds
    }
}

impl App {
    /// A command from a remote (MIDI Machine Control, the phone remote):
    /// the same as the matching key, so stop steps through its returns like
    /// `.` does. Record only works when allowed in settings.
    pub fn remote(&mut self, from: RemoteFrom, cmd: Remote, snap: &Snapshot) -> Vec<Command> {
        let mut cmds = Vec::new();
        if from == RemoteFrom::Midi && !self.prefs.midi_remote {
            return cmds;
        }
        let who = from.label();
        let what = match cmd {
            Remote::Stop => {
                self.press(TransportKey::Stop, snap, &mut cmds);
                "stop"
            }
            Remote::Play => {
                self.press(TransportKey::Play, snap, &mut cmds);
                "play"
            }
            Remote::Pause => {
                let playing = snap.transport != TransportState::Stopped;
                cmds.push(if playing { Command::Stop } else { Command::Play });
                if playing { "pause" } else { "play" }
            }
            Remote::FastForward => {
                self.press(TransportKey::FastForward, snap, &mut cmds);
                "fast forward"
            }
            Remote::Rewind => {
                self.press(TransportKey::Rewind, snap, &mut cmds);
                "rewind"
            }
            Remote::Record if !self.prefs.remote_record => {
                self.info(format!("{who} record ignored: allow it in settings (`,`)"));
                return cmds;
            }
            Remote::Record => {
                self.press(TransportKey::Record, snap, &mut cmds);
                "record"
            }
            Remote::PunchOut => {
                if snap.transport == TransportState::Recording {
                    cmds.push(Command::Play);
                }
                "punch out"
            }
            Remote::Locate(frames) => {
                cmds.push(Command::Locate(frames));
                "locate"
            }
            Remote::Zero => {
                self.press(TransportKey::Zero, snap, &mut cmds);
                "return to zero"
            }
            Remote::SongStart => {
                cmds.push(Command::Locate(self.song.l()));
                "to L"
            }
            Remote::SongEnd => {
                cmds.push(Command::Locate(self.song.r()));
                "to R"
            }
            Remote::Wind(hundredths) => {
                // Sent many times a second while held: no message for it.
                if snap.transport != TransportState::Recording {
                    cmds.push(Command::Wind(hundredths as f32 / 100.0));
                }
                return cmds;
            }
            Remote::StorePoint(i) => {
                cmds.push(Command::StoreLocate(i));
                self.info(format!("{who}: set locate point {}", i + 1));
                return cmds;
            }
            Remote::Arm(t) => {
                let Some(ts) = snap.tracks.get(t as usize) else { return cmds };
                cmds.push(Command::SetArm { track: t, armed: !ts.armed });
                let what = if ts.armed { "disarmed" } else { "armed" };
                self.info(format!("{who}: track {} {what}", t + 1));
                return cmds;
            }
            Remote::SetArm(t, on) => {
                let Some(ts) = snap.tracks.get(t as usize) else { return cmds };
                if ts.armed != on {
                    cmds.push(Command::SetArm { track: t, armed: on });
                    self.info(format!("{who}: track {} {}", t + 1, if on { "armed" } else { "disarmed" }));
                }
                return cmds;
            }
            Remote::SetMute(t, on) => {
                let Some(ts) = snap.tracks.get(t as usize) else { return cmds };
                if ts.mute != on {
                    cmds.push(Command::SetMute { track: t, on });
                    self.info(format!("{who}: track {} {}", t + 1, if on { "muted" } else { "unmuted" }));
                }
                return cmds;
            }
            Remote::SetSolo(t, on) => {
                let Some(ts) = snap.tracks.get(t as usize) else { return cmds };
                if ts.solo != on {
                    cmds.push(Command::SetSolo { track: t, on });
                    self.info(format!("{who}: track {} {}", t + 1, if on { "soloed" } else { "unsoloed" }));
                }
                return cmds;
            }
            Remote::SetSongStart => {
                cmds.push(Command::SetSongStart(Some(snap.position)));
                self.info(format!("{who}: L set here"));
                return cmds;
            }
            Remote::SetSongEnd => {
                cmds.push(Command::SetSongEnd(Some(snap.position)));
                self.info(format!("{who}: R set here"));
                return cmds;
            }
            Remote::LocatePoint(i) => match snap.locates.get(i as usize) {
                Some(Some(_)) => {
                    cmds.push(Command::RecallLocate(i));
                    "locate point"
                }
                _ => {
                    self.info(format!("{who}: locate point {} is empty", i + 1));
                    return cmds;
                }
            },
        };
        if !cmds.is_empty() {
            self.info(format!("{who}: {what}"));
        }
        cmds
    }

    /// The marker before (or after) the tape: zero, L, R and the locate points.
    /// During a locate it counts from where the tape is heading, so quick
    /// presses step on through the markers.
    fn next_marker(&self, snap: &Snapshot, forward: bool) -> Option<u64> {
        let here = snap.locate_to.map_or(snap.position, |(to, _)| to);
        let marks = [Some(0), Some(self.song.l()), Some(self.song.r())].into_iter().chain(snap.locates).flatten();
        if forward { marks.filter(|&m| m > here).min() } else { marks.filter(|&m| m < here).max() }
    }

    /// A transport key, pressed with its shortcut.
    fn press(&mut self, key: TransportKey, snap: &Snapshot, cmds: &mut Vec<Command>) {
        match key {
            TransportKey::Rewind => cmds.push(Command::Rewind),
            TransportKey::Play => cmds.push(Command::Play),
            TransportKey::Stop => {
                // During a locate that ends stopped, the stop key goes on from
                // where the tape is heading: quick presses step down the chain.
                let mut snap = *snap;
                if let Some((to, true)) = snap.locate_to {
                    snap.position = to;
                    snap.transport = TransportState::Stopped;
                }
                let snap = &snap;
                if snap.transport != TransportState::Stopped {
                    cmds.push(Command::Stop);
                } else if let Some(to) = StopReturn::next(snap, &self.song) {
                    cmds.push(Command::Locate(to.position()));
                }
            }
            TransportKey::FastForward => cmds.push(Command::FastForward),
            TransportKey::Record => {
                if snap.any_armed() {
                    cmds.push(Command::Record);
                } else {
                    self.notify(Notice::Warn("Arm a track first: select it with `1–8` and press `a`".into()));
                }
            }
            TransportKey::Zero => cmds.push(Command::ReturnToZero),
        }
    }
}

/// Moving up from "off" jumps to a useful level instead of crawling up from -60.
fn step_up(db: f32, step: f32) -> f32 {
    if db <= VOL_MIN_DB { -40.0 } else { db + step }
}

/// Whole percent, so nudges never drift.
fn round_pan(p: f32) -> f32 {
    ((p * 100.0).round() / 100.0).clamp(-1.0, 1.0)
}
/// A falling meter that has dropped below `floor` (-80 dB) is silent, so a
/// still screen stops changing.
fn settle(level: f32, floor: f32) -> f32 {
    if level < floor { 0.0 } else { level }
}
