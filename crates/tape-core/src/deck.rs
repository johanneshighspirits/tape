//! The deck: transport state machine plus track and mixer settings.
//!
//! The host (audio callback) owns one `Deck`, feeds it commands, and advances it
//! every audio block. It never allocates, so it is safe on a real-time thread.

use crate::protocol::*;
use crate::session::Session;
use crate::time::max_position;

/// Wind speed ramps from `WIND_START`× to `WIND_MAX`× over about two seconds.
const WIND_START: f64 = 2.0;
const WIND_MAX: f64 = 30.0;
const WIND_ACCEL_PER_SEC: f64 = 14.0;

/// Locating (RTZ, locate points, L and R) winds to the spot like an
/// autolocator, but quickly: this long for a long distance, shorter for a short
/// one, and an instant jump for a hop below `LOCATE_JUMP_SECS` of tape.
const LOCATE_MAX_SECS: f64 = 1.0;
const LOCATE_MIN_SECS: f64 = 0.3;
const LOCATE_JUMP_SECS: f64 = 0.05;
/// The locate takes 1/this of the distance (in seconds of tape), within the limits.
const LOCATE_SPEEDUP: f64 = 20.0;
/// A nudge moves the tape at a steady speed (× play speed), slow enough that
/// the wind sound lets you hear where a beat starts, like scrubbing. This is
/// the default; the scrub speed preference sets it.
pub const SCRUB_SPEED: f32 = 2.0;
const SCRUB_SPEED_RANGE: std::ops::RangeInclusive<f32> = 0.5..=8.0;
/// How long a `Command::Wind` lasts unless sent again, in seconds.
const HOLD_SECS: f64 = 0.5;

/// A locate in progress: the tape winds from `from` to `to`, speeding up and
/// slowing down, over `frames` frames of real time.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shuttle {
    from: u64,
    to: u64,
    frames: u64,
    elapsed: u64,
    /// Playing again on arrival, or stopped.
    resume: TransportState,
    /// Speed up and brake (a locate), or move at one speed (a nudge).
    eased: bool,
}

#[derive(Debug, Clone)]
pub struct Deck {
    pub state: TransportState,
    pub position: u64,
    pub tracks: [TrackState; NUM_TRACKS],
    pub master_db: f32,
    pub monitor: MonitorMode,
    pub tape: TapeMode,
    pub locates: [Option<u64>; NUM_LOCATES],
    /// Where the tape last started rolling (play or record from a stop, or a
    /// locate while playing). Stop returns here.
    pub play_start: Option<u64>,
    sample_rate: u32,
    wind_elapsed: u64,
    scrub_speed: f32,
    shuttle: Option<Shuttle>,
    /// A held wind (`Command::Wind`): speed (× play speed, signed), frames left.
    held: Option<(f64, u64)>,
    jumped: bool,
}

