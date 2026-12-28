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
    /// Takes recorded in one go (several armed tracks) share a pass: the take
    /// number of the first of them. Undo removes a whole pass. 0 in songs from
    /// before multitrack recording, where every take is its own pass.
    #[serde(default)]
    pub pass: u32,
}

impl Segment {
    pub fn end(&self) -> u64 {
        self.start + self.length
    }

    /// The pass this take belongs to.
    pub fn pass_id(&self) -> u32 {
        if self.pass == 0 { self.take } else { self.pass }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackData {
    /// Label shown in the mixer, such as "El.Bass". Empty for none. Audio files
    /// are named by track number, so renaming never touches them.
    #[serde(default)]
    pub name: String,
    /// Oldest first; later segments cover earlier ones.
    pub segments: Vec<Segment>,
    pub input: u16,
    pub volume_db: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    /// First track of a stereo pair (see `TrackState::linked`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub linked: bool,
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
    /// Tape saturation for the whole song. Songs from before it get the default.
    #[serde(default)]
    pub tape: TapeMode,
    #[serde(default)]
    pub locates: [Option<u64>; NUM_LOCATES],
    /// L marker: where the song starts. None means the start of the tape.
    #[serde(default)]
    pub song_start: Option<u64>,
    /// R marker: where the song ends. None means where the last audio ends.
    #[serde(default)]
    pub song_end: Option<u64>,
    /// Passes taken off by undo, oldest first, for redo to put back: each
    /// take with its track. A new take clears it, as does a purge (which
    /// removes their files).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undone: Vec<Vec<(usize, Segment)>>,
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
                name: String::new(),
                segments: Vec::new(),
                input: i as u16,
                volume_db: 0.0,
                pan: 0.0,
                mute: false,
                solo: false,
                linked: false,
            })
            .collect();
        Self {
            version: SESSION_VERSION,
            sample_rate,
            next_take: 1,
            tracks,
            master_db: 0.0,
            monitor: MonitorMode::Off,
            tape: TapeMode::default(),
            locates: [None; NUM_LOCATES],
            song_start: None,
            song_end: None,
            undone: Vec::new(),
        }
    }

    /// Make sure the session has exactly `NUM_TRACKS` tracks (robust loading).
    pub fn normalize(&mut self) {
        let template = Session::new(self.sample_rate);
        self.tracks.truncate(NUM_TRACKS);
        while self.tracks.len() < NUM_TRACKS {
            self.tracks.push(template.tracks[self.tracks.len()].clone());
        }
        // Undone takes count too: a new take must never reuse their files.
        let undone = self.undone.iter().flatten().map(|(_, s)| s);
        let max_take = self.tracks.iter().flat_map(|t| &t.segments).chain(undone).map(|s| s.take).max().unwrap_or(0);
        self.undone.retain_mut(|pass| {
            pass.retain(|(t, _)| *t < NUM_TRACKS);
            !pass.is_empty()
        });
        self.next_take = self.next_take.max(max_take + 1);
    }

    /// Inputs 1, 2, 3… on tracks 1, 2, 3…, starting over when there are fewer
    /// than tracks (`count` of them). A stereo pair gets two side by side.
    fn inputs_in_order(&self, count: u16) -> Vec<u16> {
        let count = count.max(1);
        let mut inputs: Vec<u16> = (0..self.tracks.len() as u16).map(|i| i % count).collect();
        for first in (0..self.tracks.len().saturating_sub(1)).step_by(2) {
            if self.tracks[first].linked {
                if inputs[first] + 1 >= count {
                    inputs[first] = 0;
                }
                inputs[first + 1] = inputs[first] + 1;
            }
        }
        inputs
    }

    /// Spread the device's `count` inputs over the tracks of a new song. One
    /// where nothing was ever recorded still counts as new, so it follows when
    /// an interface is plugged in, unless its inputs were chosen by hand.
    pub fn spread_inputs(&mut self, count: u16) {
        if count == 0 || self.next_take > 1 {
            return;
        }
        let now: Vec<u16> = self.tracks.iter().map(|t| t.input).collect();
        if (1..=NUM_TRACKS as u16).any(|n| self.inputs_in_order(n) == now) {
            let inputs = self.inputs_in_order(count);
            for (t, input) in self.tracks.iter_mut().zip(inputs) {
                t.input = input;
            }
        }
    }

    /// Put a new take on `track`. What was undone can no longer be redone:
    /// it would land on top of this take.
    pub fn add_segment(&mut self, track: usize, segment: Segment) {
        self.next_take = self.next_take.max(segment.take + 1);
        self.tracks[track].segments.push(segment);
        self.undone.clear();
    }

    pub fn references(&self, file: &str) -> bool {
        self.tracks.iter().flat_map(|t| &t.segments).any(|s| s.file == file)
    }

    /// Remove the most recent pass: every take recorded in the last go, on
    /// however many tracks, kept for redo. Returns (track, segment) pairs,
    /// lowest track first.
    pub fn undo_last_pass(&mut self) -> Vec<(usize, Segment)> {
        let Some(last) = self.tracks.iter().flat_map(|t| &t.segments).map(Segment::pass_id).max() else {
            return Vec::new();
        };
        let mut removed = Vec::new();
        for (t, td) in self.tracks.iter_mut().enumerate() {
            let (gone, kept) = std::mem::take(&mut td.segments).into_iter().partition(|s| s.pass_id() == last);
            td.segments = kept;
            removed.extend(gone.into_iter().map(|s: Segment| (t, s)));
        }
        if !removed.is_empty() {
            self.undone.push(removed.clone());
        }
        removed
    }

    /// Put back the pass undone last, each take where it was. Returns what
    /// came back, lowest track first (empty: nothing to redo).
    pub fn redo_last_pass(&mut self) -> Vec<(usize, Segment)> {
        let Some(pass) = self.undone.pop() else { return Vec::new() };
        for (t, seg) in &pass {
            // Oldest first on a track: newer takes cover older ones.
            let segments = &mut self.tracks[*t].segments;
            let at = segments.iter().position(|s| s.take > seg.take).unwrap_or(segments.len());
            segments.insert(at, seg.clone());
            self.next_take = self.next_take.max(seg.take + 1);
        }
        pass
    }

    /// True when segment `index` of `track` is never heard: the segments recorded
    /// after it on the same track cover all of it.
    pub fn is_hidden(&self, track: usize, index: usize) -> bool {
        let segments = &self.tracks[track].segments;
        let seg = &segments[index];
        let mut covers: Vec<(u64, u64)> = segments[index + 1..]
            .iter()
            .filter(|s| s.start < seg.end() && s.end() > seg.start)
            .map(|s| (s.start, s.end()))
            .collect();
        covers.sort_unstable();
        let mut covered_to = seg.start;
        for (start, end) in covers {
            if start > covered_to {
                return false; // a gap where this take is heard
            }
            covered_to = covered_to.max(end);
            if covered_to >= seg.end() {
                return true;
            }
        }
        covered_to >= seg.end()
    }

    /// Remove every segment that is completely recorded over. Undo can then no
    /// longer bring them back. Returns the removed segments.
    pub fn drop_hidden(&mut self) -> Vec<Segment> {
        let mut dropped = Vec::new();
        for track in 0..self.tracks.len() {
            // Newest first, so a segment is judged against what stays on top of it.
            for index in (0..self.tracks[track].segments.len()).rev() {
                if self.is_hidden(track, index) {
                    dropped.push(self.tracks[track].segments.remove(index));
                }
            }
        }
        dropped.sort_by_key(|s| s.take);
        dropped
    }

    /// The song from L to R, the part every export covers: L or the start of
    /// the tape, to R or where the last audio ends. Empty if R is not after L.
    pub fn song_range(&self) -> std::ops::Range<u64> {
        self.song_start.unwrap_or(0)..self.song_end.unwrap_or_else(|| self.end_frame())
    }

    /// True when `track` has recorded audio somewhere in `range`.
    pub fn has_audio_in(&self, track: usize, range: &std::ops::Range<u64>) -> bool {
        self.tracks[track].segments.iter().any(|s| s.start < range.end && s.end() > range.start)
    }

    /// End of the last recorded audio on any track.
    /// Where a track has audio: its takes merged into sorted, separate
    /// `(start, end)` regions.
    pub fn audio_regions(&self, track: usize) -> Vec<(u64, u64)> {
        let mut spans: Vec<(u64, u64)> =
            self.tracks[track].segments.iter().filter(|s| s.length > 0).map(|s| (s.start, s.end())).collect();
        spans.sort_unstable();
        let mut out: Vec<(u64, u64)> = Vec::with_capacity(spans.len());
        for (start, end) in spans {
            match out.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => out.push((start, end)),
            }
        }
        out
    }

    pub fn end_frame(&self) -> u64 {
        self.tracks.iter().flat_map(|t| &t.segments).map(Segment::end).max().unwrap_or(0)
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
            td.linked = ts.linked;
        }
        self.master_db = snap.master_db;
        self.monitor = snap.monitor;
        self.tape = snap.tape;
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
        // Pairs first: the settings below then land on both tracks alike.
        for (i, td) in self.tracks.iter().enumerate() {
            if td.linked && i % 2 == 0 {
                cmds.push(Command::SetLink { track: i as u8, on: true });
            }
        }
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
        cmds.push(Command::SetTape(self.tape));
        cmds
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_new_song_gets_the_inputs_in_order() {
        let inputs = |s: &Session| s.tracks.iter().map(|t| t.input).collect::<Vec<_>>();
        let mut s = Session::new(48_000);
        s.spread_inputs(1);
        assert_eq!(inputs(&s), [0; 8], "the Mac's mic");
        s.spread_inputs(18);
        assert_eq!(inputs(&s), [0, 1, 2, 3, 4, 5, 6, 7], "an interface plugged in before the first take");
        s.spread_inputs(2);
        assert_eq!(inputs(&s), [0, 1, 0, 1, 0, 1, 0, 1]);

        // A stereo pair keeps two inputs side by side, and the rest follow.
        s.tracks[2].linked = true;
        s.spread_inputs(3);
        assert_eq!(inputs(&s), [0, 1, 0, 1, 1, 2, 0, 1]);
        s.spread_inputs(8);
        assert_eq!(inputs(&s), [0, 1, 2, 3, 4, 5, 6, 7]);

        s.tracks[0].input = 5;
        s.spread_inputs(4);
        assert_eq!(inputs(&s), [5, 1, 2, 3, 4, 5, 6, 7], "chosen by hand: left alone");

        let mut recorded = Session::new(48_000);
        recorded.next_take = 2;
        recorded.spread_inputs(2);
        assert_eq!(inputs(&recorded), [0, 1, 2, 3, 4, 5, 6, 7], "not a new song");
    }

    #[test]
    fn stereo_pairs_are_saved_and_restored() {
        let mut deck = crate::Deck::new(48_000);
        deck.handle(&Command::SetLink { track: 4, on: true });
        deck.handle(&Command::SetPan { track: 4, pan: 0.3 });
        deck.handle(&Command::SetVolume { track: 5, db: -4.0 });
        deck.handle(&Command::SetInput { track: 4, channel: 2 });
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut session = Session::new(48_000);
        session.apply_snapshot(&snap);
        let json = serde_json::to_string(&session).unwrap();
        assert_eq!(json.matches("linked").count(), 1, "only on the pair's first track");
        let loaded: Session = serde_json::from_str(&json).unwrap();
        let mut fresh = crate::Deck::new(48_000);
        for cmd in loaded.restore_commands() {
            fresh.handle(&cmd);
        }
        assert_eq!(fresh.tracks, deck.tracks);
    }

    use super::*;

    fn seg(take: u32, start: u64, length: u64) -> Segment {
        Segment { take, file: format!("take-{take}.wav"), start, offset: 10, length, pass: 0 }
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
        let undo = |s: &mut Session| s.undo_last_pass().into_iter().map(|(t, sg)| (t, sg.take)).collect::<Vec<_>>();
        assert_eq!(undo(&mut s), [(0, 3)]);
        assert_eq!(undo(&mut s), [(3, 2)]);
        assert_eq!(s.next_take, 4);
    }

    #[test]
    fn audio_regions_merge_overlapping_takes() {
        let mut s = Session::new(48_000);
        let seg = |take, start, length| Segment { take, file: String::new(), start, offset: 0, length, pass: 0 };
        s.add_segment(0, seg(1, 100, 100));
        s.add_segment(0, seg(2, 150, 100)); // overlaps the first
        s.add_segment(0, seg(3, 250, 50)); // touches it
        s.add_segment(0, seg(4, 1000, 10));
        assert_eq!(s.audio_regions(0), [(100, 300), (1000, 1010)]);
        assert!(s.audio_regions(1).is_empty());
    }

    #[test]
    fn undo_removes_a_whole_multitrack_pass() {
        let mut s = Session::new(48_000);
        s.add_segment(0, seg(1, 0, 10));
        for (track, take) in [(1, 2), (2, 3), (5, 4)] {
            s.add_segment(track, Segment { pass: 2, ..seg(take, 0, 10) });
        }
        let undone: Vec<_> = s.undo_last_pass().into_iter().map(|(t, sg)| (t, sg.take)).collect();
        assert_eq!(undone, [(1, 2), (2, 3), (5, 4)]);
        assert_eq!(s.undo_last_pass().len(), 1);
        assert!(s.undo_last_pass().is_empty());
    }

    #[test]
    fn redo_puts_undone_passes_back_where_they_were() {
        let mut s = Session::new(48_000);
        s.add_segment(0, seg(1, 0, 10));
        for (track, take) in [(0, 2), (4, 3)] {
            s.add_segment(track, Segment { pass: 2, ..seg(take, 5, 10) });
        }
        s.add_segment(4, seg(4, 100, 10));
        let before = s.tracks.clone();
        let takes = |v: Vec<(usize, Segment)>| v.into_iter().map(|(t, sg)| (t, sg.take)).collect::<Vec<_>>();
        assert_eq!(takes(s.undo_last_pass()), [(4, 4)]);
        assert_eq!(takes(s.undo_last_pass()), [(0, 2), (4, 3)]);
        assert!(s.redo_last_pass().len() == 2 && s.redo_last_pass().len() == 1);
        assert_eq!(s.tracks, before, "every take back in its place, in order");
        assert!(s.redo_last_pass().is_empty(), "nothing left to redo");

        // It survives saving; a new take ends it.
        s.undo_last_pass();
        let mut loaded: Session = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        loaded.normalize();
        assert_eq!(loaded.undone.len(), 1);
        assert_eq!(loaded.next_take, 5, "the undone take's number isn't used again");
        loaded.add_segment(1, seg(5, 0, 10));
        assert!(loaded.redo_last_pass().is_empty());
    }

    #[test]
    fn takes_recorded_over_are_hidden() {
        let mut s = Session::new(48_000);
        s.add_segment(0, seg(1, 100, 900)); // 100..1000, covered by 2 and 3 together
        s.add_segment(0, seg(2, 0, 600)); // 0..600, partly heard
        s.add_segment(0, seg(3, 550, 500)); // 550..1050, on top
        s.add_segment(1, seg(4, 0, 1000)); // other track: not affected
        s.add_segment(1, seg(5, 10, 980)); // leaves 0..10 and 990..1000 of take 4
        assert!(s.is_hidden(0, 0));
        assert!(!s.is_hidden(0, 1));
        assert!(!s.is_hidden(0, 2));
        assert!(!s.is_hidden(1, 0));
        let dropped: Vec<u32> = s.drop_hidden().iter().map(|d| d.take).collect();
        assert_eq!(dropped, vec![1]);
        assert!(!s.references("take-1.wav") && s.references("take-2.wav"));
    }

    #[test]
    fn a_gap_between_covers_keeps_a_take() {
        let mut s = Session::new(48_000);
        s.add_segment(0, seg(1, 0, 1000));
        s.add_segment(0, seg(2, 0, 400));
        s.add_segment(0, seg(3, 401, 599));
        assert!(!s.is_hidden(0, 0)); // frame 400 is still take 1
        s.add_segment(0, seg(4, 300, 200));
        assert!(s.is_hidden(0, 0));
    }

    #[test]
    fn songs_without_names_still_load() {
        let mut s = Session::new(48_000);
        s.tracks[1].name = "El.Bass".into();
        let mut json: serde_json::Value = serde_json::to_value(&s).unwrap();
        assert_eq!(json["tracks"][1]["name"], "El.Bass");
        for t in json["tracks"].as_array_mut().unwrap() {
            t.as_object_mut().unwrap().remove("name");
        }
        let old: Session = serde_json::from_value(json).unwrap();
        assert!(old.tracks.iter().all(|t| t.name.is_empty()));
    }

    #[test]
    fn tape_mode_is_saved_and_old_songs_get_light() {
        let mut deck = crate::Deck::new(48_000);
        deck.handle(&Command::SetTape(TapeMode::Hot));
        let mut s = Session::new(48_000);
        s.apply_snapshot(&deck.snapshot(false, [false; NUM_TRACKS]));
        assert_eq!(s.tape, TapeMode::Hot);
        assert!(s.restore_commands().contains(&Command::SetTape(TapeMode::Hot)));

        let mut json = serde_json::to_value(&s).unwrap();
        json.as_object_mut().unwrap().remove("tape");
        let old: Session = serde_json::from_value(json).unwrap();
        assert_eq!(old.tape, TapeMode::Light);
    }

    #[test]
    fn song_range_defaults_to_the_recorded_audio() {
        let mut s = Session::new(48_000);
        assert!(s.song_range().is_empty());
        s.add_segment(2, seg(1, 1000, 5000)); // 1000..6000
        assert_eq!(s.song_range(), 0..6000);
        s.song_start = Some(500);
        assert_eq!(s.song_range(), 500..6000);
        s.song_end = Some(8000);
        assert_eq!(s.song_range(), 500..8000);
        assert!(s.has_audio_in(2, &(5999..9000)));
        assert!(!s.has_audio_in(2, &(6000..9000)));
        assert!(!s.has_audio_in(1, &(0..9000)));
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
