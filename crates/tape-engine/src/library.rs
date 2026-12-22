//! The songs folder: listing songs, their size on disk, and purging takes that
//! are no longer heard: undone, too short to keep, or completely recorded over.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tape_core::Session;

use crate::album::subfolders;
use crate::disk::sidecar_path;

/// One song folder, as shown in the song picker.
#[derive(Debug, Clone)]
pub struct SongInfo {
    pub name: String,
    pub dir: PathBuf,
    /// The album it is in: the folder between the songs folder and its own.
    pub album: Option<String>,
    /// Every file in the folder, audio and mixdowns included.
    pub total_bytes: u64,
    /// Takes in `audio/` that are never heard: not on tape, or recorded over.
    pub unused: Vec<PathBuf>,
    pub unused_bytes: u64,
    /// Length of the recorded material in frames, and the song's rate.
    pub length_frames: u64,
    pub sample_rate: u32,
    /// When the song was last saved.
    pub modified: Option<SystemTime>,
}

/// A song folder is any folder with a session.json in it.
pub fn is_song(dir: &Path) -> bool {
    dir.join("session.json").is_file()
}

/// All songs in `root` and in its albums, most recently changed first.
pub fn list_songs(root: &Path) -> io::Result<Vec<SongInfo>> {
    fs::read_dir(root)?; // say so when the songs folder can't be read
    let mut songs = Vec::new();
    for dir in subfolders(root) {
        if is_song(&dir) {
            songs.extend(song_info(&dir));
            continue;
        }
        let album = dir.file_name().map(|n| n.to_string_lossy().into_owned());
        for song in subfolders(&dir).iter().filter(|d| is_song(d)) {
            songs.extend(song_info(song).map(|info| SongInfo { album: album.clone(), ..info }));
        }
    }
    songs.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
    Ok(songs)
}

/// Size and unused takes of one song folder.
pub fn song_info(dir: &Path) -> io::Result<SongInfo> {
    let session_path = dir.join("session.json");
    let mut session = read_session(&session_path)?;
    // What the song would be after a purge: takes that are recorded over are gone.
    session.drop_hidden();
    let modified = fs::metadata(&session_path).and_then(|m| m.modified()).ok();

    let mut unused = Vec::new();
    let mut unused_bytes = 0;
    let audio = dir.join("audio");
    if let Ok(entries) = fs::read_dir(&audio) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            if !name.ends_with(".wav") || session.references(name) {
                continue;
            }
            // A take with a sidecar was interrupted by a crash: opening the song
            // recovers it, so it is not unused.
            if sidecar_path(&audio, name).exists() {
                continue;
            }
            unused_bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
            unused.push(path);
        }
    }
    unused.sort();

    Ok(SongInfo {
        name: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        dir: dir.to_path_buf(),
        album: None,
        total_bytes: folder_size(dir),
        unused,
        unused_bytes,
        length_frames: session.end_frame(),
        sample_rate: session.sample_rate,
        modified,
    })
}

fn read_session(path: &Path) -> io::Result<Session> {
    let text = fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Total size of every file under `dir`.
pub fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => folder_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

/// How a purge gets rid of files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeMethod {
    /// Moved to the user's Trash, so they can be put back.
    Trash,
    /// The song is on another drive than the Trash: deleted for good.
    Delete,
}

fn trash_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".Trash"))
}

/// Whether purging `song` can use the Trash (same drive as ~/.Trash).
pub fn purge_method(song: &Path) -> PurgeMethod {
    use std::os::unix::fs::MetadataExt;
    let dev = |p: &Path| fs::metadata(p).map(|m| m.dev()).ok();
    match (trash_dir().as_deref().and_then(dev), dev(song)) {
        (Some(a), Some(b)) if a == b => PurgeMethod::Trash,
        _ => PurgeMethod::Delete,
    }
}

/// Get rid of a song's unused takes. Takes that are recorded over are first
/// taken off the song (so undo no longer reaches them). Returns how many files
/// and bytes went.
pub fn purge(song: &SongInfo, method: PurgeMethod) -> io::Result<(usize, u64)> {
    let session_path = song.dir.join("session.json");
    let mut session = read_session(&session_path)?;
    // Undone takes' files are among the unused, so redo can't bring them back.
    let redo = !std::mem::take(&mut session.undone).is_empty();
    if !session.drop_hidden().is_empty() || redo {
        let tmp = song.dir.join("session.json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&session).map_err(io::Error::other)?)?;
        fs::rename(&tmp, &session_path)?;
    }
    let mut count = 0;
    let mut bytes = 0;
    for file in &song.unused {
        let size = fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        match method {
            PurgeMethod::Trash => {
                let trash = trash_dir().ok_or_else(|| io::Error::other("no home folder"))?;
                let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let target = free_name(&trash, &format!("{} {}", song.name, name));
                fs::rename(file, target)?;
            }
            PurgeMethod::Delete => fs::remove_file(file)?,
        }
        count += 1;
        bytes += size;
    }
    Ok((count, bytes))
}

/// Get rid of a whole song folder: its session, every take and every export.
/// With the Trash it can be put back from Finder (as "name", or "name 2" if the
/// Trash already holds one).
pub fn delete_song(song: &SongInfo, method: PurgeMethod) -> io::Result<()> {
    match method {
        PurgeMethod::Trash => {
            let trash = trash_dir().ok_or_else(|| io::Error::other("no home folder"))?;
            fs::rename(&song.dir, free_name(&trash, &song.name))
        }
        PurgeMethod::Delete => fs::remove_dir_all(&song.dir),
    }
}

/// How many takes (audio files) a song folder holds.
pub fn audio_file_count(dir: &Path) -> usize {
    fs::read_dir(dir.join("audio"))
        .map(|d| d.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "wav")).count())
        .unwrap_or(0)
}

