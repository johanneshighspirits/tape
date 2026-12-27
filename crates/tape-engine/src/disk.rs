//! Disk streaming: reading tracks ahead of the play position, and writing takes.
//!
//! The audio thread never touches files. It asks the reader for a position by
//! bumping a per-track generation number, and consumes fixed-size blocks tagged
//! with that generation. Recording goes the other way through a message queue to
//! the writer thread.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tape_core::{NUM_TRACKS, Session};

use crate::shared::Shared;

/// Frames per playback block.
pub const BLOCK: usize = 1024;
/// Blocks queued per track (about 5 s at 48 kHz).
pub const PLAY_QUEUE_BLOCKS: usize = 256;
/// Blocks that must be queued after a cue before playback may start.
pub const PREFILL_BLOCKS: u32 = 12;
/// Frames per recording message.
pub const REC_CHUNK: usize = 256;
/// Recording messages queued: about 10 s of all eight tracks at 48 kHz.
pub const REC_QUEUE: usize = 16_384;

/// Frames of wind sound per grain.
pub const GRAIN: usize = 1024;
/// Grains queued ahead (about 60 ms at 48 kHz): short, so the sound follows the tape.
pub const GRAIN_QUEUE: usize = 3;
/// The wind sound is quiet, as on a machine with the heads near the moving
/// tape. The default for both the wind and the scrub volume preferences.
pub const WIND_DB: f32 = -10.0;

/// dB to linear gain; `None` (off) is silence.
pub fn db_to_gain(db: impl Into<Option<f32>>) -> f32 {
    db.into().map_or(0.0, |db| 10f32.powf(db / 20.0))
}
/// Pitch range of the wind sound: the tape speed, held between these.
const GRAIN_MIN_PITCH: f32 = 1.0;
const GRAIN_MAX_PITCH: f32 = 12.0;
/// Fade at each end of a grain, so grains join without clicks.
const GRAIN_FADE: usize = 96;
/// Heads lose the highs at speed: the wind sound is muffled above this at
/// full wind, and brighter when slow (a nudge), up to `SCRUB_LOWPASS_HZ`, so
/// the attack of a beat stays clear.
const WIND_LOWPASS_HZ: f32 = 2500.0;
const SCRUB_LOWPASS_HZ: f32 = 7000.0;

/// A slice of wind sound for every track, played in step by the audio thread.
pub struct Grain {
    pub data: [[f32; GRAIN]; NUM_TRACKS],
}

impl Grain {
    pub fn silent() -> Self {
        Grain { data: [[0.0; GRAIN]; NUM_TRACKS] }
    }
}

/// Makes the wind sound: the tape around the current position, sped up (so the
/// pitch rises with the speed), quiet and muffled. Each grain starts where the
/// tape is when it is made, so fast winds skip through the music in chirps.
pub struct GrainMaker {
    scratch: Vec<f32>,
    sample_rate: f32,
}

impl GrainMaker {
    pub fn new(sample_rate: u32) -> Self {
        let max = (GRAIN as f32 * GRAIN_MAX_PITCH).ceil() as usize + 1;
        GrainMaker { scratch: vec![0.0; max], sample_rate: sample_rate.max(1) as f32 }
    }

    /// Fill `grain` with the tape at `pos` passing at `speed` (negative:
    /// rewinding), at linear `gain`.
    pub fn make(
        &mut self,
        reader: &mut TrackReader,
        session: &Session,
        pos: u64,
        speed: f32,
        gain: f32,
        grain: &mut Grain,
    ) {
        let pitch = speed.abs().clamp(GRAIN_MIN_PITCH, GRAIN_MAX_PITCH);
        let len = ((GRAIN as f32 * pitch).ceil() as usize).min(self.scratch.len());
        let start = if speed >= 0.0 { pos } else { pos.saturating_sub(len as u64) };
        let cutoff = (WIND_LOWPASS_HZ * 3.0 / pitch).clamp(WIND_LOWPASS_HZ, SCRUB_LOWPASS_HZ);
        let lowpass = 1.0 - (-2.0 * std::f32::consts::PI * cutoff / self.sample_rate).exp();
        for (t, out) in grain.data.iter_mut().enumerate() {
            if !session.has_audio_in(t, &(start..start + len as u64)) {
                out.fill(0.0);
                continue;
            }
            let src = &mut self.scratch[..len];
            reader.read(session, t, start, src);
            if speed < 0.0 {
                src.reverse();
            }
            // Speed up by averaging `pitch` frames into one (also smooths a little).
            let mut y = 0.0;
            for (i, o) in out.iter_mut().enumerate() {
                let a = (i as f32 * pitch) as usize;
                let b = (((i + 1) as f32 * pitch) as usize).clamp(a + 1, len);
                let x = src[a.min(len - 1)..b].iter().sum::<f32>() / (b - a.min(len - 1)) as f32;
                y += lowpass * (x - y);
                *o = y * gain;
            }
            for i in 0..GRAIN_FADE {
                let f = i as f32 / GRAIN_FADE as f32;
                out[i] *= f;
                out[GRAIN - 1 - i] *= f;
            }
        }
    }
}

