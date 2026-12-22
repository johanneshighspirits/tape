//! Exports, faster than real time, of the song from L to R:
//!
//! - a mixdown of the master bus to a stereo WAV, optionally also a 320 kbps MP3,
//!   using the same mixer as the audio thread with the current fader settings;
//! - the tracks for a DAW: one mono WAV per track, without fader or pan, all the
//!   same length, with silence where nothing is recorded.
//!
//! Both go through the song's tape setting, as playback does, so an export
//! sounds like what you hear.
//!
//! Tracks are read straight from disk on the export's own thread.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use tape_core::{Deck, ExportKind, Mixer, NUM_TRACKS, Session, Snapshot, Tape, TapeMode};

use crate::disk::TrackReader;
use crate::project::Project;

const CHUNK: usize = 4096;
/// Audio run through the tape before an export starts, so its filters have
/// settled by the first frame.
const TAPE_PRIME: u64 = 4800;

/// Track audio as playback hears it: read from disk and through the tape,
/// lined up with the counter (the tape's oversampling delay is read ahead).
struct TapeReader {
    reader: TrackReader,
    tapes: Vec<Tape>,
    mode: TapeMode,
    primed: [bool; NUM_TRACKS],
}

impl TapeReader {
    fn new(audio_dir: &Path, session: &Session, mode: TapeMode) -> Self {
        TapeReader {
            reader: TrackReader::new(audio_dir),
            tapes: (0..NUM_TRACKS).map(|_| Tape::new(session.sample_rate)).collect(),
            mode,
            primed: [false; NUM_TRACKS],
        }
    }

    fn read(&mut self, session: &Session, t: usize, pos: u64, out: &mut [f32]) {
        if self.mode == TapeMode::Off {
            self.reader.read(session, t, pos, out);
            return;
        }
        let ahead = pos + Tape::LATENCY as u64;
        if !std::mem::replace(&mut self.primed[t], true) {
            let from = ahead.saturating_sub(TAPE_PRIME);
            let mut pre = vec![0.0; (ahead - from) as usize];
            self.reader.read(session, t, from, &mut pre);
            self.tapes[t].process(self.mode, &mut pre);
        }
        self.reader.read(session, t, ahead, out);
        self.tapes[t].process(self.mode, out);
    }
}

pub struct BounceJob {
    pub kind: ExportKind,
    /// What is written, relative to the song folder, for the notice when done:
    /// a file, or a folder of track files.
    pub target: String,
    /// 0..=1000.
    pub progress: Arc<AtomicU32>,
    pub cancel: Arc<AtomicBool>,
    pub handle: Option<JoinHandle<Result<String, String>>>,
}

impl BounceJob {
    pub fn is_done(&self) -> bool {
        self.handle.as_ref().is_none_or(|h| h.is_finished())
    }

    /// The export's result: a description of what was written, or an error.
    pub fn join(&mut self) -> Result<String, String> {
        match self.handle.take() {
            Some(h) => h.join().unwrap_or_else(|_| Err("export crashed".into())),
            None => Ok(String::new()),
        }
    }
}

/// A song's share mix made without opening the song: from its folder, with no
/// audio device. The same mix, with the same fingerprint, as a share export of
/// the open song. Dropping it stops the mixing.
pub struct ShareMix {
    spec: Option<ExportSpec>,
    fingerprint: String,
    mp3: PathBuf,
    job: Option<BounceJob>,
}

