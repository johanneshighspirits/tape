//! State shared between the audio thread, the disk threads and the control side.
//! Only atomics: nothing here ever blocks.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};

use tape_core::NUM_TRACKS;

pub struct Shared {
    /// Playback cue requests from the audio thread to the reader: (generation, position).
    pub req_gen: [AtomicU32; NUM_TRACKS],
    pub req_pos: [AtomicU64; NUM_TRACKS],
    /// The generation the reader has prefilled enough of to start playing.
    pub ready_gen: [AtomicU32; NUM_TRACKS],

    /// Peak meters (f32 bits; non-negative floats order like their bit patterns).
    pub input_peak: [AtomicU32; NUM_TRACKS],
    pub track_peak: [AtomicU32; NUM_TRACKS],
    pub master_peak: [AtomicU32; 2],
    /// Input peaks of armed tracks for a level check; only the check resets them.
    pub check_peak: [AtomicU32; NUM_TRACKS],

    /// While the tape winds, the audio thread publishes where it is and how
    /// fast (tape frames per real frame, negative backwards; 0 when not winding)
    /// so the reader can make the wind sound.
    pub wind_pos: AtomicU64,
    pub wind_speed: AtomicU32,
    /// The wind is a nudge (scrub), which has its own volume.
    pub wind_scrub: AtomicBool,
    /// Wind and scrub sound volumes (f32 bits, linear gain; 0 is off).
    pub wind_gain: AtomicU32,
    pub scrub_gain: AtomicU32,

    /// Problems worth showing to the user.
    pub play_underruns: AtomicU32,
    pub rec_overruns: AtomicU32,
    /// Core Audio's error when the inputs were last read (0: none).
    pub input_error: AtomicI32,
    /// Audio files referenced by the session that could not be opened.
    pub missing_files: AtomicU32,

    /// Audio callbacks so far (wraps, skipping 0): stands still when the
    /// device stops running.
    pub callbacks: AtomicU32,
    /// The audio stopped by itself: the writer finishes the open takes.
    pub close_takes: AtomicBool,

    pub quit: AtomicBool,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            req_gen: [const { AtomicU32::new(0) }; NUM_TRACKS],
            req_pos: [const { AtomicU64::new(0) }; NUM_TRACKS],
            ready_gen: [const { AtomicU32::new(u32::MAX) }; NUM_TRACKS],
            input_peak: [const { AtomicU32::new(0) }; NUM_TRACKS],
            track_peak: [const { AtomicU32::new(0) }; NUM_TRACKS],
            master_peak: [const { AtomicU32::new(0) }; 2],
            check_peak: [const { AtomicU32::new(0) }; NUM_TRACKS],
            wind_pos: AtomicU64::new(0),
            wind_speed: AtomicU32::new(0),
            wind_scrub: AtomicBool::new(false),
            wind_gain: AtomicU32::new(crate::disk::db_to_gain(crate::disk::WIND_DB).to_bits()),
            scrub_gain: AtomicU32::new(crate::disk::db_to_gain(crate::disk::WIND_DB).to_bits()),
            play_underruns: AtomicU32::new(0),
            rec_overruns: AtomicU32::new(0),
            input_error: AtomicI32::new(0),
            missing_files: AtomicU32::new(0),
            callbacks: AtomicU32::new(0),
            close_takes: AtomicBool::new(false),
            quit: AtomicBool::new(false),
        }
    }

    pub fn bump_peak(slot: &AtomicU32, peak: f32) {
        slot.fetch_max(peak.abs().to_bits(), Ordering::Relaxed);
    }

    pub fn take_peak(slot: &AtomicU32) -> f32 {
        f32::from_bits(slot.swap(0, Ordering::Relaxed))
    }
}
