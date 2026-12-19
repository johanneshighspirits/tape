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
    /// Arm (true) or disarm track 1–8 (0–7).
    SetArm(u8, bool),
    /// Mute (true) or unmute track 1–8 (0–7).
    SetMute(u8, bool),
    /// Solo (true) or unsolo track 1–8 (0–7).
    SetSolo(u8, bool),
}

/// How the deck stands, for a hardware remote's counter and lamps: sent as a
/// SysEx of tejp's own (see `sysex`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RemoteStatus {
    pub position_ms: u64,
    pub playing: bool,
    pub recording: bool,
    /// Rewinding or fast forwarding.
    pub winding: bool,
    /// Record from a remote is allowed in settings.
    pub record_allowed: bool,
    /// Which locators can be gone to: bits 0–3 points 1–4, bit 4 L, bit 5 R.
    pub locators: u8,
    /// Tracks 1–8, bit 0 is track 1.
    pub armed: u8,
    pub muted: u8,
    pub soloed: u8,
    /// How much sound each track has, 0–3 (none, faint, there, strong):
    /// what comes in on an armed track, else what it plays. For the lights,
    /// like the phone remote's.
    pub signal: [u8; 8],
}

impl RemoteStatus {
    /// The status message, 23 bytes:
    ///
    /// ```text
    /// F0 7D 'T' 'J' 01 01  p0 p1 p2 p3 p4  flags  locs  armlo armhi  mutelo mutehi  s0 s1 s2  sololo solohi  F7
    /// ```
    ///
    /// 7D is MIDI's non-commercial ID, 'T' 'J' says it is tejp's, then version
    /// 1 and message 1 (status). The position is in ms, 7 bits a byte, most
    /// significant first. Flags: bit 0 playing, 1 recording, 2 winding, 3
    /// record allowed. A track byte pair holds tracks 1–7 in `lo` and track 8
    /// in bit 0 of `hi`. The signal levels take 2 bits a track, 3 tracks a
    /// byte: s0 tracks 1–3 (track 1 in bits 0–1), s1 tracks 4–6, s2 tracks
    /// 7–8. The hardware remote decodes exactly this.
    pub fn sysex(&self) -> [u8; 23] {
        let pos = self.position_ms.min((1 << 35) - 1);
        let p = |shift: u32| ((pos >> shift) & 0x7F) as u8;
        let flags = self.playing as u8
            | (self.recording as u8) << 1
            | (self.winding as u8) << 2
            | (self.record_allowed as u8) << 3;
        let sig = |from: usize| {
            (0..3).filter_map(|k| self.signal.get(from + k).map(|s| (s & 3) << (2 * k))).fold(0, |b, s| b | s)
        };
        #[rustfmt::skip]
        let msg = [
            0xF0, 0x7D, b'T', b'J', 0x01, 0x01,
            p(28), p(21), p(14), p(7), p(0),
            flags, self.locators & 0x3F,
            self.armed & 0x7F, self.armed >> 7,
            self.muted & 0x7F, self.muted >> 7,
            sig(0), sig(3), sig(6),
            self.soloed & 0x7F, self.soloed >> 7,
            0xF7,
        ];
        msg
    }

    /// The same apart from the position and the signal levels, which move
    /// all the time.
    pub fn same_but_moving(&self, other: &RemoteStatus) -> bool {
        let still = |s: &RemoteStatus| RemoteStatus { position_ms: 0, signal: [0; 8], ..*s };
        still(self) == still(other)
    }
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
            // GP0–GP3 are points 1–4, GP4 is L and GP5 is R (the hardware
            // remote's locator keys).
            Mmc::LocateRegister(4) => Remote::SongStart,
            Mmc::LocateRegister(5) => Remote::SongEnd,
            Mmc::LocateRegister(i) => Remote::LocatePoint(i),
            Mmc::StoreRegister(4) => Remote::SetSongStart,
            Mmc::StoreRegister(5) => Remote::SetSongEnd,
            Mmc::StoreRegister(i) => Remote::StorePoint(i),
            Mmc::Arm { track, on } => Remote::SetArm(track, on),
            Mmc::Mute { track, on } => Remote::SetMute(track, on),
            Mmc::Solo { track, on } => Remote::SetSolo(track, on),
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
        assert_eq!(Remote::from_mmc(Mmc::LocateRegister(4), 48_000), Remote::SongStart);
        assert_eq!(Remote::from_mmc(Mmc::LocateRegister(5), 48_000), Remote::SongEnd);
        assert_eq!(Remote::from_mmc(Mmc::StoreRegister(3), 48_000), Remote::StorePoint(3));
        assert_eq!(Remote::from_mmc(Mmc::StoreRegister(4), 48_000), Remote::SetSongStart);
        assert_eq!(Remote::from_mmc(Mmc::StoreRegister(5), 48_000), Remote::SetSongEnd);
    }

    #[test]
    fn status_message_layout() {
        let s = RemoteStatus {
            position_ms: 207_412,
            playing: true,
            recording: true,
            winding: false,
            record_allowed: true,
            locators: 0b01_0011,
            armed: 0b1000_0011,
            muted: 0b0000_1000,
            signal: [3, 0, 1, 2, 0, 0, 1, 3],
            soloed: 0b1000_0100,
        };
        let pos = 207_412u32;
        #[rustfmt::skip]
        let want = [
            0xF0, 0x7D, b'T', b'J', 0x01, 0x01,
            0, (pos >> 21 & 0x7F) as u8, (pos >> 14 & 0x7F) as u8, (pos >> 7 & 0x7F) as u8, (pos & 0x7F) as u8,
            0x0B, 0x13, 0x03, 0x01, 0x08, 0x00,
            0b01_00_11, 0b00_00_10, 0b11_01, 0x04, 0x01, 0xF7,
        ];
        assert_eq!(s.sysex(), want);
        // Every data byte stays under 0x80, even at the extremes.
        let max = RemoteStatus {
            position_ms: u64::MAX,
            locators: 0xFF,
            armed: 0xFF,
            muted: 0xFF,
            signal: [0xFF; 8],
            soloed: 0xFF,
            ..s
        };
        let bytes = max.sysex();
        assert!(bytes[1..22].iter().all(|&b| b < 0x80));
        assert_eq!(&bytes[6..11], &[0x7F; 5], "a position past 35 bits saturates");
    }
}