impl ShareMix {
    /// Read the song in `dir`. Err says why there is nothing to share.
    pub fn new(dir: &Path) -> Result<ShareMix, String> {
        let project = Project::read(dir).map_err(|e| format!("reading the song: {e}"))?;
        let session = &project.session;
        if session.end_frame() == 0 {
            return Err("nothing recorded yet".into());
        }
        let range = session.song_range();
        if range.is_empty() {
            return Err("R must be after L in the song".into());
        }
        let snap = Deck::of_session(session).snapshot(false, [false; NUM_TRACKS]);
        let title = project.name();
        let fingerprint = mix_fingerprint(session, &snap, &range, &title);
        let out = project.mixdown_dir().join("share");
        std::fs::create_dir_all(project.mixdown_dir()).map_err(|e| e.to_string())?;
        let mp3 = out.with_extension("mp3");
        let audio_dir = project.audio_dir();
        let session = Arc::new(project.session);
        let spec = ExportSpec { kind: ExportKind::Share, session, snap, audio_dir, range, out, title };
        Ok(ShareMix { spec: Some(spec), fingerprint, mp3, job: None })
    }

    /// As [`crate::Engine::mix_fingerprint`].
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Start mixing, on a thread of its own.
    pub fn start(&mut self) {
        if let Some(spec) = self.spec.take() {
            self.job = Some(start(spec, String::new()));
        }
    }

    pub fn progress(&self) -> Option<f32> {
        self.job.as_ref().map(|j| j.progress.load(Ordering::Relaxed) as f32 / 1000.0)
    }

    /// The MP3, once, when it is done.
    pub fn poll(&mut self) -> Option<Result<PathBuf, String>> {
        if !self.job.as_ref()?.is_done() {
            return None;
        }
        Some(self.job.take()?.join().map(|_| self.mp3.clone()))
    }
}

impl Drop for ShareMix {
    fn drop(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.cancel.store(true, Ordering::Relaxed);
            let _ = job.join();
        }
    }
}

/// Next free `mixdown-NNN` in `dir` (checks both .wav and .mp3).
pub fn next_mixdown_base(dir: &Path) -> PathBuf {
    (1..)
        .map(|i| dir.join(format!("mixdown-{i:03}")))
        .find(|p| !p.with_extension("wav").exists() && !p.with_extension("mp3").exists())
        .expect("unbounded range")
}

/// Next free `stems-NNN` folder in `dir`.
pub fn next_stems_dir(dir: &Path) -> PathBuf {
    (1..).map(|i| dir.join(format!("stems-{i:03}"))).find(|p| !p.exists()).expect("unbounded range")
}

/// File name for a track in a DAW export: "01 El.Bass.wav", "02 Track 2.wav".
pub fn track_file_name(track: usize, name: &str) -> String {
    let clean: String =
        name.trim().chars().map(|c| if c == '/' || c == ':' || c.is_control() { '-' } else { c }).collect();
    let label = if clean.is_empty() { format!("Track {}", track + 1) } else { clean };
    format!("{:02} {label}.wav", track + 1)
}

pub struct ExportSpec {
    pub kind: ExportKind,
    pub session: Arc<Session>,
    pub snap: Snapshot,
    pub audio_dir: PathBuf,
    pub range: Range<u64>,
    /// Mixdown: path without extension. Tracks: the folder to create.
    pub out: PathBuf,
    /// Song name, used as the MP3 title.
    pub title: String,
}

/// A fingerprint of everything that decides how the L–R mix sounds as an MP3:
/// the takes on tape, the mixer, the tape mode, L and R, and the title (in
/// the MP3's tags). The same fingerprint means the same mix, so sharing it
/// again needs no mixing and no upload. Positions, meters and the monitor
/// don't count.
pub fn mix_fingerprint(session: &Session, snap: &Snapshot, range: &Range<u64>, title: &str) -> String {
    // Where each track sits as heard: a stereo pair's sides, not its pan setting.
    let mixer: Vec<_> = snap
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.volume_db.to_bits(), tape_core::mixer::channel_pan(&snap.tracks, i).to_bits(), t.mute, t.solo))
        .collect();
    let takes: Vec<_> = session.tracks.iter().map(|t| &t.segments).collect();
    let text = format!(
        "mp3 320k v1|{}|{range:?}|{takes:?}|{mixer:?}|{}|{:?}|{title}",
        snap.sample_rate,
        snap.master_db.to_bits(),
        snap.tape
    );
    // FNV-1a, 64 bits: the same in every build (std's hasher isn't promised to be).
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