pub struct Block {
    pub generation: u32,
    pub start: u64,
    pub data: [f32; BLOCK],
}

// Samples dominates on purpose: messages are fixed-size slots in a preallocated ring.
#[allow(clippy::large_enum_variant)]
pub enum RecMsg {
    /// `new_pass`: the first take of a new go; later starts join its pass.
    Start {
        track: u8,
        position: u64,
        new_pass: bool,
    },
    Samples {
        track: u8,
        len: u16,
        data: [f32; REC_CHUNK],
    },
    Stop {
        track: u8,
    },
}

/// The session as the reader sees it. The control side swaps in a new `Arc`
/// whenever takes change; the lock is held only for the swap/clone.
pub type SessionSlot = Arc<Mutex<Arc<Session>>>;

/// Reads track audio by resolving segments to files. Used by the reader thread and
/// by mixdown.
pub struct TrackReader {
    audio_dir: PathBuf,
    files: HashMap<String, hound::WavReader<BufReader<File>>>,
    failed: HashMap<String, String>,
}

impl TrackReader {
    pub fn new(audio_dir: &Path) -> Self {
        Self { audio_dir: audio_dir.to_path_buf(), files: HashMap::new(), failed: HashMap::new() }
    }

    /// Fill `out` with `track`'s audio starting at `pos`. Gaps are silence.
    pub fn read(&mut self, session: &Session, track: usize, pos: u64, out: &mut [f32]) {
        out.fill(0.0);
        for piece in session.pieces(track, pos, out.len()) {
            if self.failed.contains_key(piece.file) {
                continue;
            }
            if !self.files.contains_key(piece.file) {
                let path = self.audio_dir.join(piece.file);
                match hound::WavReader::open(&path) {
                    Ok(r) => {
                        self.files.insert(piece.file.to_string(), r);
                    }
                    Err(e) => {
                        self.failed.insert(piece.file.to_string(), e.to_string());
                        continue;
                    }
                }
            }
            let reader = self.files.get_mut(piece.file).expect("just inserted");
            let scale = 1.0 / (1u64 << (reader.spec().bits_per_sample - 1)) as f32;
            if reader.seek(piece.file_frame as u32).is_err() {
                continue;
            }
            let dest = &mut out[piece.dest..piece.dest + piece.frames];
            match reader.spec().sample_format {
                hound::SampleFormat::Int => {
                    for (d, s) in dest.iter_mut().zip(reader.samples::<i32>()) {
                        *d = s.unwrap_or(0) as f32 * scale;
                    }
                }
                hound::SampleFormat::Float => {
                    for (d, s) in dest.iter_mut().zip(reader.samples::<f32>()) {
                        *d = s.unwrap_or(0.0);
                    }
                }
            }
        }
    }

    /// Number of files that could not be opened so far.
    pub fn failure_count(&self) -> usize {
        self.failed.len()
    }
}

