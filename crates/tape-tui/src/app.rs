//! UI state and key handling. The UI owns no machine state: every key turns into
//! protocol commands computed from the latest engine snapshot.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tape_core::{Command, ExportKind, Meters, NUM_TRACKS, Snapshot, TapeMode, TransportState, VOL_MAX_DB, VOL_MIN_DB};
use tape_engine::{EngineInfo, Notice};

/// Column index of the master strip.
pub const MASTER: usize = NUM_TRACKS;

/// Longest track name: it has to fit a mixer column.
pub const NAME_MAX: usize = 7;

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
    fn up(self) -> Self {
        match self {
            Focus::Transport => Focus::Mixer,
            Focus::Mixer | Focus::Counter => Focus::Counter,
        }
    }

    fn down(self) -> Self {
        match self {
            Focus::Counter => Focus::Mixer,
            Focus::Mixer | Focus::Transport => Focus::Transport,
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

/// Where the stop key sends a stopped tape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReturn {
    /// Back to where play last started.
    PlayStart(u64),
    /// Then on to L.
    L(u64),
}

impl StopReturn {
    /// For a stopped tape: the play start first, then L, then nowhere. `l` is
    /// the L marker (or 0).
    pub fn next(snap: &Snapshot, l: u64) -> Option<Self> {
        if snap.transport != TransportState::Stopped || snap.position == l {
            return None;
        }
        match snap.play_start {
            Some(p) if p != snap.position && p != l => Some(StopReturn::PlayStart(p)),
            _ => Some(StopReturn::L(l)),
        }
    }

    pub fn position(self) -> u64 {
        match self {
            StopReturn::PlayStart(p) | StopReturn::L(p) => p,
        }
    }
}

pub struct App {
    /// The selected track (or MASTER): what the mixer keys change.
    pub selected: usize,
    pub focus: Focus,
    pub prefix: Option<Prefix>,
    pub help: bool,
    /// The track info panel is open (enter): where the tracks have audio.
    pub track_info: bool,
    /// Per track: where it has audio and how many takes it holds. Filled by
    /// the main loop while the track info panel is open.
    pub audio: [(Vec<(u64, u64)>, usize); NUM_TRACKS],
    pub status: Option<(Notice, Instant)>,
    /// Displayed meter levels (linear), with fall-back. Inputs are per track
    /// and only move for armed tracks.
    pub input_levels: [f32; NUM_TRACKS],
    pub track_levels: [f32; NUM_TRACKS],
    pub master_levels: [f32; 2],
    pub input_clip_until: [Option<Instant>; NUM_TRACKS],
    pub master_clip_until: Option<Instant>,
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
    pub song: SongView,
    /// Seconds left in a running level check.
    pub checking: Option<f32>,
    started: Instant,
}

impl App {
    pub fn new() -> Self {
        Self {
            selected: 0,
            focus: Focus::Transport,
            prefix: None,
            help: false,
            track_info: false,
            audio: Default::default(),
            status: None,
            input_levels: [0.0; NUM_TRACKS],
            track_levels: [0.0; NUM_TRACKS],
            master_levels: [0.0; 2],
            input_clip_until: [None; NUM_TRACKS],
            master_clip_until: None,
            quit: false,
            quit_all: false,
            back_to_songs: false,
            names: Default::default(),
            naming: None,
            renamed: None,
            song: SongView::default(),
            checking: None,
            started: Instant::now(),
        }
    }

    /// True during the "on" half of the lamp blink cycle.
    pub fn blink_on(&self) -> bool {
        (self.started.elapsed().as_millis() / 400).is_multiple_of(2)
    }

    pub fn notify(&mut self, n: Notice) {
        self.status = Some((n, Instant::now()));
    }

    fn info(&mut self, text: impl Into<String>) {
        self.notify(Notice::Info(text.into()));
    }

    pub fn status_text(&self) -> Option<&Notice> {
        self.status.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(8)).map(|(n, _)| n)
    }

    pub fn update_meters(&mut self, snap: &Snapshot, meters: &Meters) {
        const FALL: f32 = 0.82;
        let now = Instant::now();
        for t in 0..NUM_TRACKS {
            let input = if snap.tracks[t].armed { meters.input[t] } else { 0.0 };
            self.input_levels[t] = input.max(self.input_levels[t] * FALL);
            if input >= tape_core::level::CLIP_LEVEL {
                self.input_clip_until[t] = Some(now + Duration::from_secs(2));
            }
        }
        for (shown, new) in self.track_levels.iter_mut().zip(meters.track) {
            *shown = new.max(*shown * FALL);
        }
        for (shown, new) in self.master_levels.iter_mut().zip(meters.master) {
            *shown = new.max(*shown * FALL);
        }
        if meters.master.iter().any(|&m| m >= 0.999) {
            self.master_clip_until = Some(now + Duration::from_secs(2));
        }
    }

    pub fn input_clipping(&self, track: usize) -> bool {
        self.input_clip_until[track].is_some_and(|t| Instant::now() < t)
    }

    pub fn master_clipping(&self) -> bool {
        self.master_clip_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn handle_key(&mut self, key: KeyEvent, snap: &Snapshot, info: &EngineInfo) -> Vec<Command> {
        let mut cmds = Vec::new();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        if ctrl && key.code == KeyCode::Char('c') {
            self.quit = true;
            self.quit_all = true;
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
        if self.help {
            self.help = false;
            return cmds;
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
                    KeyCode::Char('w') => ExportKind::Mix,
                    KeyCode::Char('m') => ExportKind::MixAndMp3,
                    KeyCode::Char('t') => ExportKind::Tracks,
                    _ => return cmds,
                };
                cmds.push(Command::Export(kind));
                self.info("Exporting…");
                return cmds;
            }
            if prefix == Prefix::Locate {
                match key.code {
                    KeyCode::Char('<') => cmds.push(Command::Locate(self.song.l())),
                    KeyCode::Char('>') => cmds.push(Command::Locate(self.song.r())),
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
                            self.info(format!("Locate point {} is empty (store with L then {})", slot + 1, slot + 1));
                        }
                    }
                    Prefix::Store => {
                        cmds.push(Command::StoreLocate(slot));
                        self.info(format!("Stored locate point {}", slot + 1));
                    }
                    Prefix::Export => unreachable!("handled above"),
                }
            }
            return cmds;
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
            // Stop; pressed again, back to where play started; again, to L.
            KeyCode::Char('.') => self.press(TransportKey::Stop, snap, &mut cmds),
            KeyCode::Char('r') => self.press(TransportKey::Record, snap, &mut cmds),
            KeyCode::Char('b') => self.press(TransportKey::Rewind, snap, &mut cmds),
            KeyCode::Char('f') => self.press(TransportKey::FastForward, snap, &mut cmds),
            KeyCode::Char('0') | KeyCode::Home => self.press(TransportKey::Zero, snap, &mut cmds),
            KeyCode::Char('l') => self.prefix = Some(Prefix::Locate),
            KeyCode::Char('L') => self.prefix = Some(Prefix::Store),

            // Faders. Shift + ↑ ↓ nudges by 0.1 dB.
            KeyCode::Up if shift => cmds.push(set_volume(step_up(current_db, 0.1))),
            KeyCode::Down if shift => cmds.push(set_volume(current_db - 0.1)),
            KeyCode::Char('+' | '=') => cmds.push(set_volume(step_up(current_db, 1.0))),
            KeyCode::Char('-') => cmds.push(set_volume(current_db - 1.0)),

            // Sections: ↑ ↓ move between counter, mixer and transport; ← → choose a track.
            KeyCode::Up => self.focus = self.focus.up(),
            KeyCode::Down => self.focus = self.focus.down(),
            KeyCode::Left | KeyCode::Right if self.focus == Focus::Mixer => {
                let step = if key.code == KeyCode::Right { 1 } else { MASTER };
                self.selected = (sel + step) % (MASTER + 1);
            }
            KeyCode::Char(c @ '1'..='8') => {
                self.selected = (c as u8 - b'1') as usize;
                self.focus = Focus::Mixer;
            }
            KeyCode::PageUp => cmds.push(set_volume(step_up(current_db, 6.0))),
            KeyCode::PageDown => cmds.push(set_volume(current_db - 6.0)),

            // Per-track controls.
            KeyCode::Char(c @ ('z' | 'x' | 'Z' | 'X' | 'c' | 'm' | 's' | 'a' | 'i' | 'I')) => {
                match track {
                    None => self.info("That control is for tracks; select one with 1–8"),
                    Some(track) => {
                        let ts = snap.tracks[track as usize];
                        match c {
                            'z' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan - 0.1) }),
                            'x' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan + 0.1) }),
                            // Shift nudges by 1%.
                            'Z' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan - 0.01) }),
                            'X' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan + 0.01) }),
                            'c' => cmds.push(Command::SetPan { track, pan: 0.0 }),
                            'm' => cmds.push(Command::SetMute { track, on: !ts.mute }),
                            's' => cmds.push(Command::SetSolo { track, on: !ts.solo }),
                            // Arming is per track: arm as many as you want to record at once.
                            'a' => cmds.push(Command::SetArm { track, armed: !ts.armed }),
                            _ => {
                                let n = info.input_channels.max(1) as u16;
                                let channel = if c == 'i' { (ts.input + 1) % n } else { (ts.input + n - 1) % n };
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
                    self.info("The master can't be renamed: select a track with 1–8");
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
            KeyCode::Char('o') => cmds.push(Command::SetMonitor(snap.monitor.next())),
            KeyCode::Char('t') => {
                let mode = snap.tape.next();
                cmds.push(Command::SetTape(mode));
                self.info(match mode {
                    TapeMode::Off => "Tape off: the tracks play clean",
                    TapeMode::Light => "Tape light: a touch of warmth",
                    TapeMode::Hot => "Tape hot: more glue and warmth, still subtle",
                    TapeMode::Distorted => "Tape distorted: driven hard, audible saturation and squash",
                });
            }
            KeyCode::Char('u') => cmds.push(Command::UndoLastTake),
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
                } else if let Some(to) = StopReturn::next(snap, self.song.l()) {
                    cmds.push(Command::Locate(to.position()));
                }
            }
            TransportKey::FastForward => cmds.push(Command::FastForward),
            TransportKey::Record => {
                if snap.any_armed() {
                    cmds.push(Command::Record);
                } else {
                    self.notify(Notice::Warn("Arm a track first: select it with 1–8 and press a".into()));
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