pub fn start(spec: ExportSpec, target: String) -> BounceJob {
    let progress = Arc::new(AtomicU32::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (p, c) = (progress.clone(), cancel.clone());
    let kind = spec.kind;
    let handle = std::thread::Builder::new()
        .name("tape-export".into())
        .spawn(move || match spec.kind {
            ExportKind::Mix | ExportKind::MixAndMp3 | ExportKind::Mp3 | ExportKind::Share => render_mix(&spec, &p, &c),
            ExportKind::Tracks => render_tracks(&spec, &p, &c),
        })
        .expect("spawn export thread");
    BounceJob { kind, target, progress, cancel, handle: Some(handle) }
}

fn wav_spec(channels: u16, sample_rate: u32) -> hound::WavSpec {
    hound::WavSpec { channels, sample_rate, bits_per_sample: 24, sample_format: hound::SampleFormat::Int }
}

use crate::disk::f32_to_24 as to_24;

/// Walk the range in chunks, reporting progress; stops early when cancelled.
fn for_each_chunk(
    range: &Range<u64>,
    progress: &AtomicU32,
    cancel: &AtomicBool,
    mut f: impl FnMut(u64, usize) -> Result<(), String>,
) -> Result<(), String> {
    let total = range.end - range.start;
    let mut pos = range.start;
    while pos < range.end {
        if cancel.load(Ordering::Relaxed) {
            return Err("export cancelled".into());
        }
        let n = ((range.end - pos) as usize).min(CHUNK);
        f(pos, n)?;
        pos += n as u64;
        progress.store(((pos - range.start) * 1000 / total.max(1)) as u32, Ordering::Relaxed);
    }
    Ok(())
}

fn render_mix(spec: &ExportSpec, progress: &AtomicU32, cancel: &AtomicBool) -> Result<String, String> {
    let wav_path = spec.out.with_extension("wav");
    let mp3_path = spec.out.with_extension("mp3");
    // An MP3 export and a share are the MP3 alone; the others have the WAV.
    let mut wav = match spec.kind {
        ExportKind::Mp3 | ExportKind::Share => None,
        _ => Some(
            hound::WavWriter::create(&wav_path, wav_spec(2, spec.session.sample_rate)).map_err(|e| e.to_string())?,
        ),
    };
    let mut mp3 = match spec.kind {
        ExportKind::MixAndMp3 | ExportKind::Mp3 | ExportKind::Share => {
            Some(Mp3Writer::create(&mp3_path, spec.session.sample_rate, &spec.title)?)
        }
        _ => None,
    };
    // A share also gets its waveform, for the listening page.
    let mut wave = (spec.kind == ExportKind::Share).then(|| Waveform::new(spec.range.end - spec.range.start));
    let mut reader = TapeReader::new(&spec.audio_dir, &spec.session, spec.snap.tape);
    let mut mixer = Mixer::new();
    let mut tracks = vec![vec![0.0f32; CHUNK]; NUM_TRACKS];
    let (mut l, mut r) = (vec![0.0f32; CHUNK], vec![0.0f32; CHUNK]);

    let result = for_each_chunk(&spec.range, progress, cancel, |pos, n| {
        for (t, buf) in tracks.iter_mut().enumerate() {
            reader.read(&spec.session, t, pos, &mut buf[..n]);
        }
        let sources: [&[f32]; NUM_TRACKS] = std::array::from_fn(|t| &tracks[t][..n]);
        mixer.process(&spec.snap.tracks, spec.snap.master_db, &sources, &mut l[..n], &mut r[..n]);
        if let Some(wav) = &mut wav {
            for i in 0..n {
                wav.write_sample(to_24(l[i])).map_err(|e| e.to_string())?;
                wav.write_sample(to_24(r[i])).map_err(|e| e.to_string())?;
            }
        }
        if let Some(mp3) = &mut mp3 {
            for x in l[..n].iter_mut().chain(r[..n].iter_mut()) {
                *x = x.clamp(-1.0, 1.0);
            }
            mp3.write(&l[..n], &r[..n])?;
        }
        if let Some(wave) = &mut wave {
            wave.add(&l[..n], &r[..n]);
        }
        Ok(())
    });
    if let Err(e) = result {
        drop(wav);
        drop(mp3);
        let _ = std::fs::remove_file(&wav_path);
        let _ = std::fs::remove_file(&mp3_path);
        return Err(e);
    }
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(mp3) = mp3 {
        mp3.finish()?;
    }
    if let Some(wave) = wave {
        let seconds = (spec.range.end - spec.range.start) as f64 / spec.session.sample_rate as f64;
        std::fs::write(wave_path(&mp3_path), wave.to_json(seconds)).map_err(|e| format!("saving the waveform: {e}"))?;
    }
    match wav {
        Some(wav) => {
            wav.finalize().map_err(|e| e.to_string())?;
            match spec.kind {
                ExportKind::MixAndMp3 => Ok(format!("mixdown/{} and {}", name(&wav_path), name(&mp3_path))),
                _ => Ok(format!("mixdown/{}", name(&wav_path))),
            }
        }
        None => Ok(format!("mixdown/{}", name(&mp3_path))),
    }
}

/// Bars in a shared song's waveform: enough for a phone's width.
pub const WAVE_BARS: usize = 240;

/// Where a share's waveform is kept: beside its MP3.
pub fn wave_path(mp3: &Path) -> PathBuf {
    mp3.with_extension("wave.json")
}

/// A lo-res waveform: how loud (RMS) each of `WAVE_BARS` equal parts of the
/// song is, 0–255. Loudness rather than peaks, so a song's parts (a quiet
/// verse, a loud chorus, a break) stand apart.
struct Waveform {
    total: u64,
    at: u64,
    /// Per bar: the sum of squares (of both sides) and the frames in it.
    bars: Vec<(f64, u64)>,
}

impl Waveform {
    fn new(total: u64) -> Self {
        Waveform { total: total.max(1), at: 0, bars: vec![(0.0, 0); WAVE_BARS] }
    }

    fn add(&mut self, l: &[f32], r: &[f32]) {
        for (a, b) in l.iter().zip(r) {
            let bar = ((self.at * WAVE_BARS as u64) / self.total).min(WAVE_BARS as u64 - 1) as usize;
            let (sum, n) = &mut self.bars[bar];
            *sum += (*a as f64 * *a as f64 + *b as f64 * *b as f64) / 2.0;
            *n += 1;
            self.at += 1;
        }
    }

    /// `{"seconds": …, "peaks": [0–255, …]}`
    fn to_json(&self, seconds: f64) -> String {
        let peaks: Vec<u8> = self
            .bars
            .iter()
            .map(|&(sum, n)| ((sum / n.max(1) as f64).sqrt().clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect();
        serde_json::json!({ "seconds": (seconds * 1000.0).round() / 1000.0, "peaks": peaks }).to_string()
    }
}

fn render_tracks(spec: &ExportSpec, progress: &AtomicU32, cancel: &AtomicBool) -> Result<String, String> {
    // One stem per mixer strip (a stereo pair is one stereo file), and only
    // strips with something recorded between L and R.
    let used: Vec<Vec<usize>> = spec
        .snap
        .strips()
        .into_iter()
        .map(|(first, stereo)| if stereo { vec![first, first + 1] } else { vec![first] })
        .filter(|ts| ts.iter().any(|&t| spec.session.has_audio_in(t, &spec.range)))
        .collect();
    if used.is_empty() {
        return Err("no track has audio between L and R".into());
    }
    std::fs::create_dir_all(&spec.out).map_err(|e| e.to_string())?;
    let mut writers = Vec::new();
    for ts in &used {
        let path = spec.out.join(track_file_name(ts[0], &spec.session.tracks[ts[0]].name));
        let channels = ts.len() as u16;
        let w =
            hound::WavWriter::create(&path, wav_spec(channels, spec.session.sample_rate)).map_err(|e| e.to_string())?;
        writers.push((ts, w));
    }
    let mut reader = TapeReader::new(&spec.audio_dir, &spec.session, spec.snap.tape);
    let mut bufs = [vec![0.0f32; CHUNK], vec![0.0f32; CHUNK]];
    let result = for_each_chunk(&spec.range, progress, cancel, |pos, n| {
        for (ts, w) in writers.iter_mut() {
            for (&t, buf) in ts.iter().zip(bufs.iter_mut()) {
                reader.read(&spec.session, t, pos, &mut buf[..n]);
            }
            for i in 0..n {
                for buf in &bufs[..ts.len()] {
                    w.write_sample(to_24(buf[i])).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    });
    if let Err(e) = result {
        drop(writers);
        let _ = std::fs::remove_dir_all(&spec.out);
        return Err(e);
    }
    for (_, w) in writers {
        w.finalize().map_err(|e| e.to_string())?;
    }
    let folder = spec.out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let count = if used.len() == 1 { "1 stem".to_string() } else { format!("{} stems", used.len()) };
    Ok(format!("{count} in stems/{folder}/"))
}

/// A stereo MP3 file: 320 kbps constant bit rate, LAME's best quality.
struct Mp3Writer {
    encoder: mp3lame_encoder::Encoder,
    file: BufWriter<File>,
    buf: Vec<u8>,
}

impl Mp3Writer {
    fn create(path: &Path, sample_rate: u32, title: &str) -> Result<Self, String> {
        use mp3lame_encoder::{Bitrate, Builder, Id3Tag, Mode, Quality};
        let fail = |what: &str| format!("MP3 encoder: {what}");
        let mut b = Builder::new().ok_or_else(|| fail("could not start"))?;
        b.set_num_channels(2).map_err(|e| fail(&e.to_string()))?;
        b.set_sample_rate(sample_rate).map_err(|e| fail(&e.to_string()))?;
        // MP3 tops out at 48 kHz: higher rates are resampled by LAME.
        if sample_rate > 48_000 {
            b.set_output_sample_rate(std::num::NonZeroU32::new(48_000)).map_err(|e| fail(&e.to_string()))?;
        }
        b.set_brate(Bitrate::Kbps320).map_err(|e| fail(&e.to_string()))?;
        b.set_mode(Mode::JointStereo).map_err(|e| fail(&e.to_string()))?;
        b.set_quality(Quality::Best).map_err(|e| fail(&e.to_string()))?;
        b.set_to_write_vbr_tag(false).map_err(|e| fail(&e.to_string()))?;
        let tag =
            Id3Tag { title: title.as_bytes(), artist: &[], album: &[], album_art: &[], year: &[], comment: b"Tejp" };
        b.set_id3_tag(tag).map_err(|e| fail(&format!("{e:?}")))?;
        let encoder = b.build().map_err(|e| fail(&e.to_string()))?;
        let file = File::create(path).map_err(|e| e.to_string())?;
        Ok(Self { encoder, file: BufWriter::new(file), buf: Vec::new() })
    }

    fn write(&mut self, left: &[f32], right: &[f32]) -> Result<(), String> {
        self.buf.clear();
        self.buf.reserve(mp3lame_encoder::max_required_buffer_size(left.len()));
        self.encoder
            .encode_to_vec(mp3lame_encoder::DualPcm { left, right }, &mut self.buf)
            .map_err(|e| format!("MP3 encoder: {e}"))?;
        self.file.write_all(&self.buf).map_err(|e| e.to_string())
    }

    fn finish(mut self) -> Result<(), String> {
        self.buf.clear();
        self.buf.reserve(7200);
        self.encoder
            .flush_to_vec::<mp3lame_encoder::FlushGap>(&mut self.buf)
            .map_err(|e| format!("MP3 encoder: {e}"))?;
        self.file.write_all(&self.buf).map_err(|e| e.to_string())?;
        self.file.flush().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_bars_cover_the_song() {
        let mut w = Waveform::new(480);
        // A steady first half, silence, then clipping in the last bar.
        w.add(&[0.25; 240], &[-0.25; 240]);
        let mut loud = [0.0f32; 240];
        loud[238] = -1.5;
        loud[239] = 1.5;
        w.add(&loud, &loud);
        let json: serde_json::Value = serde_json::from_str(&w.to_json(0.01)).unwrap();
        let peaks: Vec<u64> = json["peaks"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
        assert_eq!(peaks.len(), WAVE_BARS);
        assert_eq!(peaks[0], 64);
        assert_eq!(peaks[WAVE_BARS / 2 - 1], 64);
        assert_eq!(peaks[WAVE_BARS / 2], 0);
        assert_eq!(peaks[WAVE_BARS - 1], 255);
        assert_eq!(json["seconds"], 0.01);
    }

    #[test]
    fn track_files_sort_and_are_safe() {
        assert_eq!(track_file_name(1, "El.Bass"), "02 El.Bass.wav");
        assert_eq!(track_file_name(7, ""), "08 Track 8.wav");
        assert_eq!(track_file_name(0, "a/b:c"), "01 a-b-c.wav");
    }

    #[test]
    fn the_mix_fingerprint_changes_with_the_sound_only() {
        use tape_core::Segment;
        let mut session = Session::new(48_000);
        let snap = Deck::new(48_000).snapshot(false, [false; NUM_TRACKS]);
        let fp = |session: &Session, snap: &Snapshot, title: &str| {
            mix_fingerprint(session, snap, &session.song_range(), title)
        };
        let base = fp(&session, &snap, "Song");
        assert_eq!(base.len(), 16);
        assert_eq!(fp(&session.clone(), &snap, "Song"), base, "the same mix, the same fingerprint");

        let mut moved = snap;
        moved.position = 96_000;
        moved.locates[0] = Some(1);
        assert_eq!(fp(&session, &moved, "Song"), base, "where the tape is doesn't matter");

        let mut louder = snap;
        louder.tracks[2].volume_db += 0.1;
        assert_ne!(fp(&session, &louder, "Song"), base, "a fader");
        let mut muted = snap;
        muted.tracks[0].mute = true;
        assert_ne!(fp(&session, &muted, "Song"), base, "a mute");
        let mut taped = snap;
        taped.tape = if snap.tape == TapeMode::Off { TapeMode::Light } else { TapeMode::Off };
        assert_ne!(fp(&session, &taped, "Song"), base, "the tape mode");
        assert_ne!(fp(&session, &snap, "Song 2"), base, "the title");

        session.add_segment(
            0,
            Segment { take: 1, file: "take-0001-t1.wav".into(), start: 0, offset: 0, length: 48_000, pass: 0 },
        );
        let with_take = fp(&session, &snap, "Song");
        assert_ne!(with_take, base, "a new take");
        session.song_end = Some(24_000);
        assert_ne!(fp(&session, &snap, "Song"), with_take, "the R marker");
    }

    #[test]
    fn a_closed_song_makes_the_same_share_mix() {
        use tape_core::Segment;
        let dir = std::env::temp_dir().join(format!("tape-share-mix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("audio")).unwrap();
        let mut session = Session::new(48_000);
        session.tracks[0].volume_db = -6.0;
        let save = |s: &Session| std::fs::write(dir.join("session.json"), serde_json::to_vec(s).unwrap()).unwrap();
        save(&session);
        assert!(ShareMix::new(&dir).is_err(), "nothing recorded");
        let mut w = hound::WavWriter::create(dir.join("audio/take-0001-t1.wav"), wav_spec(1, 48_000)).unwrap();
        (0..48_000).for_each(|_| w.write_sample(to_24(0.5)).unwrap());
        w.finalize().unwrap();
        session.add_segment(
            0,
            Segment { take: 1, file: "take-0001-t1.wav".into(), start: 0, offset: 0, length: 48_000, pass: 0 },
        );
        save(&session);
        let before = std::fs::read(dir.join("session.json")).unwrap();

        let mut mix = ShareMix::new(&dir).unwrap();
        let snap = Deck::of_session(&session).snapshot(false, [false; NUM_TRACKS]);
        assert_eq!(snap.tracks[0].volume_db, -6.0);
        let title = dir.file_name().unwrap().to_string_lossy();
        assert_eq!(mix.fingerprint(), mix_fingerprint(&session, &snap, &session.song_range(), &title));
        mix.start();
        let mp3 = loop {
            if let Some(done) = mix.poll() {
                break done.unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(std::fs::metadata(&mp3).unwrap().len() > 30_000 && wave_path(&mp3).exists());
        assert_eq!(std::fs::read(dir.join("session.json")).unwrap(), before, "the song isn't written to");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exports_cover_l_to_r() {
        use tape_core::Segment;
        let dir = std::env::temp_dir().join(format!("tape-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let audio = dir.join("audio");
        std::fs::create_dir_all(&audio).unwrap();
        // A one-second take of constant 0.5 on track 2, placed at 1 s.
        let mut w = hound::WavWriter::create(audio.join("take-0001-t2.wav"), wav_spec(1, 48_000)).unwrap();
        for _ in 0..48_000 {
            w.write_sample(to_24(0.5)).unwrap();
        }
        w.finalize().unwrap();
        let mut session = Session::new(48_000);
        session.tracks[1].name = "El.Bass".into();
        session.add_segment(
            1,
            Segment { take: 1, file: "take-0001-t2.wav".into(), start: 48_000, offset: 0, length: 48_000, pass: 0 },
        );
        session.song_start = Some(24_000);
        session.song_end = Some(120_000);
        let session = Arc::new(session);
        let mut clean = Deck::new(48_000);
        clean.tape = TapeMode::Off;
        let clean = clean.snapshot(false, [false; NUM_TRACKS]);
        let spec = |kind, out: PathBuf| ExportSpec {
            kind,
            session: session.clone(),
            snap: clean,
            audio_dir: audio.clone(),
            range: session.song_range(),
            out,
            title: "t".into(),
        };
        let (p, c) = (AtomicU32::new(0), AtomicBool::new(false));

        let msg = render_tracks(&spec(ExportKind::Tracks, dir.join("stems/stems-001")), &p, &c).unwrap();
        assert_eq!(msg, "1 stem in stems/stems-001/");
        let mut r = hound::WavReader::open(dir.join("stems/stems-001/02 El.Bass.wav")).unwrap();
        assert_eq!(r.duration(), 96_000, "L to R");
        let samples: Vec<i32> = r.samples::<i32>().map(Result::unwrap).collect();
        assert_eq!(samples[23_999], 0, "silence before the take");
        assert_eq!(samples[24_000], to_24(0.5), "the take, unprocessed");
        assert_eq!(samples[72_000], 0, "silence after it");
        assert!(!dir.join("stems/stems-001/01 Track 1.wav").exists(), "empty tracks are left out");
        assert_eq!(p.load(Ordering::Relaxed), 1000);

        std::fs::create_dir_all(dir.join("mixdown")).unwrap();
        let msg = render_mix(&spec(ExportKind::MixAndMp3, dir.join("mixdown/mixdown-001")), &p, &c).unwrap();
        assert_eq!(msg, "mixdown/mixdown-001.wav and mixdown-001.mp3");
        let r = hound::WavReader::open(dir.join("mixdown/mixdown-001.wav")).unwrap();
        assert_eq!((r.spec().channels, r.duration()), (2, 96_000));
        assert!(std::fs::metadata(dir.join("mixdown/mixdown-001.mp3")).unwrap().len() > 50_000);
        let msg = render_mix(&spec(ExportKind::Mp3, dir.join("mixdown/mixdown-002")), &p, &c).unwrap();
        assert_eq!(msg, "mixdown/mixdown-002.mp3");
        assert!(!dir.join("mixdown/mixdown-002.wav").exists(), "MP3 only");
        assert!(std::fs::metadata(dir.join("mixdown/mixdown-002.mp3")).unwrap().len() > 50_000);

        // With tape on, the take is shaped but stays where it was on the counter.
        let mut taped = spec(ExportKind::Tracks, dir.join("stems/stems-002"));
        taped.snap.tape = TapeMode::Light;
        render_tracks(&taped, &p, &c).unwrap();
        let mut r = hound::WavReader::open(dir.join("stems/stems-002/02 El.Bass.wav")).unwrap();
        let taped: Vec<i32> = r.samples::<i32>().map(Result::unwrap).collect();
        assert_eq!(taped.len(), 96_000);
        assert!(taped[..23_980].iter().all(|&s| s == 0), "nothing before the take");
        let onset = taped.iter().position(|&s| s > to_24(0.25)).unwrap();
        assert!((24_000..24_004).contains(&onset), "the take starts on time: {onset}");
        assert_ne!(taped, samples, "and it went through the tape");

        // Tracks 1–2 as a stereo pair: one stereo stem, track 1 on the left.
        let mut pair = spec(ExportKind::Tracks, dir.join("stems/stems-003"));
        pair.snap.tracks[0].linked = true;
        assert_eq!(render_tracks(&pair, &p, &c).unwrap(), "1 stem in stems/stems-003/");
        let mut r = hound::WavReader::open(dir.join("stems/stems-003/01 Track 1.wav")).unwrap();
        assert_eq!((r.spec().channels, r.duration()), (2, 96_000));
        let lr: Vec<i32> = r.samples::<i32>().map(Result::unwrap).collect();
        assert_eq!((lr[2 * 24_000], lr[2 * 24_000 + 1]), (0, to_24(0.5)), "left silent, right the take");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mp3_writer_makes_a_playable_file() {
        let path = std::env::temp_dir().join(format!("tape-mp3-{}.mp3", std::process::id()));
        let mut w = Mp3Writer::create(&path, 48_000, "Test").unwrap();
        let tone: Vec<f32> =
            (0..48_000).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5).collect();
        for chunk in tone.chunks(CHUNK) {
            w.write(chunk, chunk).unwrap();
        }
        w.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"ID3"), "ID3 tag first");
        // One second at 320 kbps is about 40 kB.
        assert!((35_000..50_000).contains(&bytes.len()), "{} bytes", bytes.len());
        // Core Audio must read it as a 48 kHz stereo MP3 of about a second.
        let info = std::process::Command::new("/usr/bin/afinfo").arg(&path).output().unwrap();
        let info = String::from_utf8_lossy(&info.stdout);
        assert!(info.contains("2 ch,  48000 Hz, .mp3"), "{info}");
        assert!(info.contains("bit rate: 320000"), "{info}");
        let secs: f64 = info
            .lines()
            .find_map(|l| l.strip_prefix("estimated duration: "))
            .and_then(|l| l.trim_end_matches(" sec").parse().ok())
            .unwrap();
        assert!(secs >= 1.0, "the end of the mix must not be cut off: {secs} s");
        let _ = std::fs::remove_file(&path);
    }
}