pub fn reader_thread(
    shared: Arc<Shared>,
    mut queues: Vec<rtrb::Producer<Block>>,
    mut grains: rtrb::Producer<Grain>,
    session: SessionSlot,
    audio_dir: PathBuf,
    sample_rate: u32,
) {
    let mut reader = TrackReader::new(&audio_dir);
    let mut maker = GrainMaker::new(sample_rate);
    let mut generation = [u32::MAX; NUM_TRACKS];
    let mut pos = [0u64; NUM_TRACKS];
    let mut pushed = [0u32; NUM_TRACKS];

    while !shared.quit.load(Ordering::Relaxed) {
        let current = session.lock().map(|s| Arc::clone(&s)).ok();
        let Some(current) = current else { break };
        let mut worked = false;

        // Wind sound first: it is due within milliseconds.
        let speed = f32::from_bits(shared.wind_speed.load(Ordering::Acquire));
        let volume = if shared.wind_scrub.load(Ordering::Relaxed) { &shared.scrub_gain } else { &shared.wind_gain };
        let gain = f32::from_bits(volume.load(Ordering::Relaxed));
        if speed != 0.0 && gain > 0.0 && grains.slots() > 0 {
            let mut grain = Grain::silent();
            maker.make(&mut reader, &current, shared.wind_pos.load(Ordering::Relaxed), speed, gain, &mut grain);
            let _ = grains.push(grain);
            worked = true;
        }

        for t in 0..NUM_TRACKS {
            let g = shared.req_gen[t].load(Ordering::Acquire);
            if g != generation[t] {
                generation[t] = g;
                pos[t] = shared.req_pos[t].load(Ordering::Relaxed);
                pushed[t] = 0;
            }
            // A few blocks per track per pass keeps all tracks filling evenly.
            for _ in 0..8 {
                if queues[t].slots() == 0 {
                    break;
                }
                let mut block = Block { generation: g, start: pos[t], data: [0.0; BLOCK] };
                reader.read(&current, t, pos[t], &mut block.data);
                if queues[t].push(block).is_err() {
                    break;
                }
                pos[t] += BLOCK as u64;
                pushed[t] += 1;
                worked = true;
            }
            shared.missing_files.store(reader.failure_count() as u32, Ordering::Relaxed);
            if pushed[t] >= PREFILL_BLOCKS {
                shared.ready_gen[t].store(g, Ordering::Release);
            }
        }
        if !worked {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// A finished take, reported to the control side.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TakeDone {
    pub take: u32,
    pub track: u8,
    pub file: String,
    /// Raw tape position at the first recorded frame (before latency compensation).
    pub start: u64,
    pub frames: u64,
    /// Round-trip latency in effect for this take, in frames.
    pub latency: u64,
    /// Takes recorded in one go share a pass (the first take's number).
    #[serde(default)]
    pub pass: u32,
}

/// Written next to a take while it is being recorded, so a crash can be recovered.
/// A sample as 24-bit PCM: the exact inverse of how takes are read (÷ 2²³), so
/// audio passes through Tape unchanged. Rounds, and clips at full scale.
pub fn f32_to_24(s: f32) -> i32 {
    (s * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32
}

pub fn sidecar_path(audio_dir: &Path, file: &str) -> PathBuf {
    audio_dir.join(format!("{file}.json"))
}

struct OpenTake {
    writer: hound::WavWriter<std::io::BufWriter<File>>,
    info: TakeDone,
    since_flush: u32,
}

pub struct WriterConfig {
    pub audio_dir: PathBuf,
    pub sample_rate: u32,
    pub first_take: u32,
    pub latency: u64,
}

pub fn writer_thread(
    shared: Arc<Shared>,
    mut queue: rtrb::Consumer<RecMsg>,
    cfg: WriterConfig,
    done: mpsc::Sender<Result<TakeDone, String>>,
) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: cfg.sample_rate,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let mut next_take = cfg.first_take;
    let mut pass = cfg.first_take;
    let mut open: Vec<Option<OpenTake>> = (0..NUM_TRACKS).map(|_| None).collect();

    let finish = |t: OpenTake, done: &mpsc::Sender<Result<TakeDone, String>>| {
        let mut info = t.info;
        info.frames = t.writer.len() as u64;
        let result = t.writer.finalize().map(|_| info).map_err(|e| format!("saving take: {e}"));
        let _ = done.send(result);
    };

    loop {
        match queue.pop() {
            Ok(RecMsg::Start { track, position, new_pass }) => {
                let t = track as usize;
                if let Some(prev) = open[t].take() {
                    finish(prev, &done);
                }
                let take = next_take;
                next_take += 1;
                if new_pass {
                    pass = take;
                }
                let file = format!("take-{take:04}-t{}.wav", t + 1);
                let info = TakeDone {
                    take,
                    track,
                    file: file.clone(),
                    start: position,
                    frames: 0,
                    latency: cfg.latency,
                    pass,
                };
                if let Ok(json) = serde_json::to_vec_pretty(&info) {
                    let _ = std::fs::write(sidecar_path(&cfg.audio_dir, &file), json);
                }
                match hound::WavWriter::create(cfg.audio_dir.join(&file), spec) {
                    Ok(writer) => open[t] = Some(OpenTake { writer, info, since_flush: 0 }),
                    Err(e) => {
                        let _ = done.send(Err(format!("cannot create {file}: {e}")));
                    }
                }
            }
            Ok(RecMsg::Samples { track, len, data }) => {
                if let Some(t) = open[track as usize].as_mut() {
                    for &s in &data[..len as usize] {
                        let v = f32_to_24(s);
                        if t.writer.write_sample(v).is_err() {
                            break;
                        }
                    }
                    t.since_flush += len as u32;
                    // Checkpoint the header about once a second so a crash loses little.
                    if t.since_flush >= cfg.sample_rate {
                        let _ = t.writer.flush();
                        t.since_flush = 0;
                    }
                }
            }
            Ok(RecMsg::Stop { track }) => {
                if let Some(t) = open[track as usize].take() {
                    finish(t, &done);
                }
            }
            Err(_) => {
                if shared.quit.load(Ordering::Relaxed) {
                    break;
                }
                // The device stopped mid-take: no Stop will come, so keep
                // what was recorded now.
                if shared.close_takes.swap(false, Ordering::Relaxed) {
                    for t in open.iter_mut().filter_map(Option::take) {
                        finish(t, &done);
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    // Shutting down mid-take: keep what was recorded.
    for t in open.into_iter().flatten() {
        finish(t, &done);
    }
}

#[cfg(test)]
mod pcm_tests {
    use super::f32_to_24;

    #[test]
    fn pcm_round_trips_exactly() {
        for v in [-8_388_608, -1, 0, 1, 4_194_303, 8_388_607] {
            assert_eq!(f32_to_24(v as f32 / 8_388_608.0), v);
        }
        assert_eq!(f32_to_24(1.5), 8_388_607);
        assert_eq!(f32_to_24(-1.5), -8_388_608);
    }
}

#[cfg(test)]
mod wind_tests {
    use super::*;
    use tape_core::Segment;

    #[test]
    fn wind_sound_is_the_tape_sped_up_quiet_and_in_direction() {
        let dir = std::env::temp_dir().join(format!("tape-wind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // One second of constant 0.5 on track 2, from 1 s.
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(dir.join("t.wav"), spec).unwrap();
        for _ in 0..48_000 {
            w.write_sample(f32_to_24(0.5)).unwrap();
        }
        w.finalize().unwrap();
        let mut session = Session::new(48_000);
        session.add_segment(
            1,
            Segment { take: 1, file: "t.wav".into(), start: 48_000, offset: 0, length: 48_000, pass: 0 },
        );
        let mut reader = TrackReader::new(&dir);
        let mut maker = GrainMaker::new(48_000);
        let mut grain = Grain::silent();

        // Forward from 1 s: track 2 sounds, quietly (−10 dB of 0.5 ≈ 0.158).
        maker.make(&mut reader, &session, 48_000, 6.0, db_to_gain(WIND_DB), &mut grain);
        let mid = grain.data[1][GRAIN / 2];
        assert!((mid - 0.158).abs() < 0.01, "{mid}");
        assert!(grain.data[0].iter().all(|&x| x == 0.0), "empty tracks stay silent");
        assert_eq!(grain.data[1][0], 0.0, "grains fade in");

        // Rewinding from 1 s hears the tape before it: nothing there.
        maker.make(&mut reader, &session, 48_000, -6.0, db_to_gain(WIND_DB), &mut grain);
        assert!(grain.data[1].iter().all(|&x| x == 0.0));
        // Rewinding from 2 s hears the take.
        maker.make(&mut reader, &session, 96_000, -6.0, db_to_gain(WIND_DB), &mut grain);
        assert!(grain.data[1][GRAIN / 2] > 0.14);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
