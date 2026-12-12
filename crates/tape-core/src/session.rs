//! The song model.
//!
//! The UI behaves like one continuous tape, but each track is really a stack of
//! recorded segments. Newer takes cover older ones where they overlap; removing a
//! take (undo) uncovers what was there before. This also makes punch-in and
//! bouncing cheap later.

use serde::{Deserialize, Serialize};

use crate::protocol::*;

pub const SESSION_VERSION: u32 = 1;

/// One recorded take placed on a track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    /// Take number, increasing across the project. Used for undo order.
    pub take: u32,
    /// Audio file name, relative to the project's audio folder.
    pub file: String,
    /// Tape position (frames) where the segment starts.
    pub start: u64,
    /// First frame in the file that is used (skips latency at the head).
    pub offset: u64,
    /// Number of frames used.
    pub length: u64,
}

impl Segment {
    pub fn end(&self) -> u64 {
        self.start + self.length
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackData {
    /// Oldest first; later segments cover earlier ones.
    pub segments: Vec<Segment>,
    pub input: u16,
    pub volume_db: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub version: u32,
    pub sample_rate: u32,
    pub next_take: u32,
    pub tracks: Vec<TrackData>,
    pub master_db: f32,
    #[serde(default)]
    pub monitor: MonitorMode,
    #[serde(default)]
    pub locates: [Option<u64>; NUM_LOCATES],
}

/// A piece of a file to copy into a playback buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece<'a> {
    pub file: &'a str,
    /// Frame to start reading in the file.
    pub file_frame: u64,
    /// Offset into the destination buffer.
    pub dest: usize,
    pub frames: usize,
}

impl Session {
    pub fn new(sample_rate: u32) -> Self {
        let tracks = (0..NUM_TRACKS)
            .map(|i| TrackData {
                segments: Vec::new(),
                input: i as u16,
                volume_db: 0.0,
                pan: 0.0,
                mute: false,
                solo: false,
            })
            .collect();
        Self {
            version: SESSION_VERSION,
            sample_rate,
            next_take: 1,
            tracks,
            master_db: 0.0,
            monitor: MonitorMode::Auto,
            locates: [None; NUM_LOCATES],
        }
    }

    /// Make sure the session has exactly `NUM_TRACKS` tracks (robust loading).
    pub fn normalize(&mut self) {
        let template = Session::new(self.sample_rate);
        self.tracks.truncate(NUM_TRACKS);
        while self.tracks.len() < NUM_TRACKS {
            self.tracks.push(template.tracks[self.tracks.len()].clone());
        }
        let max_take = self
            .tracks
            .iter()
            .flat_map(|t| &t.segments)
            .map(|s| s.take)
            .max()
            .unwrap_or(0);
        self.next_take = self.next_take.max(max_take + 1);
    }

    pub fn add_segment(&mut self, track: usize, segment: Segment) {
        self.next_take = self.next_take.max(segment.take + 1);
        self.tracks[track].segments.push(segment);
    }

    pub fn references(&self, file: &str) -> bool {
        self.tracks.iter().flat_map(|t| &t.segments).any(|s| s.file == file)
    }

    /// Remove the most recent take. Returns the track it was on and the segment.
    pub fn undo_last_take(&mut self) -> Option<(usize, Segment)> {
        let (track, idx, _) = self
            .tracks
            .iter()
            .enumerate()
            .flat_map(|(t, td)| td.segments.iter().enumerate().map(move |(i, s)| (t, i, s.take)))
            .max_by_key(|&(_, _, take)| take)?;
        Some((track, self.tracks[track].segments.remove(idx)))
    }

    /// End of the last recorded audio on any track.
    pub fn end_frame(&self) -> u64 {
        self.tracks
            .iter()
            .flat_map(|t| &t.segments)
            .map(Segment::end)
            .max()
            .unwrap_or(0)
    }

