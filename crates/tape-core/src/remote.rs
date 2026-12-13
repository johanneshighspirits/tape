//! Remote control: what a remote (MIDI Machine Control, the phone remote)
//! can ask the transport to do. Each works like its key.

use crate::mmc::Mmc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remote {
    /// The stop key: stops, then steps back through its returns.
    Stop,
    Play,
    /// Play when stopped, stop when moving.
    Pause,
    Rewind,
    FastForward,
    /// Punch in (from stop: record + play). Only if remote record is allowed.
    Record,
    /// Punch out, keep playing.
    PunchOut,
    /// Go to a tape position, in frames.
    Locate(u64),
    /// Go to locate point 1–4 (0–3).
    LocatePoint(u8),
    /// Return to zero.
    Zero,
    /// Go to L, where the song starts.
    SongStart,
    /// Go to R, where the song ends.
    SongEnd,
}

impl Remote {
    /// An MMC command; locate times become frames at `sample_rate`.
    pub fn from_mmc(mmc: Mmc, sample_rate: u32) -> Remote {
        match mmc {
            Mmc::Stop => Remote::Stop,
            Mmc::Play | Mmc::DeferredPlay => Remote::Play,
            Mmc::Pause => Remote::Pause,
            Mmc::FastForward => Remote::FastForward,
            Mmc::Rewind => Remote::Rewind,
            Mmc::RecordStrobe => Remote::Record,
            Mmc::RecordExit => Remote::PunchOut,
            Mmc::Locate(t) => Remote::Locate(t.to_frames(sample_rate)),
            Mmc::LocateRegister(i) => Remote::LocatePoint(i),
        }
    }

    /// A phone remote command name (`play`, `p2`, ...).
    pub fn from_name(name: &str) -> Option<Remote> {
        Some(match name {
            "stop" => Remote::Stop,
            "play" => Remote::Play,
            "pause" => Remote::Pause,
            "rew" => Remote::Rewind,
            "ff" => Remote::FastForward,
            "rec" => Remote::Record,
            "out" => Remote::PunchOut,
            "zero" => Remote::Zero,
            "l" => Remote::SongStart,
            "r" => Remote::SongEnd,
            "p1" => Remote::LocatePoint(0),
            "p2" => Remote::LocatePoint(1),
            "p3" => Remote::LocatePoint(2),
            "p4" => Remote::LocatePoint(3),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_mmc() {
        assert_eq!(Remote::from_name("p3"), Some(Remote::LocatePoint(2)));
        assert_eq!(Remote::from_name("nope"), None);
        assert_eq!(Remote::from_mmc(Mmc::DeferredPlay, 48_000), Remote::Play);
        assert_eq!(Remote::from_mmc(Mmc::LocateRegister(1), 48_000), Remote::LocatePoint(1));
    }
}