/// `dir/name`, or `dir/name 2`, `dir/name 3`… if it is taken (as Finder does).
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    (2..)
        .map(|n| dir.join(if ext.is_empty() { format!("{stem} {n}") } else { format!("{stem} {n}.{ext}") }))
        .find(|p| !p.exists())
        .expect("some name is free")
}

/// Sizes as Finder shows them (decimal units).
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 { format!("{value:.1} {}", UNITS[unit]) } else { format!("{value:.0} {}", UNITS[unit]) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tape_core::Segment;

    #[test]
    fn deleting_a_song_takes_its_whole_folder() {
        let root = std::env::temp_dir().join(format!("tape-lib-delete-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let song = root.join("gone");
        fs::create_dir_all(song.join("audio")).unwrap();
        fs::write(song.join("session.json"), serde_json::to_vec(&Session::new(48_000)).unwrap()).unwrap();
        fs::write(song.join("audio/take-0001-t1.wav"), b"x").unwrap();
        fs::write(song.join("audio/take-0002-t1.wav"), b"x").unwrap();
        let info = song_info(&song).unwrap();
        assert_eq!(audio_file_count(&song), 2);
        delete_song(&info, PurgeMethod::Delete).unwrap();
        assert!(!song.exists());
        assert!(root.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn finds_unused_takes_and_sizes() {
        let root = std::env::temp_dir().join(format!("tape-lib-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let song = root.join("demo");
        fs::create_dir_all(song.join("audio")).unwrap();
        fs::create_dir_all(song.join("mixdown")).unwrap();
        let mut s = Session::new(48_000);
        s.add_segment(
            0,
            Segment { take: 2, file: "take-0002-t1.wav".into(), start: 0, offset: 0, length: 48_000, pass: 0 },
        );
        // Take 4 is recorded over by take 5 on track 2.
        s.add_segment(
            1,
            Segment { take: 4, file: "take-0004-t2.wav".into(), start: 100, offset: 0, length: 900, pass: 0 },
        );
        s.add_segment(
            1,
            Segment { take: 5, file: "take-0005-t2.wav".into(), start: 0, offset: 0, length: 2000, pass: 0 },
        );
        // Take 1 was undone: redo could bring it back until a purge.
        s.undone.push(vec![(
            0,
            Segment { take: 1, file: "take-0001-t1.wav".into(), start: 0, offset: 0, length: 10, pass: 0 },
        )]);
        fs::write(song.join("session.json"), serde_json::to_vec(&s).unwrap()).unwrap();
        fs::write(song.join("audio/take-0001-t1.wav"), vec![0; 300]).unwrap(); // undone
        fs::write(song.join("audio/take-0002-t1.wav"), vec![0; 500]).unwrap(); // on tape
        fs::write(song.join("audio/take-0003-t2.wav"), vec![0; 700]).unwrap(); // crashed
        fs::write(song.join("audio/take-0003-t2.wav.json"), b"{}").unwrap();
        fs::write(song.join("audio/take-0004-t2.wav"), vec![0; 200]).unwrap(); // recorded over
        fs::write(song.join("audio/take-0005-t2.wav"), vec![0; 400]).unwrap(); // on top
        fs::write(song.join("mixdown/mixdown-001.wav"), vec![0; 1000]).unwrap();
        fs::create_dir_all(root.join("not-a-song")).unwrap();

        // Another in an album, and one too deep to be a song here.
        for dir in ["album/inside", "album/deep/er"] {
            fs::create_dir_all(root.join(dir)).unwrap();
            fs::write(root.join(dir).join("session.json"), serde_json::to_vec(&Session::new(48_000)).unwrap()).unwrap();
        }
        let songs = list_songs(&root).unwrap();
        let mut names: Vec<_> = songs.iter().map(|s| (s.album.as_deref(), s.name.as_str())).collect();
        names.sort();
        assert_eq!(names, [(None, "demo"), (Some("album"), "inside")]);
        let songs: Vec<_> = songs.into_iter().filter(|s| s.album.is_none()).collect();
        let info = &songs[0];
        assert_eq!(info.name, "demo");
        assert_eq!(info.unused, vec![song.join("audio/take-0001-t1.wav"), song.join("audio/take-0004-t2.wav")]);
        assert_eq!(info.unused_bytes, 500);
        assert!(info.total_bytes >= 300 + 500 + 700 + 1000);
        assert_eq!(info.length_frames, 48_000);

        assert_eq!(purge(info, PurgeMethod::Delete).unwrap(), (2, 500));
        assert!(!song.join("audio/take-0001-t1.wav").exists());
        assert!(!song.join("audio/take-0004-t2.wav").exists());
        assert!(song.join("audio/take-0002-t1.wav").exists());
        let after = read_session(&song.join("session.json")).unwrap();
        assert!(!after.references("take-0004-t2.wav") && after.references("take-0005-t2.wav"));
        assert!(after.undone.is_empty(), "redo no longer points at the purged file");
        assert!(song_info(&song).unwrap().unused.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sizes_read_like_finder() {
        assert_eq!(format_size(999), "999 B");
        assert_eq!(format_size(1_500), "1.5 KB");
        assert_eq!(format_size(41_200_000), "41 MB");
        assert_eq!(format_size(2_340_000_000), "2.3 GB");
    }

    #[test]
    fn free_names_count_up() {
        let dir = std::env::temp_dir().join(format!("tape-names-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.wav"), b"").unwrap();
        assert_eq!(free_name(&dir, "a.wav"), dir.join("a 2.wav"));
        assert_eq!(free_name(&dir, "b.wav"), dir.join("b.wav"));
        let _ = fs::remove_dir_all(&dir);
    }
}
