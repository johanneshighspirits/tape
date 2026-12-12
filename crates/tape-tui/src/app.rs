//! UI state and key handling. The UI owns no machine state: every key turns into
//! protocol commands computed from the latest engine snapshot.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tape_core::{Command, Meters, NUM_TRACKS, Snapshot, TransportState, VOL_MAX_DB, VOL_MIN_DB};
use tape_engine::{EngineInfo, Notice};

/// Column index of the master strip.
pub const MASTER: usize = NUM_TRACKS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prefix {
    Locate,
    Store,
}

pub struct App {
    pub selected: usize,
    pub prefix: Option<Prefix>,
    pub help: bool,
    pub status: Option<(Notice, Instant)>,
    /// Displayed meter levels (linear), with fall-back.
    pub input_level: f32,
    pub track_levels: [f32; NUM_TRACKS],
    pub master_levels: [f32; 2],
    pub input_clip_until: Option<Instant>,
    pub master_clip_until: Option<Instant>,
    pub quit: bool,
    started: Instant,
}

impl App {
    pub fn new() -> Self {
        Self {
            selected: 0,
            prefix: None,
            help: false,
            status: None,
            input_level: 0.0,
            track_levels: [0.0; NUM_TRACKS],
            master_levels: [0.0; 2],
            input_clip_until: None,
            master_clip_until: None,
            quit: false,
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
        let input = snap.armed_track().map(|t| meters.input[t]).unwrap_or(0.0);
        self.input_level = input.max(self.input_level * FALL);
        for (shown, new) in self.track_levels.iter_mut().zip(meters.track) {
            *shown = new.max(*shown * FALL);
        }
        for (shown, new) in self.master_levels.iter_mut().zip(meters.master) {
            *shown = new.max(*shown * FALL);
        }
        if input >= 0.999 {
            self.input_clip_until = Some(now + Duration::from_secs(2));
        }
        if meters.master.iter().any(|&m| m >= 0.999) {
            self.master_clip_until = Some(now + Duration::from_secs(2));
        }
    }

    pub fn input_clipping(&self) -> bool {
        self.input_clip_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn master_clipping(&self) -> bool {
        self.master_clip_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn handle_key(&mut self, key: KeyEvent, snap: &Snapshot, info: &EngineInfo) -> Vec<Command> {
        let mut cmds = Vec::new();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        if ctrl && key.code == KeyCode::Char('c') {
            self.quit = true;
            return cmds;
        }
        if self.help {
            self.help = false;
            return cmds;
        }
        if let Some(prefix) = self.prefix.take() {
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
                }
            }
            return cmds;
        }

        let sel = self.selected;
        let track = (sel < NUM_TRACKS).then_some(sel as u8);
        let current_db = if sel == MASTER { snap.master_db } else { snap.tracks[sel].volume_db };
        let set_volume = |db: f32| {
            let db = db.clamp(VOL_MIN_DB, VOL_MAX_DB);
            match track {
                Some(track) => Command::SetVolume { track, db },
                None => Command::SetMasterVolume(db),
            }
        };

        match key.code {
            // Transport.
            KeyCode::Char(' ') => cmds.push(if snap.transport == TransportState::Stopped {
                Command::Play
            } else {
                Command::Stop
            }),
            KeyCode::Char('p') => cmds.push(Command::Play),
            KeyCode::Char('r') => {
                if snap.armed_track().is_none() {
                    self.notify(Notice::Warn("Arm a track first: select it with 1–8 and press a".into()));
                } else {
                    cmds.push(Command::Record);
                }
            }
            KeyCode::Char('b') => cmds.push(Command::Rewind),
            KeyCode::Char('f') => cmds.push(Command::FastForward),
            KeyCode::Char('0') | KeyCode::Home => cmds.push(Command::ReturnToZero),
            KeyCode::Char('l') => self.prefix = Some(Prefix::Locate),
            KeyCode::Char('L') => self.prefix = Some(Prefix::Store),

            // Selection.
            KeyCode::Char(c @ '1'..='8') => self.selected = (c as u8 - b'1') as usize,
            KeyCode::Left => self.selected = (sel + MASTER) % (MASTER + 1),
            KeyCode::Right | KeyCode::Tab => self.selected = (sel + 1) % (MASTER + 1),

            // Faders.
            KeyCode::Up => cmds.push(set_volume(step_up(current_db, 1.0))),
            KeyCode::Down => cmds.push(set_volume(current_db - 1.0)),
            KeyCode::PageUp => cmds.push(set_volume(step_up(current_db, 6.0))),
            KeyCode::PageDown => cmds.push(set_volume(current_db - 6.0)),

            // Per-track controls.
            KeyCode::Char(c @ ('z' | 'x' | 'c' | 'm' | 's' | 'a' | 'i' | 'I')) => match track {
                None => self.info("That control is for tracks; select one with 1–8"),
                Some(track) => {
                    let ts = snap.tracks[track as usize];
                    match c {
                        'z' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan - 0.1) }),
                        'x' => cmds.push(Command::SetPan { track, pan: round_pan(ts.pan + 0.1) }),
                        'c' => cmds.push(Command::SetPan { track, pan: 0.0 }),
                        'm' => cmds.push(Command::SetMute { track, on: !ts.mute }),
                        's' => cmds.push(Command::SetSolo { track, on: !ts.solo }),
                        'a' => {
                            if ts.armed {
                                cmds.push(Command::SetArm { track, armed: false });
                            } else {
                                // v1: one armed track at a time.
                                for (other, o) in snap.tracks.iter().enumerate() {
                                    if o.armed {
                                        cmds.push(Command::SetArm { track: other as u8, armed: false });
                                    }
                                }
                                cmds.push(Command::SetArm { track, armed: true });
                            }
                        }
                        _ => {
                            let n = info.input_channels.max(1) as u16;
                            let channel = if c == 'i' { (ts.input + 1) % n } else { (ts.input + n - 1) % n };
                            cmds.push(Command::SetInput { track, channel });
                        }
                    }
                }
            },

            KeyCode::Char('o') => cmds.push(Command::SetMonitor(snap.monitor.next())),
            KeyCode::Char('u') => cmds.push(Command::UndoLastTake),
            KeyCode::Char('e') => {
                cmds.push(Command::Mixdown);
                self.info("Mixing down…");
            }
            KeyCode::Char('?') | KeyCode::Char('h') => self.help = true,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc => {}
            _ => {}
        }
        cmds
    }
}

/// Moving up from "off" jumps to a useful level instead of crawling up from -60.
fn step_up(db: f32, step: f32) -> f32 {
    if db <= VOL_MIN_DB { -40.0 } else { db + step }
}

fn round_pan(p: f32) -> f32 {
    ((p * 10.0).round() / 10.0).clamp(-1.0, 1.0)
}
