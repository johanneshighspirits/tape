//! The control protocol: every front end talks to the engine only through these types.
//!
//! All types are plain data (`Copy` where possible) and serde-serializable, so they
//! can cross a lock-free queue, a socket or a WebAssembly boundary unchanged.

use serde::{Deserialize, Serialize};

/// Number of tape tracks.
pub const NUM_TRACKS: usize = 8;
/// Number of locate (memory) points.
pub const NUM_LOCATES: usize = 4;
/// Fader floor. At or below this value the channel is off.
pub const VOL_MIN_DB: f32 = -60.0;
/// Fader ceiling.
pub const VOL_MAX_DB: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransportState {
    Stopped,
    Playing,
    Recording,
    Rewinding,
    FastForwarding,
}

impl TransportState {
    pub fn is_winding(self) -> bool {
        matches!(self, Self::Rewinding | Self::FastForwarding)
    }
    /// Playing or recording: the tape should be moving at normal speed.
    pub fn wants_roll(self) -> bool {
        matches!(self, Self::Playing | Self::Recording)
    }
}

/// Whether armed tracks' inputs are heard through Tejp. Off by default: the
/// round trip through the computer lags, and most interfaces monitor directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MonitorMode {
    /// Armed tracks play their input while stopped or recording.
    #[serde(alias = "Input")]
    On,
    /// Inputs are not heard here (songs saved with the old "auto" open as off).
    #[default]
    #[serde(alias = "Auto")]
    Off,
}

impl MonitorMode {
    pub fn next(self) -> Self {
        match self {
            Self::On => Self::Off,
            Self::Off => Self::On,
        }
    }
    pub fn prev(self) -> Self {
        self.next()
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// What a track plays into the mixer right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Tape,
    Input,
    Silence,
}

/// How hard the tracks hit the (simulated) tape: saturation, soft highs and
/// a little compression, set for the whole song. See `tape.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TapeMode {
    /// Clean: the recorded files as they are.
    Off,
    /// A touch of tape: warmth and gentle peak rounding at normal levels.
    #[default]
    Light,
    /// Tape run hot: more glue and warmth, still subtle.
    Hot,
    /// Driven hard: audible saturation and squash.
    Distorted,
}

impl TapeMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Light,
            Self::Light => Self::Hot,
            Self::Hot => Self::Distorted,
            Self::Distorted => Self::Off,
        }
    }
    pub fn prev(self) -> Self {
        self.next().next().next()
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Light => "light",
            Self::Hot => "hot",
            Self::Distorted => "distorted",
        }
    }
}

/// What an export writes. Every export covers the song from L to R.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportKind {
    /// The master bus as a stereo 24-bit WAV.
    Mix,
    /// The master bus as a stereo WAV plus a 320 kbps MP3.
    MixAndMp3,
    /// The master bus as a 320 kbps MP3 only, kept with the mixdowns.
    Mp3,
    /// The master bus as a 320 kbps MP3 only, to share as a listening link.
    Share,
    /// One mono 24-bit WAV per track, unprocessed (no fader, pan or mute), all
    /// the same length with silence where nothing is recorded. For a DAW.
    Tracks,
}

/// A command from a front end. Track indexes are 0-based.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Command {
    // Transport (latching, like a tape deck).
    Play,
    Stop,
    /// From stop: record + play. While playing: punch in.
    Record,
    Rewind,
    FastForward,
    ReturnToZero,
    /// Jump to an absolute position in frames.
    Locate(u64),
    /// Move the tape by this many frames at once (no wind), e.g. to step back
    /// half a second. Ignored while recording.
    Nudge(i64),
    /// Wind at this speed (× play speed, negative backwards), like holding the
    /// reels: the phone remote's drag. It lasts half a second unless sent
    /// again, so a lost remote can't leave the tape running; 0 stops at once.
    /// Ignored while recording.
    Wind(f32),
    StoreLocate(u8),
    RecallLocate(u8),

    // Tracks and mixer.
    SetArm {
        track: u8,
        armed: bool,
    },
    SetInput {
        track: u8,
        channel: u16,
    },
    SetVolume {
        track: u8,
        db: f32,
    },
    SetPan {
        track: u8,
        pan: f32,
    },
    SetMute {
        track: u8,
        on: bool,
    },
    SetSolo {
        track: u8,
        on: bool,
    },
    /// Make a pair of tracks (1–2, 3–4, 5–6, 7–8) one stereo track, or two
    /// mono tracks again. `track` is either of the two.
    SetLink {
        track: u8,
        on: bool,
    },
    SetMasterVolume(f32),
    SetMonitor(MonitorMode),
    SetTape(TapeMode),
    /// How fast a nudge scrubs (× play speed). A preference, not saved in songs.
    SetScrubSpeed(f32),

    // Project.
    /// Remove the last pass: the takes recorded in the last go, on every track.
    UndoLastTake,
    /// Put back the pass undone last, where it was.
    RedoTake,
    /// Listen to the armed tracks' inputs for a few seconds, then set or suggest
    /// their gain. Sent again while running, cancels.
    CheckLevels,
    Export(ExportKind),
    /// Set or clear (None) the L marker: where the song starts.
    SetSongStart(Option<u64>),
    /// Set or clear (None) the R marker: where the song ends.
    SetSongEnd(Option<u64>),
    /// Set L and R around the sound recorded: from just before the first
    /// sound louder than the noise to where the last one ends.
    MarkSound,

    /// Engine-internal: a track's recorded material changed, re-read it.
    #[doc(hidden)]
    Refresh(u8),
}

