//! Song folders on disk:
//!
//! ```text
//! my-song/
//!   session.json            sample rate, takes, mixer, locate points
//!   audio/take-0001-t1.wav  one mono 24-bit WAV per take
//!   mixdown/mixdown-001.wav stereo mixdowns (and .mp3)
//!   stems/stems-001/        exports for a DAW: "01 El.Bass.wav" per track
//! ```

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use tape_core::{Segment, Session};

use crate::disk::{TakeDone, sidecar_path};

pub struct Project {
    pub dir: PathBuf,
    pub session: Session,
}

impl Project {
    pub fn audio_dir(&self) -> PathBuf {
        self.dir.join("audio")
    }

    pub fn mixdown_dir(&self) -> PathBuf {
        self.dir.join("mixdown")
    }

    /// Exports for a DAW: one folder of track files per export.
    pub fn stems_dir(&self) -> PathBuf {
        self.dir.join("stems")
    }

    pub fn name(&self) -> String {
        self.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "song".into())
    }

    /// Open a song folder, or create it with `new_rate` if it has no session yet.
    /// Returns messages about anything recovered.
    pub fn open_or_create(dir: &Path, new_rate: u32) -> io::Result<(Project, Vec<String>)> {
        fs::create_dir_all(dir.join("audio"))?;
        fs::create_dir_all(dir.join("mixdown"))?;
        let mut project = if dir.join("session.json").exists() {
            Self::load(dir)?
        } else {
            Project { dir: dir.to_path_buf(), session: Session::new(new_rate) }
        };
        let notes = project.recover()?;
        project.save()?;
        Ok((project, notes))
    }

    /// Read a song that isn't open. It is only written to if a crash left
    /// takes to recover.
    pub fn read(dir: &Path) -> io::Result<Project> {
        let mut project = Self::load(dir)?;
        if !project.recover()?.is_empty() {
            project.save()?;
        }
        Ok(project)
    }

    fn load(dir: &Path) -> io::Result<Project> {
        let path = dir.join("session.json");
        let text = fs::read_to_string(&path)?;
        let mut session: Session = serde_json::from_str(&text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display())))?;
        session.normalize();
        Ok(Project { dir: dir.to_path_buf(), session })
    }

    /// Save atomically (write a temp file, then rename).
    pub fn save(&self) -> io::Result<()> {
        let tmp = self.dir.join("session.json.tmp");
        let json = serde_json::to_vec_pretty(&self.session).map_err(io::Error::other)?;
        fs::write(&tmp, json)?;
        fs::rename(tmp, self.dir.join("session.json"))
    }

    /// Place a finished take on its track, applying latency compensation:
    /// the take is shifted earlier by the round-trip latency. Returns false if the
    /// take was too short to keep.
    pub fn add_take(&mut self, done: &TakeDone) -> bool {
        let shifted = done.start as i64 - done.latency as i64;
        let offset = if shifted < 0 { (-shifted) as u64 } else { 0 };
        if done.frames <= offset {
            return false;
        }
        self.session.add_segment(
            done.track as usize,
            Segment {
                take: done.take,
                file: done.file.clone(),
                start: shifted.max(0) as u64,
                offset,
                length: done.frames - offset,
                pass: done.pass,
            },
        );
        true
    }

    pub fn remove_sidecar(&self, file: &str) {
        let _ = fs::remove_file(sidecar_path(&self.audio_dir(), file));
    }

    /// Recover takes left behind by a crash: each has a sidecar file but is not in
    /// the session. Their WAV headers are repaired and they are put back on tape.
    fn recover(&mut self) -> io::Result<Vec<String>> {
        let mut notes = Vec::new();
        let audio = self.audio_dir();
        let mut sidecars: Vec<PathBuf> = fs::read_dir(&audio)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.to_string_lossy().ends_with(".wav.json"))
            .collect();
        sidecars.sort();
        for side in sidecars {
            let Ok(text) = fs::read_to_string(&side) else { continue };
            let Ok(mut done) = serde_json::from_str::<TakeDone>(&text) else { continue };
            if !self.session.references(&done.file) {
                let wav = audio.join(&done.file);
                match repair_wav(&wav) {
                    Ok(frames) if frames > 0 => {
                        done.frames = frames;
                        if self.add_take(&done) {
                            notes.push(format!("Recovered take {} on track {}", done.take, done.track + 1));
                        }
                    }
                    Ok(_) => {}
                    Err(e) => notes.push(format!("Could not recover {}: {e}", done.file)),
                }
            }
            let _ = fs::remove_file(side);
        }
        Ok(notes)
    }
}

/// Fix the size fields of a WAV file whose header was not finalized.
/// Returns the number of frames in the file.
pub fn repair_wav(path: &Path) -> io::Result<u64> {
    let mut f = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let len = f.metadata()?.len();
    let mut head = [0u8; 12];
    f.read_exact(&mut head)?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a WAV file"));
    }
    let mut pos = 12u64;
    let mut block_align = 0u64;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos))?;
        let mut ch = [0u8; 8];
        f.read_exact(&mut ch)?;
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        if &ch[0..4] == b"fmt " {
            let mut fmt = [0u8; 16];
            f.read_exact(&mut fmt)?;
            block_align = u16::from_le_bytes([fmt[12], fmt[13]]) as u64;
        } else if &ch[0..4] == b"data" {
            if block_align == 0 {
                break;
            }
            let data_start = pos + 8;
            let frames = (len - data_start) / block_align;
            let data_len = frames * block_align;
            f.seek(SeekFrom::Start(pos + 4))?;
            f.write_all(&(data_len as u32).to_le_bytes())?;
            f.seek(SeekFrom::Start(4))?;
            f.write_all(&((data_start + data_len - 8) as u32).to_le_bytes())?;
            f.set_len(data_start + data_len)?;
            return Ok(frames);
        }
        pos += 8 + size + (size & 1);
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "no audio data found"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tape-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn latency_compensation_shifts_and_trims() {
        let dir = temp_dir("latency");
        let (mut p, _) = Project::open_or_create(&dir, 48_000).unwrap();
        let mut done =
            TakeDone { take: 1, track: 0, file: "a.wav".into(), start: 1000, frames: 500, latency: 300, pass: 1 };
        assert!(p.add_take(&done));
        assert_eq!(p.session.tracks[0].segments[0].start, 700);
        done.take = 2;
        done.start = 100;
        assert!(p.add_take(&done));
        let s = &p.session.tracks[0].segments[1];
        assert_eq!((s.start, s.offset, s.length), (0, 200, 300));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn repairs_unfinished_wav() {
        let dir = temp_dir("repair");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..1000 {
            w.write_sample(i).unwrap();
        }
        w.flush().unwrap();
        for i in 0..500 {
            w.write_sample(i).unwrap();
        }
        // Simulate a crash: the writer is never finalized, so the header still
        // says 1000 frames. (forget also skips flushing its buffer, so append
        // the 500 frames that were "on disk" ourselves.)
        std::mem::forget(w);
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(&[0u8; 1500]).unwrap();
        drop(f);
        let frames = repair_wav(&path).unwrap();
        assert!(frames >= 1500);
        assert_eq!(hound::WavReader::open(&path).unwrap().duration() as u64, frames);
        let _ = fs::remove_dir_all(dir);
    }
}
