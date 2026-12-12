//! Mixdown: render the master bus to a stereo WAV, faster than real time.
//!
//! Uses the same mixer as the audio thread with the current fader settings, and
//! reads tracks straight from disk on its own thread.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use tape_core::{Mixer, NUM_TRACKS, Session, Snapshot};

use crate::disk::TrackReader;

pub struct BounceJob {
    pub path: PathBuf,
    /// 0..=1000.
    pub progress: Arc<AtomicU32>,
    pub cancel: Arc<AtomicBool>,
    pub handle: Option<JoinHandle<Result<(), String>>>,
}

impl BounceJob {
    pub fn is_done(&self) -> bool {
        self.handle.as_ref().is_none_or(|h| h.is_finished())
    }

    pub fn join(&mut self) -> Result<(), String> {
        match self.handle.take() {
            Some(h) => h.join().unwrap_or_else(|_| Err("mixdown crashed".into())),
            None => Ok(()),
        }
    }
}

/// Next free `mixdown-NNN.wav` in `dir`.
pub fn next_mixdown_path(dir: &std::path::Path) -> PathBuf {
    (1..)
        .map(|i| dir.join(format!("mixdown-{i:03}.wav")))
        .find(|p| !p.exists())
        .expect("unbounded range")
}

pub fn start(session: Arc<Session>, snap: Snapshot, audio_dir: PathBuf, path: PathBuf) -> BounceJob {
    let progress = Arc::new(AtomicU32::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (p, c, out) = (progress.clone(), cancel.clone(), path.clone());
    let handle = std::thread::Builder::new()
        .name("tape-mixdown".into())
        .spawn(move || render(&session, &snap, &audio_dir, &out, &p, &c))
        .expect("spawn mixdown thread");
    BounceJob { path, progress, cancel, handle: Some(handle) }
}

fn render(
    session: &Session,
    snap: &Snapshot,
    audio_dir: &std::path::Path,
    path: &std::path::Path,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<(), String> {
    const CHUNK: usize = 4096;
    let total = session.end_frame();
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: session.sample_rate,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    let mut reader = TrackReader::new(audio_dir);
    let mut mixer = Mixer::new();
    let mut tracks = vec![vec![0.0f32; CHUNK]; NUM_TRACKS];
    let (mut l, mut r) = (vec![0.0f32; CHUNK], vec![0.0f32; CHUNK]);

    let mut pos = 0u64;
    while pos < total {
        if cancel.load(Ordering::Relaxed) {
            drop(writer);
            let _ = std::fs::remove_file(path);
            return Err("mixdown cancelled".into());
        }
        let n = ((total - pos) as usize).min(CHUNK);
        for (t, buf) in tracks.iter_mut().enumerate() {
            reader.read(session, t, pos, &mut buf[..n]);
        }
        let sources: [&[f32]; NUM_TRACKS] = std::array::from_fn(|t| &tracks[t][..n]);
        mixer.process(&snap.tracks, snap.master_db, &sources, &mut l[..n], &mut r[..n]);
        for i in 0..n {
            for s in [l[i], r[i]] {
                writer
                    .write_sample((s.clamp(-1.0, 1.0) * 8_388_607.0) as i32)
                    .map_err(|e| e.to_string())?;
            }
        }
        pos += n as u64;
        progress.store((pos * 1000 / total.max(1)) as u32, Ordering::Relaxed);
    }
    writer.finalize().map_err(|e| e.to_string())
}
