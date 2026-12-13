//! The deck: transport state machine plus track and mixer settings.
//!
//! The host (audio callback) owns one `Deck`, feeds it commands, and advances it
//! every audio block. It never allocates, so it is safe on a real-time thread.

use crate::protocol::*;
use crate::time::max_position;

/// Wind speed ramps from `WIND_START`× to `WIND_MAX`× over about two seconds.
const WIND_START: f64 = 2.0;
const WIND_MAX: f64 = 30.0;
const WIND_ACCEL_PER_SEC: f64 = 14.0;

#[derive(Debug, Clone)]
pub struct Deck {
    pub state: TransportState,
    pub position: u64,
    pub tracks: [TrackState; NUM_TRACKS],
    pub master_db: f32,
    pub monitor: MonitorMode,
    pub locates: [Option<u64>; NUM_LOCATES],
    /// Where the tape last started rolling (play or record from a stop, or a
    /// locate while playing). Stop returns here.
    pub play_start: Option<u64>,
    sample_rate: u32,
    wind_elapsed: u64,
    jumped: bool,
}

impl Deck {
    pub fn new(sample_rate: u32) -> Self {
        let mut tracks = [TrackState::default(); NUM_TRACKS];
        for (i, t) in tracks.iter_mut().enumerate() {
            t.input = i as u16;
        }
        Self {
            state: TransportState::Stopped,
            position: 0,
            tracks,
            master_db: 0.0,
            monitor: MonitorMode::Auto,
            locates: [None; NUM_LOCATES],
            play_start: None,
            sample_rate,
            wind_elapsed: 0,
            jumped: true,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn any_armed(&self) -> bool {
        self.tracks.iter().any(|t| t.armed)
    }

    /// Apply a command. Returns false for commands the deck does not handle
    /// (project-level commands such as undo and mixdown).
    pub fn handle(&mut self, cmd: &Command) -> bool {
        use TransportState::*;
        match *cmd {
            Command::Play => {
                if !self.state.wants_roll() {
                    self.play_start = Some(self.position);
                }
                self.state = Playing;
            }
            Command::Stop => self.state = Stopped,
            Command::Record => match self.state {
                Stopped | Playing if self.any_armed() => {
                    if self.state == Stopped {
                        self.play_start = Some(self.position);
                    }
                    self.state = Recording;
                }
                _ => {}
            },
            Command::Rewind => self.start_wind(Rewinding),
            Command::FastForward => self.start_wind(FastForwarding),
            Command::ReturnToZero => self.locate(0),
            Command::Locate(pos) => self.locate(pos),
            Command::StoreLocate(i) => {
                if let Some(slot) = self.locates.get_mut(i as usize) {
                    *slot = Some(self.position);
                }
            }
            Command::RecallLocate(i) => {
                if let Some(Some(pos)) = self.locates.get(i as usize).copied() {
                    self.locate(pos);
                }
            }
            Command::SetArm { track, armed } => {
                if let Some(t) = self.track_mut(track) {
                    t.armed = armed;
                }
            }
            Command::SetInput { track, channel } => {
                if let Some(t) = self.track_mut(track) {
                    t.input = channel;
                }
            }
            Command::SetVolume { track, db } => {
                if let Some(t) = self.track_mut(track) {
                    t.volume_db = clamp_db(db);
                }
            }
            Command::SetPan { track, pan } => {
                if let Some(t) = self.track_mut(track) {
                    t.pan = pan.clamp(-1.0, 1.0);
                }
            }
            Command::SetMute { track, on } => {
                if let Some(t) = self.track_mut(track) {
                    t.mute = on;
                }
            }
            Command::SetSolo { track, on } => {
                if let Some(t) = self.track_mut(track) {
                    t.solo = on;
                }
            }
            Command::SetMasterVolume(db) => self.master_db = clamp_db(db),
            Command::SetMonitor(mode) => self.monitor = mode,
            Command::UndoLastTake
            | Command::CheckLevels
            | Command::Export(_)
            | Command::SetSongStart(_)
            | Command::SetSongEnd(_)
            | Command::Refresh(_) => return false,
        }
        true
    }

    fn track_mut(&mut self, track: u8) -> Option<&mut TrackState> {
        self.tracks.get_mut(track as usize)
    }

    fn start_wind(&mut self, dir: TransportState) {
        if self.state != dir {
            self.state = dir;
            self.wind_elapsed = 0;
            self.jumped = true;
        }
    }

    /// Jump to a position. Playing keeps playing from there; anything else stops.
    fn locate(&mut self, pos: u64) {
        self.position = pos.min(max_position(self.sample_rate));
        if self.state == TransportState::Playing {
            self.play_start = Some(self.position);
        } else {
            self.state = TransportState::Stopped;
        }
        self.jumped = true;
    }

    /// True once after the position jumped (locate, wind). The host then re-cues
    /// its playback streams.
    pub fn take_jump(&mut self) -> bool {
        std::mem::take(&mut self.jumped)
    }

    /// Move the tape while winding. Call once per audio block of `frames`.
    pub fn wind(&mut self, frames: u32) {
        let secs = self.wind_elapsed as f64 / self.sample_rate as f64;
        let speed = (WIND_START + secs * WIND_ACCEL_PER_SEC).min(WIND_MAX);
        let delta = (frames as f64 * speed) as u64;
        self.wind_elapsed += frames as u64;
        match self.state {
            TransportState::Rewinding => {
                if delta >= self.position {
                    self.position = 0;
                    self.state = TransportState::Stopped;
                } else {
                    self.position -= delta;
                }
            }
            TransportState::FastForwarding => {
                let max = max_position(self.sample_rate);
                self.position = (self.position + delta).min(max);
                if self.position == max {
                    self.state = TransportState::Stopped;
                }
            }
            _ => {}
        }
    }

    /// Advance at play speed. Call once per audio block while rolling.
    pub fn advance(&mut self, frames: u32) {
        let max = max_position(self.sample_rate);
        self.position = (self.position + frames as u64).min(max);
        if self.position == max {
            self.state = TransportState::Stopped;
        }
    }

    /// Whether an armed track should hear its input instead of tape playback.
    pub fn monitors_input(&self, track: usize, rolling: bool) -> bool {
        if !self.tracks[track].armed {
            return false;
        }
        match self.monitor {
            MonitorMode::Auto => !rolling || self.state == TransportState::Recording,
            MonitorMode::Input => true,
            MonitorMode::Off => false,
        }
    }

    /// Whether a track should be writing audio right now.
    pub fn should_record(&self, track: usize, rolling: bool) -> bool {
        rolling && self.state == TransportState::Recording && self.tracks[track].armed
    }

    pub fn snapshot(&self, rolling: bool, recording: [bool; NUM_TRACKS]) -> Snapshot {
        let mut tracks = self.tracks;
        for (t, rec) in tracks.iter_mut().zip(recording) {
            t.recording = rec;
        }
        Snapshot {
            sample_rate: self.sample_rate,
            position: self.position,
            transport: self.state,
            rolling,
            tracks,
            master_db: self.master_db,
            monitor: self.monitor,
            locates: self.locates,
            play_start: self.play_start,
        }
    }
}

fn clamp_db(db: f32) -> f32 {
    if db.is_nan() {
        return 0.0;
    }
    db.clamp(VOL_MIN_DB, VOL_MAX_DB)
}

#[cfg(test)]
mod tests {
    use super::*;
    use TransportState::*;

    fn deck() -> Deck {
        let mut d = Deck::new(48_000);
        d.take_jump();
        d
    }

    #[test]
    fn record_needs_an_armed_track() {
        let mut d = deck();
        d.handle(&Command::Record);
        assert_eq!(d.state, Stopped);
        d.handle(&Command::SetArm { track: 2, armed: true });
        d.handle(&Command::Record);
        assert_eq!(d.state, Recording);
    }

    #[test]
    fn several_tracks_record_at_once() {
        let mut d = deck();
        for track in [0, 3, 7] {
            d.handle(&Command::SetArm { track, armed: true });
        }
        d.handle(&Command::Record);
        let recording: Vec<usize> = (0..NUM_TRACKS).filter(|&t| d.should_record(t, true)).collect();
        assert_eq!(recording, [0, 3, 7]);
    }

    #[test]
    fn punch_in_and_out() {
        let mut d = deck();
        d.handle(&Command::SetArm { track: 0, armed: true });
        d.handle(&Command::Play);
        d.handle(&Command::Record);
        assert_eq!(d.state, Recording);
        d.handle(&Command::Play);
        assert_eq!(d.state, Playing);
    }

    #[test]
    fn rewind_latches_and_stops_at_zero() {
        let mut d = deck();
        d.position = 48_000 * 10;
        d.handle(&Command::Rewind);
        assert!(d.take_jump());
        for _ in 0..10_000 {
            d.wind(512);
        }
        assert_eq!(d.position, 0);
        assert_eq!(d.state, Stopped);
    }

    #[test]
    fn wind_accelerates() {
        let mut d = deck();
        d.handle(&Command::FastForward);
        d.wind(48_000);
        let first = d.position;
        d.wind(48_000);
        assert!(d.position - first > first);
    }

    #[test]
    fn locate_keeps_playing_but_stops_recording() {
        let mut d = deck();
        d.handle(&Command::Play);
        d.position = 1000;
        d.handle(&Command::StoreLocate(1));
        d.position = 5000;
        d.handle(&Command::RecallLocate(1));
        assert_eq!((d.position, d.state), (1000, Playing));

        d.handle(&Command::SetArm { track: 0, armed: true });
        d.handle(&Command::Record);
        d.handle(&Command::ReturnToZero);
        assert_eq!((d.position, d.state), (0, Stopped));
    }

    #[test]
    fn play_start_is_where_the_tape_started_rolling() {
        let mut d = deck();
        d.position = 13_000;
        d.handle(&Command::Play);
        d.advance(5_123);
        d.handle(&Command::SetArm { track: 0, armed: true });
        d.handle(&Command::Record); // punch-in keeps the start
        d.handle(&Command::Stop);
        assert_eq!((d.position, d.play_start), (18_123, Some(13_000)));
        d.handle(&Command::Play);
        d.handle(&Command::Locate(40_000)); // a locate while playing restarts there
        assert_eq!(d.play_start, Some(40_000));
    }

    #[test]
    fn auto_monitoring() {
        let mut d = deck();
        d.handle(&Command::SetArm { track: 1, armed: true });
        assert!(d.monitors_input(1, false));
        assert!(!d.monitors_input(0, false));
        d.handle(&Command::Play);
        assert!(!d.monitors_input(1, true));
        d.handle(&Command::Record);
        assert!(d.monitors_input(1, true));
        d.handle(&Command::SetMonitor(MonitorMode::Off));
        assert!(!d.monitors_input(1, true));
    }
}