/// Per-track state as seen by a front end.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrackState {
    /// READY (true) or SAFE (false).
    pub armed: bool,
    /// Interface input channel (0-based) feeding this track when armed.
    pub input: u16,
    pub volume_db: f32,
    /// -1.0 (left) .. 1.0 (right).
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    /// The track is currently writing a take.
    pub recording: bool,
    /// On the first track of a pair (1, 3, 5, 7): it and the next track are
    /// one stereo track. Both keep their own mono takes; volume, pan, mute,
    /// solo and arm are shared, `pan` is the pair's (see [`stereo_pans`]) and
    /// the inputs are a pair too.
    #[serde(default)]
    pub linked: bool,
}

impl Default for TrackState {
    fn default() -> Self {
        Self {
            armed: false,
            input: 0,
            volume_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            recording: false,
            linked: false,
        }
    }
}

/// The first track of the pair `track` belongs to (1–2, 3–4, 5–6, 7–8).
pub fn pair_of(track: usize) -> usize {
    track & !1
}

/// Where a stereo pair's two tracks sit for the pair's pan: centered, left
/// hard left and right hard right (the stereo picture as recorded); panned,
/// the picture moves over and narrows against the side.
pub fn stereo_pans(pan: f32) -> (f32, f32) {
    let pan = pan.clamp(-1.0, 1.0);
    ((pan - 1.0).max(-1.0), (pan + 1.0).min(1.0))
}

/// The complete machine state, published by the engine for front ends to draw.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub sample_rate: u32,
    /// Tape position in frames.
    pub position: u64,
    pub transport: TransportState,
    /// The tape is actually moving at play speed (false while cueing up).
    pub rolling: bool,
    pub tracks: [TrackState; NUM_TRACKS],
    pub master_db: f32,
    pub monitor: MonitorMode,
    pub tape: TapeMode,
    pub locates: [Option<u64>; NUM_LOCATES],
    /// Where the tape last started rolling; the stop key returns here.
    pub play_start: Option<u64>,
    /// During a locate: where the tape is winding to, and whether it stops there.
    pub locate_to: Option<(u64, bool)>,
}

impl Snapshot {
    /// Whether `track` is half of a stereo pair.
    pub fn is_stereo(&self, track: usize) -> bool {
        self.tracks.get(pair_of(track)).is_some_and(|t| t.linked)
    }

    /// The mixer's strips, left to right: (first track, stereo).
    pub fn strips(&self) -> Vec<(usize, bool)> {
        let mut out = Vec::new();
        let mut t = 0;
        while t < NUM_TRACKS {
            let stereo = self.tracks[t].linked && t % 2 == 0 && t + 1 < NUM_TRACKS;
            out.push((t, stereo));
            t += if stereo { 2 } else { 1 };
        }
        out
    }

    /// Indexes of the armed (READY) tracks.
    pub fn armed_tracks(&self) -> impl Iterator<Item = usize> + '_ {
        self.tracks.iter().enumerate().filter(|(_, t)| t.armed).map(|(i, _)| i)
    }

    pub fn any_armed(&self) -> bool {
        self.tracks.iter().any(|t| t.armed)
    }
}

/// Peak levels since the last read, linear (1.0 = full scale).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Meters {
    /// Input level for each armed track (0 for tracks that are not armed).
    pub input: [f32; NUM_TRACKS],
    /// Each channel's level after its fader (before pan), as a console meter shows it.
    pub track: [f32; NUM_TRACKS],
    /// Master bus, left and right.
    pub master: [f32; 2],
}
