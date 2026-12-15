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
    /// Wind at a speed while held, in hundredths of play speed (negative:
    /// backwards; 0 lets go). See `Command::Wind`.
    Wind(i32),
    /// Store the tape position as locate point 1–4 (0–3).
    StorePoint(u8),
    /// Set L (song start) here.
    SetSongStart,
    /// Set R (song end) here.
    SetSongEnd,
    /// Arm or disarm track 1–8 (0–7); a stereo pair as one.
    Arm(u8),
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
            "set1" => Remote::StorePoint(0),
            "set2" => Remote::StorePoint(1),
            "set3" => Remote::StorePoint(2),
            "set4" => Remote::StorePoint(3),
            "setl" => Remote::SetSongStart,
            "setr" => Remote::SetSongEnd,
            // "a3": arm or disarm track 3.
            _ if name.starts_with('a') && name.len() == 2 => match name[1..].parse::<u8>().ok()? {
                n @ 1..=8 => Remote::Arm(n - 1),
                _ => return None,
            },
            // "at123456": go to frame 123456.
            _ if name.starts_with("at") => Remote::Locate(name[2..].parse().ok()?),
            // "w-450": wind backwards at 4.5×.
            _ if name.starts_with('w') => Remote::Wind(name[1..].parse::<i32>().ok()?.clamp(-3000, 3000)),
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
        assert_eq!(Remote::from_name("at96000"), Some(Remote::Locate(96_000)));
        assert_eq!(Remote::from_name("at-1"), None);
        assert_eq!(Remote::from_name("w-450"), Some(Remote::Wind(-450)));
        assert_eq!(Remote::from_name("w99999"), Some(Remote::Wind(3000)));
        assert_eq!(Remote::from_name("wx"), None);
        assert_eq!(Remote::from_name("set2"), Some(Remote::StorePoint(1)));
        assert_eq!(Remote::from_name("setr"), Some(Remote::SetSongEnd));
        assert_eq!(Remote::from_name("a1"), Some(Remote::Arm(0)));
        assert_eq!(Remote::from_name("a8"), Some(Remote::Arm(7)));
        assert_eq!(Remote::from_name("a9"), None);
        assert_eq!(Remote::from_name("a0"), None);
        assert_eq!(Remote::from_mmc(Mmc::DeferredPlay, 48_000), Remote::Play);
        assert_eq!(Remote::from_mmc(Mmc::LocateRegister(1), 48_000), Remote::LocatePoint(1));
    }
}