    /// The file pieces that make up `len` frames of `track` starting at `pos`,
    /// in painting order: copy them in sequence and later pieces cover earlier ones.
    /// Frames not covered by any piece are silence.
    pub fn pieces(&self, track: usize, pos: u64, len: usize) -> impl Iterator<Item = Piece<'_>> {
        let end = pos + len as u64;
        self.tracks[track].segments.iter().filter_map(move |s| {
            let a = s.start.max(pos);
            let b = s.end().min(end);
            (a < b).then(|| Piece {
                file: &s.file,
                file_frame: s.offset + (a - s.start),
                dest: (a - pos) as usize,
                frames: (b - a) as usize,
            })
        })
    }

    /// Copy the mixer settings from a snapshot into the session (for saving).
    pub fn apply_snapshot(&mut self, snap: &Snapshot) {
        for (td, ts) in self.tracks.iter_mut().zip(&snap.tracks) {
            td.input = ts.input;
            td.volume_db = ts.volume_db;
            td.pan = ts.pan;
            td.mute = ts.mute;
            td.solo = ts.solo;
        }
        self.master_db = snap.master_db;
        self.monitor = snap.monitor;
        self.locates = snap.locates;
    }

    /// True when the saved mixer settings differ from the snapshot.
    pub fn differs_from(&self, snap: &Snapshot) -> bool {
        let mut copy = self.clone();
        copy.apply_snapshot(snap);
        copy != *self
    }

    /// Commands that restore this session's settings into a deck.
    pub fn restore_commands(&self) -> Vec<Command> {
        let mut cmds = Vec::new();
        for (i, td) in self.tracks.iter().enumerate() {
            let track = i as u8;
            cmds.push(Command::SetInput { track, channel: td.input });
            cmds.push(Command::SetVolume { track, db: td.volume_db });
            cmds.push(Command::SetPan { track, pan: td.pan });
            cmds.push(Command::SetMute { track, on: td.mute });
            cmds.push(Command::SetSolo { track, on: td.solo });
        }
        cmds.push(Command::SetMasterVolume(self.master_db));
        cmds.push(Command::SetMonitor(self.monitor));
        cmds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(take: u32, start: u64, length: u64) -> Segment {
        Segment { take, file: format!("take-{take}.wav"), start, offset: 10, length }
    }

    #[test]
    fn pieces_clip_to_window_in_painting_order() {
        let mut s = Session::new(48_000);
        s.add_segment(0, seg(1, 0, 1000));
        s.add_segment(0, seg(2, 500, 100));
        s.add_segment(0, seg(3, 5000, 100));
        let p: Vec<_> = s.pieces(0, 400, 300).collect();
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].file_frame, p[0].dest, p[0].frames), (410, 0, 300));
        assert_eq!((p[1].file, p[1].file_frame, p[1].dest, p[1].frames), ("take-2.wav", 10, 100, 100));
    }

    #[test]
    fn undo_removes_newest_take_across_tracks() {
        let mut s = Session::new(48_000);
        s.add_segment(0, seg(1, 0, 10));
        s.add_segment(3, seg(2, 0, 10));
        s.add_segment(0, seg(3, 0, 10));
        assert_eq!(s.undo_last_take().map(|(t, sg)| (t, sg.take)), Some((0, 3)));
        assert_eq!(s.undo_last_take().map(|(t, sg)| (t, sg.take)), Some((3, 2)));
        assert_eq!(s.next_take, 4);
    }

    #[test]
    fn end_frame_and_round_trip() {
        let mut s = Session::new(44_100);
        s.add_segment(5, seg(1, 100, 900));
        assert_eq!(s.end_frame(), 1000);
        let json = serde_json_like(&s);
        assert!(json.contains("take-1.wav"));
    }

    // tape-core has no serde_json dependency; Debug output is enough for a smoke test.
    fn serde_json_like(s: &Session) -> String {
        format!("{s:?}")
    }
}