impl Deck {
    /// A deck with the song's saved settings.
    pub fn of_session(session: &Session) -> Self {
        let mut deck = Self::new(session.sample_rate);
        for cmd in session.restore_commands() {
            deck.handle(&cmd);
        }
        deck.locates = session.locates;
        deck
    }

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
            monitor: MonitorMode::Off,
            tape: TapeMode::default(),
            locates: [None; NUM_LOCATES],
            play_start: None,
            sample_rate,
            wind_elapsed: 0,
            scrub_speed: SCRUB_SPEED,
            shuttle: None,
            held: None,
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
        // Any transport command takes over from a held wind.
        if matches!(
            cmd,
            Command::Play
                | Command::Stop
                | Command::Record
                | Command::Rewind
                | Command::FastForward
                | Command::ReturnToZero
                | Command::Locate(_)
                | Command::Nudge(_)
                | Command::RecallLocate(_)
        ) {
            self.held = None;
        }
        match *cmd {
            Command::Play => {
                self.shuttle = None;
                if !self.state.wants_roll() {
                    self.play_start = Some(self.position);
                }
                self.state = Playing;
            }
            Command::Stop => {
                self.shuttle = None;
                self.state = Stopped;
            }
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
            Command::Nudge(by) => self.nudge(by),
            Command::Wind(speed) => self.hold_wind(speed as f64),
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
            // On a stereo pair these set both tracks.
            Command::SetArm { track, armed } => self.for_track(track, |t| t.armed = armed),
            Command::SetInput { track, channel } => {
                if self.is_linked(track) {
                    // The pair records two inputs side by side.
                    let first = pair_of(track as usize);
                    let channel = channel.saturating_sub((track as usize - first) as u16);
                    self.tracks[first].input = channel;
                    self.tracks[first + 1].input = channel + 1;
                } else if let Some(t) = self.track_mut(track) {
                    t.input = channel;
                }
            }
            Command::SetVolume { track, db } => self.for_track(track, |t| t.volume_db = clamp_db(db)),
            Command::SetPan { track, pan } => self.for_track(track, |t| t.pan = pan.clamp(-1.0, 1.0)),
            Command::SetMute { track, on } => self.for_track(track, |t| t.mute = on),
            Command::SetSolo { track, on } => self.for_track(track, |t| t.solo = on),
            Command::SetLink { track, on } => self.set_link(track, on),
            Command::SetMasterVolume(db) => self.master_db = clamp_db(db),
            Command::SetMonitor(mode) => self.monitor = mode,
            Command::SetTape(mode) => self.tape = mode,
            Command::SetScrubSpeed(speed) => {
                if speed.is_finite() {
                    self.scrub_speed = speed.clamp(*SCRUB_SPEED_RANGE.start(), *SCRUB_SPEED_RANGE.end());
                }
            }
            Command::UndoLastTake
            | Command::RedoTake
            | Command::CheckLevels
            | Command::Export(_)
            | Command::SetSongStart(_)
            | Command::SetSongEnd(_)
            | Command::MarkSound
            | Command::Refresh(_) => return false,
        }
        true
    }

    fn track_mut(&mut self, track: u8) -> Option<&mut TrackState> {
        self.tracks.get_mut(track as usize)
    }

    fn is_linked(&self, track: u8) -> bool {
        (track as usize) < NUM_TRACKS && self.tracks[pair_of(track as usize)].linked
    }

    /// Change a track, or both tracks of its stereo pair.
    fn for_track(&mut self, track: u8, change: impl Fn(&mut TrackState)) {
        if self.is_linked(track) {
            let first = pair_of(track as usize);
            change(&mut self.tracks[first]);
            change(&mut self.tracks[first + 1]);
        } else if let Some(t) = self.track_mut(track) {
            change(t);
        }
    }

    /// Link a pair into one stereo track: it takes the first track's level,
    /// mute, solo and arm, a centered pan (the stereo picture as recorded) and
    /// two inputs side by side. Unlinking leaves both tracks as they were,
    /// panned to their sides.
    fn set_link(&mut self, track: u8, on: bool) {
        let first = pair_of(track as usize);
        if first + 1 >= NUM_TRACKS || self.tracks[first].linked == on {
            return;
        }
        if on {
            let lead = self.tracks[first];
            let second = &mut self.tracks[first + 1];
            second.volume_db = lead.volume_db;
            second.mute = lead.mute;
            second.solo = lead.solo;
            second.armed = lead.armed;
            second.input = lead.input + 1;
            self.tracks[first].pan = 0.0;
            self.tracks[first + 1].pan = 0.0;
        } else {
            let (l, r) = stereo_pans(self.tracks[first].pan);
            self.tracks[first].pan = l;
            self.tracks[first + 1].pan = r;
        }
        self.tracks[first].linked = on;
    }

    fn start_wind(&mut self, dir: TransportState) {
        // A key press takes over from a locate in progress.
        if self.state != dir || self.shuttle.take().is_some() {
            self.state = dir;
            self.wind_elapsed = 0;
            self.jumped = true;
        }
    }

    /// Jump to a position. Playing keeps playing from there; anything else stops.
    /// Go to a position: wind there quickly (see `LOCATE_MAX_SECS`). Playing
    /// plays on from there; anything else stops there.
    fn locate(&mut self, pos: u64) {
        let pos = pos.min(max_position(self.sample_rate));
        // A locate during a locate keeps the plan for after it.
        let resume = match self.shuttle.take() {
            Some(s) => s.resume,
            None if self.state == TransportState::Playing => TransportState::Playing,
            None => TransportState::Stopped,
        };
        if resume == TransportState::Playing {
            self.play_start = Some(pos);
        }
        self.jumped = true;
        let rate = self.sample_rate as f64;
        let secs = pos.abs_diff(self.position) as f64 / rate;
        if secs < LOCATE_JUMP_SECS {
            self.position = pos;
            self.state = resume;
            return;
        }
        let duration = (secs / LOCATE_SPEEDUP).clamp(LOCATE_MIN_SECS, LOCATE_MAX_SECS);
        self.shuttle = Some(Shuttle {
            from: self.position,
            to: pos,
            frames: (duration * rate) as u64,
            elapsed: 0,
            resume,
            eased: true,
        });
        self.state = if pos < self.position { TransportState::Rewinding } else { TransportState::FastForwarding };
    }

    /// Move the tape a little, at a steady slow speed so the wind sound plays
    /// the music as it passes. Another nudge on the way adds to it; a locate on
    /// the way is cut short and nudged from where it was heading. Playing plays
    /// on from the new spot.
    fn nudge(&mut self, by: i64) {
        if self.state == TransportState::Recording {
            return;
        }
        let (from, base, resume) = match self.shuttle.take() {
            Some(s) => (self.position, s.to, s.resume),
            None if self.state == TransportState::Playing => (self.position, self.position, TransportState::Playing),
            None => (self.position, self.position, TransportState::Stopped),
        };
        let to = base.saturating_add_signed(by).min(max_position(self.sample_rate));
        if resume == TransportState::Playing {
            self.play_start = Some(to);
        }
        self.jumped = true;
        if to == from {
            self.state = resume;
            return;
        }
        let frames = (to.abs_diff(from) as f64 / self.scrub_speed as f64) as u64;
        self.shuttle = Some(Shuttle { from, to, frames, elapsed: 0, resume, eased: false });
        self.state = if to < from { TransportState::Rewinding } else { TransportState::FastForwarding };
    }

    /// Wind at `speed` for a moment (see `Command::Wind`).
    fn hold_wind(&mut self, speed: f64) {
        if self.state == TransportState::Recording {
            return;
        }
        if speed == 0.0 || !speed.is_finite() {
            if self.held.take().is_some() {
                self.state = TransportState::Stopped;
            }
            return;
        }
        let speed = speed.signum() * speed.abs().clamp(0.25, WIND_MAX);
        let dir = if speed < 0.0 { TransportState::Rewinding } else { TransportState::FastForwarding };
        if self.state != dir || self.held.is_none() {
            self.jumped = true;
        }
        self.shuttle = None;
        self.state = dir;
        self.held = Some((speed, (HOLD_SECS * self.sample_rate as f64) as u64));
    }

    /// True while the tape moves slowly enough to hear it like scrubbing: a
    /// nudge, or a slow held wind.
    pub fn scrubbing(&self) -> bool {
        self.shuttle.is_some_and(|s| !s.eased) || self.held.is_some_and(|(v, _)| v.abs() <= 8.0)
    }

    /// True while a locate is winding the tape.
    pub fn locating(&self) -> bool {
        self.shuttle.is_some()
    }

    /// True once after the position jumped (locate, wind). The host then re-cues
    /// its playback streams.
    pub fn take_jump(&mut self) -> bool {
        std::mem::take(&mut self.jumped)
    }

    /// Move the tape while winding. Call once per audio block of `frames`.
    pub fn wind(&mut self, frames: u32) {
        if let Some(s) = &mut self.shuttle {
            s.elapsed += frames as u64;
            let t = (s.elapsed as f64 / s.frames.max(1) as f64).min(1.0);
            // A locate eases in and out, like reels speeding up and braking.
            let k = if s.eased { t * t * (3.0 - 2.0 * t) } else { t };
            self.position = (s.from as f64 + (s.to as f64 - s.from as f64) * k).round() as u64;
            if t >= 1.0 {
                self.position = s.to;
                self.state = s.resume;
                self.shuttle = None;
                self.jumped = true;
            }
            return;
        }
        let secs = self.wind_elapsed as f64 / self.sample_rate as f64;
        let speed = match &mut self.held {
            Some((_, left)) if *left <= frames as u64 => {
                // Not sent again in time: let go.
                self.held = None;
                self.state = TransportState::Stopped;
                return;
            }
            Some((v, left)) => {
                *left -= frames as u64;
                v.abs()
            }
            None => (WIND_START + secs * WIND_ACCEL_PER_SEC).min(WIND_MAX),
        };
        let delta = (frames as f64 * speed) as u64;
        self.wind_elapsed += frames as u64;
        match self.state {
            TransportState::Rewinding => {
                if delta >= self.position {
                    self.position = 0;
                    self.state = TransportState::Stopped;
                    self.held = None;
                } else {
                    self.position -= delta;
                }
            }
            TransportState::FastForwarding => {
                let max = max_position(self.sample_rate);
                self.position = (self.position + delta).min(max);
                if self.position == max {
                    self.state = TransportState::Stopped;
                    self.held = None;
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

    /// What a track plays into the mixer. A track that is recording never
    /// plays what is on it: its input with monitoring on, else silence. Armed
    /// tracks play their tape while playing (to hear where to punch in), and
    /// their input while stopped with monitoring on.
    pub fn source(&self, track: usize, rolling: bool) -> Source {
        let t = &self.tracks[track];
        if !t.armed {
            return Source::Tape;
        }
        let on = self.monitor == MonitorMode::On;
        if self.state == TransportState::Recording {
            if on { Source::Input } else { Source::Silence }
        } else if !rolling && on {
            Source::Input
        } else {
            Source::Tape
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
            tape: self.tape,
            locates: self.locates,
            play_start: self.play_start,
            locate_to: self.shuttle.map(|s| (s.to, s.resume == TransportState::Stopped)),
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

    #[test]
    fn a_stereo_pair_shares_its_settings() {
        let mut d = Deck::new(48_000);
        d.handle(&Command::SetVolume { track: 2, db: -6.0 });
        d.handle(&Command::SetInput { track: 2, channel: 4 });
        d.handle(&Command::SetPan { track: 3, pan: 0.5 });
        d.handle(&Command::SetLink { track: 3, on: true });
        let (a, b) = (d.tracks[2], d.tracks[3]);
        assert!(a.linked && !b.linked, "the flag sits on the first track");
        assert_eq!((b.volume_db, b.input), (-6.0, 5), "the second follows the first; inputs side by side");
        assert_eq!((a.pan, b.pan), (0.0, 0.0), "a centered stereo picture");
        for cmd in [
            Command::SetVolume { track: 3, db: -3.0 },
            Command::SetMute { track: 2, on: true },
            Command::SetSolo { track: 3, on: true },
            Command::SetArm { track: 3, armed: true },
            Command::SetPan { track: 3, pan: -0.4 },
        ] {
            d.handle(&cmd);
        }
        let (a, b) = (d.tracks[2], d.tracks[3]);
        assert_eq!((a.volume_db, a.mute, a.solo, a.armed, a.pan), (-3.0, true, true, true, -0.4));
        assert_eq!((b.volume_db, b.mute, b.solo, b.armed, b.pan), (a.volume_db, a.mute, a.solo, a.armed, a.pan));
        d.handle(&Command::SetInput { track: 3, channel: 7 });
        assert_eq!((d.tracks[2].input, d.tracks[3].input), (6, 7), "either side picks the pair's inputs");
        assert_eq!(d.tracks[1].volume_db, 0.0, "other tracks untouched");

        // Unlinked: two mono tracks, each where it was heard.
        d.handle(&Command::SetLink { track: 2, on: false });
        assert!(!d.tracks[2].linked);
        assert_eq!((d.tracks[2].pan, d.tracks[3].pan), stereo_pans(-0.4));
        d.handle(&Command::SetVolume { track: 2, db: 0.0 });
        assert_eq!(d.tracks[3].volume_db, -3.0, "independent again");
    }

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

    /// Run a locate to the end, as the audio callback would.
    fn settle(d: &mut Deck) {
        while d.state.is_winding() {
            d.wind(512);
        }
    }

    #[test]
    fn locate_keeps_playing_but_stops_recording() {
        let mut d = deck();
        d.handle(&Command::Play);
        d.position = 1000;
        d.handle(&Command::StoreLocate(1));
        d.position = 500_000;
        d.handle(&Command::RecallLocate(1));
        settle(&mut d);
        assert_eq!((d.position, d.state), (1000, Playing));

        d.handle(&Command::SetArm { track: 0, armed: true });
        d.handle(&Command::Record);
        d.handle(&Command::ReturnToZero);
        settle(&mut d);
        assert_eq!((d.position, d.state), (0, Stopped));
    }

    #[test]
    fn locating_winds_there_within_a_second() {
        let mut d = deck();
        d.position = 48_000 * 180; // 3 minutes in
        d.handle(&Command::ReturnToZero);
        assert_eq!(d.state, Rewinding, "it winds, with the REW key lit");
        let mut frames = 0;
        let mut last = d.position;
        while d.state.is_winding() {
            d.wind(512);
            frames += 512;
            assert!(d.position <= last, "only backwards");
            last = d.position;
        }
        assert_eq!((d.position, d.state), (0, Stopped));
        assert!((48_000..48_000 + 512).contains(&frames), "one second for a long way: {frames}");

        // Short hops are quicker; tiny ones jump.
        d.handle(&Command::Locate(48_000 * 2));
        assert_eq!(d.state, FastForwarding);
        let mut frames = 0;
        while d.state.is_winding() {
            d.wind(512);
            frames += 512;
        }
        assert!(frames <= 48_000 * 3 / 10 + 512, "{frames}");
        d.handle(&Command::Locate(48_000 * 2 + 100));
        assert_eq!((d.position, d.state), (48_000 * 2 + 100, Stopped));
    }

    #[test]
    fn a_held_wind_runs_at_its_speed_and_lets_go_by_itself() {
        let mut d = deck();
        d.position = 48_000 * 10;
        d.handle(&Command::Wind(-3.0));
        assert_eq!(d.state, Rewinding);
        assert!(d.scrubbing(), "slow: heard like scrubbing");
        d.wind(4800);
        assert_eq!(d.position, 48_000 * 10 - 14_400, "a steady 3×, no speeding up");
        // Faster, forwards: sent again, it keeps going.
        d.handle(&Command::Wind(20.0));
        assert_eq!(d.state, FastForwarding);
        assert!(!d.scrubbing());
        for _ in 0..4 {
            d.wind(4800);
        }
        assert_eq!(d.state, FastForwarding);
        // Not sent again within half a second: it stops.
        for _ in 0..2 {
            d.wind(4800);
        }
        assert_eq!(d.state, Stopped);
        // 0 stops at once; play takes over.
        d.handle(&Command::Wind(5.0));
        d.handle(&Command::Wind(0.0));
        assert_eq!(d.state, Stopped);
        d.handle(&Command::Wind(5.0));
        d.handle(&Command::Play);
        assert_eq!(d.state, Playing);
        for _ in 0..20 {
            d.advance(4800);
        }
        assert_eq!(d.state, Playing, "the old hold doesn't stop play");
        // Never while recording.
        d.tracks[0].armed = true;
        d.handle(&Command::Record);
        d.handle(&Command::Wind(5.0));
        assert_eq!(d.state, Recording);
    }

    #[test]
    fn nudges_scrub_slowly_but_not_while_recording() {
        let mut d = deck();
        d.position = 48_000;
        d.handle(&Command::Nudge(-24_000));
        assert_eq!(d.state, Rewinding, "it winds, so the wind sound plays");
        d.wind(4800);
        assert_eq!(d.position, 48_000 - 9600, "at a steady 2× speed");
        assert!(d.scrubbing());
        // A second nudge on the way adds to the first.
        d.handle(&Command::Nudge(-24_000));
        settle(&mut d);
        assert_eq!((d.position, d.state), (0, Stopped));
        d.handle(&Command::Nudge(-48_000));
        assert_eq!((d.position, d.state), (0, Stopped), "stops at the start");
        d.handle(&Command::Play);
        d.handle(&Command::Nudge(24_000));
        assert_eq!(d.play_start, Some(24_000));
        settle(&mut d);
        assert_eq!((d.position, d.state), (24_000, Playing));
        d.handle(&Command::SetArm { track: 0, armed: true });
        d.handle(&Command::Record);
        d.handle(&Command::Nudge(24_000));
        assert_eq!(d.position, 24_000, "no nudging a take");
    }

    #[test]
    fn keys_take_over_from_a_locate() {
        let mut d = deck();
        d.position = 48_000 * 60;
        d.handle(&Command::ReturnToZero);
        d.wind(4800);
        d.handle(&Command::Stop);
        assert!(d.position > 0 && d.state == Stopped, "stop halts it where it is");
        d.handle(&Command::Locate(48_000 * 120));
        d.handle(&Command::FastForward);
        assert!(!d.locating(), "a wind key turns it into a normal wind");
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
    fn what_tracks_play() {
        let mut d = deck();
        assert_eq!(d.monitor, MonitorMode::Off, "off by default");
        d.handle(&Command::SetArm { track: 1, armed: true });
        // Off: an armed track plays its tape, but never while recording.
        assert_eq!(d.source(1, false), Source::Tape);
        d.handle(&Command::Play);
        assert_eq!(d.source(1, true), Source::Tape, "playing: hear where to punch in");
        d.handle(&Command::Record);
        assert_eq!(d.source(1, true), Source::Silence, "recording: what was there is gone");
        assert_eq!(d.source(0, true), Source::Tape, "other tracks play on");
        // On: the input while stopped or recording.
        d.handle(&Command::SetMonitor(MonitorMode::On));
        assert_eq!(d.source(1, true), Source::Input);
        d.handle(&Command::Stop);
        assert_eq!(d.source(1, false), Source::Input);
        assert_eq!(d.source(0, false), Source::Tape);
        d.handle(&Command::Play);
        assert_eq!(d.source(1, true), Source::Tape);
    }

    #[test]
    fn songs_saved_with_the_old_monitor_modes_still_open() {
        let mode = |s: &str| serde_json::from_str::<MonitorMode>(s).unwrap();
        assert_eq!(mode("\"Auto\""), MonitorMode::Off);
        assert_eq!(mode("\"Input\""), MonitorMode::On);
        assert_eq!(mode("\"Off\""), MonitorMode::Off);
    }
}
