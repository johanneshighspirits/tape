//! Albums: folders in the songs folder that hold songs, one level deep. A
//! song's name is its path from the songs folder, "revolver/taxman", so naming
//! a song puts it in an album, takes it out, or makes a new one. An album is
//! nothing but its folder: it is there while it has songs.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::library::is_song;

/// The songs folder `dir` belongs to: `songs_dir` for a song in it or in one
/// of its albums, else (a song opened by its path) the folder it is in.
pub fn root_of(dir: &Path, songs_dir: &Path) -> PathBuf {
    let depth = dir.strip_prefix(songs_dir).map(|p| p.components().count()).unwrap_or(0);
    if (1..=2).contains(&depth) { songs_dir.into() } else { dir.parent().unwrap_or(dir).into() }
}

/// The album the song in `dir` is in, if any.
pub fn album_of(root: &Path, dir: &Path) -> Option<String> {
    let parent = dir.parent().filter(|p| p.parent() == Some(root))?;
    parent.file_name().map(|n| n.to_string_lossy().into_owned())
}

/// A song's whole name: "revolver/taxman", or "taxman" outside albums.
pub fn full_name(root: &Path, dir: &Path) -> String {
    let song = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match album_of(root, dir) {
        Some(album) => format!("{album}/{song}"),
        None => song,
    }
}

/// The albums in `root` by name: its folders with at least one song in them.
pub fn albums(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = subfolders(root)
        .into_iter()
        .filter(|d| is_album(d))
        .filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Whether `dir` holds songs (and isn't one).
pub fn is_album(dir: &Path) -> bool {
    !is_song(dir) && subfolders(dir).iter().any(|s| is_song(s))
}

/// The folders directly in `dir`, hidden ones left out.
pub(crate) fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// Complete the album in a name being typed, as a shell does with tab: "rev"
/// to "revolver/", or as far as the albums that fit agree. None when nothing
/// is added.
pub fn complete(typed: &str, albums: &[String]) -> Option<String> {
    let typed = typed.trim_start();
    if typed.is_empty() || typed.contains('/') {
        return None;
    }
    let lower = typed.to_lowercase();
    let mut fit = albums.iter().filter(|a| a.to_lowercase().starts_with(&lower));
    let first = fit.next()?;
    let mut shared: Vec<char> = first.chars().collect();
    let mut only = true;
    for other in fit {
        only = false;
        let same = shared.iter().zip(other.chars()).take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase())).count();
        shared.truncate(same);
    }
    let mut out: String = shared.into_iter().collect();
    if only {
        out.push('/');
    }
    (out != typed && out.chars().count() >= typed.chars().count()).then_some(out)
}

fn check(name: &str, what: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err(format!("Type a name for the {what}"));
    }
    if name.contains(['/', ':']) || name.starts_with('.') {
        return Err(format!("The {what}'s name can't contain / or : or start with a dot"));
    }
    Ok(())
}

/// Two names the Mac's disks take for the same.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The folder for a song called `typed` ("song" or "album/song") in `root`,
/// which need not exist. "album/" alone stands for the song's name now,
/// `current`, in that album (as `mv` does).
fn song_path(root: &Path, typed: &str, current: Option<&str>) -> Result<PathBuf, String> {
    let parts: Vec<&str> = typed.split('/').map(str::trim).collect();
    match parts[..] {
        [song] => {
            check(song, "song")?;
            Ok(root.join(song))
        }
        [album, song] => {
            let song = if song.is_empty() { current.unwrap_or_default() } else { song };
            check(album, "album")?;
            check(song, "song")?;
            // An album already there keeps its capitals.
            let album = subfolders(root)
                .iter()
                .filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
                .find(|n| same_name(n, album))
                .unwrap_or_else(|| album.to_string());
            let dir = root.join(&album);
            if is_song(&dir) {
                return Err(format!("{album} is a song, so it can't be an album too"));
            }
            if dir.exists() && !dir.is_dir() {
                return Err(format!("There is already a file called {album}"));
            }
            Ok(dir.join(song))
        }
        _ => Err("An album can't be in another album: type album/song".into()),
    }
}

fn taken(root: &Path, dir: &Path) -> String {
    let name = full_name(root, dir);
    if dir.parent() == Some(root) && dir.is_dir() && !is_song(dir) && albums(root).contains(&name) {
        return format!("There is already an album called {name}: type {name}/ and the song's name to put it there");
    }
    format!("There is already a {name}")
}

/// Check a new song's name ("song" or "album/song") and return its folder.
pub fn new_song_dir(root: &Path, name: &str) -> Result<PathBuf, String> {
    let dir = song_path(root, name, None)?;
    if dir.exists() { Err(taken(root, &dir)) } else { Ok(dir) }
}

/// Check a new name for the song in `dir` and return its new folder, or None
/// if that is where it is. Only the case may change too ("sun rise" to "Sun
/// Rise"), though the Mac sees those as the same folder.
pub fn renamed_song_dir(root: &Path, dir: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let old = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let new = song_path(root, name, Some(&old))?;
    if new == dir {
        return Ok(None);
    }
    let file_name = new.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let only_case = new.parent() == dir.parent() && same_name(&file_name, &old);
    if new.exists() && !only_case {
        return Err(taken(root, &new));
    }
    Ok(Some(new))
}

/// Move the song in `dir` to `new` (from [`renamed_song_dir`]), making its
/// album when needed and removing the one it left if it was the last song.
pub fn move_song(root: &Path, dir: &Path, new: &Path) -> io::Result<()> {
    let album = new.parent().unwrap_or(root);
    fs::create_dir_all(album)?;
    let moved = fs::rename(dir, new);
    // The album it left, or on failure the one just made.
    remove_if_empty(root, if moved.is_ok() { dir.parent() } else { Some(album) });
    moved
}

/// Remove an album's folder if nothing is in it (Finder's own notes don't
/// count). Never the songs folder, and never a folder with anything else.
pub fn remove_if_empty(root: &Path, album: Option<&Path>) {
    let Some(album) = album.filter(|a| a.parent() == Some(root)) else { return };
    let Ok(entries) = fs::read_dir(album) else { return };
    let names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
    if names.iter().all(|n| n == ".DS_Store") {
        if !names.is_empty() {
            let _ = fs::remove_file(album.join(".DS_Store"));
        }
        // Only ever removes an empty folder.
        let _ = fs::remove_dir(album);
    }
}

/// Rename an album; its new name, or None if unchanged.
pub fn rename_album(root: &Path, old: &str, typed: &str) -> Result<Option<String>, String> {
    let name = typed.trim().trim_end_matches('/').trim_end();
    check(name, "album")?;
    if name == old {
        return Ok(None);
    }
    let new = root.join(name);
    if new.exists() && !same_name(name, old) {
        return Err(format!("There is already a {name}"));
    }
    fs::rename(root.join(old), &new).map_err(|e| format!("Couldn't rename the album: {e}"))?;
    Ok(Some(name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("tape-album-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn song(dir: &Path) {
        fs::create_dir_all(dir.join("audio")).unwrap();
        fs::write(dir.join("session.json"), "{}").unwrap();
    }

    /// Rename as the app does: check, then move.
    fn rename(root: &Path, dir: &Path, name: &str) -> Result<PathBuf, String> {
        let new = renamed_song_dir(root, dir, name)?.ok_or("unchanged")?;
        move_song(root, dir, &new).map_err(|e| e.to_string())?;
        Ok(new)
    }

    #[test]
    fn a_name_with_a_slash_makes_an_album() {
        let root = folder("make");
        song(&root.join("Untitled"));
        let taxman = rename(&root, &root.join("Untitled"), "revolver/taxman").unwrap();
        assert_eq!(taxman, root.join("revolver/taxman"));
        assert!(is_song(&taxman) && !root.join("Untitled").exists());
        assert_eq!(albums(&root), ["revolver"]);
        assert_eq!(full_name(&root, &taxman), "revolver/taxman");

        // The album there is found whatever the capitals; "album/" keeps the song's name.
        song(&root.join("love you to"));
        let love = rename(&root, &root.join("love you to"), "Revolver/").unwrap();
        assert_eq!(love, root.join("revolver/love you to"));

        // Out again; the album goes with its last song, Finder's notes or not.
        rename(&root, &love, "love you to").unwrap();
        assert!(root.join("revolver").exists());
        fs::write(root.join("revolver/.DS_Store"), "x").unwrap();
        rename(&root, &taxman, "help/taxman").unwrap();
        assert!(!root.join("revolver").exists());
        assert_eq!(albums(&root), ["help"]);

        // Anything else in the folder keeps it.
        fs::write(root.join("help/cover.jpg"), "x").unwrap();
        rename(&root, &root.join("help/taxman"), "taxman").unwrap();
        assert!(root.join("help/cover.jpg").exists());
        assert!(albums(&root).is_empty(), "no songs, no album");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn names_that_wont_do_say_why() {
        let root = folder("check");
        song(&root.join("havet"));
        song(&root.join("revolver/taxman"));
        let err = |name: &str| new_song_dir(&root, name).unwrap_err();
        assert!(err("a/b/c").contains("can't be in another album"));
        assert!(err("havet/x").contains("is a song"));
        assert!(err("revolver").contains("already an album"));
        assert!(err("revolver/taxman").contains("already a revolver/taxman"));
        assert!(err("revolver/").contains("Type a name for the song"));
        assert!(err("/x").contains("Type a name for the album"));
        for bad in ["../x", "a/../b", "a/.b", "a:b", "  "] {
            assert!(new_song_dir(&root, bad).is_err(), "{bad}");
        }
        assert_eq!(new_song_dir(&root, " new / song ").unwrap(), root.join("new/song"));
        assert!(!root.join("new").exists(), "checking makes nothing");
        let taxman = root.join("revolver/taxman");
        assert_eq!(renamed_song_dir(&root, &taxman, "revolver/taxman").unwrap(), None);
        assert_eq!(renamed_song_dir(&root, &taxman, "revolver/Taxman").unwrap(), Some(root.join("revolver/Taxman")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn albums_are_renamed() {
        let root = folder("rename");
        song(&root.join("revolver/taxman"));
        song(&root.join("havet"));
        assert_eq!(rename_album(&root, "revolver", "revolver/").unwrap(), None);
        assert!(rename_album(&root, "revolver", "havet").unwrap_err().contains("already"));
        assert!(rename_album(&root, "revolver", "a/b").is_err());
        assert_eq!(rename_album(&root, "revolver", "Revolver").unwrap().as_deref(), Some("Revolver"));
        assert_eq!(rename_album(&root, "Revolver", "help").unwrap().as_deref(), Some("help"));
        assert!(is_song(&root.join("help/taxman")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn tab_completes_album_names() {
        let albums = ["Demos 2025", "Demos 2026", "revolver"].map(String::from);
        assert_eq!(complete("rev", &albums).as_deref(), Some("revolver/"));
        assert_eq!(complete("REV", &albums).as_deref(), Some("revolver/"));
        assert_eq!(complete("revolver", &albums).as_deref(), Some("revolver/"));
        assert_eq!(complete("de", &albums).as_deref(), Some("Demos 202"));
        assert_eq!(complete("Demos 202", &albums), None);
        assert_eq!(complete("x", &albums), None);
        assert_eq!(complete("", &albums), None);
        assert_eq!(complete("revolver/ta", &albums), None);
    }

    #[test]
    fn songs_opened_by_path_have_their_own_folder_as_root() {
        let songs = Path::new("/songs");
        assert_eq!(root_of(Path::new("/songs/a"), songs), songs);
        assert_eq!(root_of(Path::new("/songs/a/b"), songs), songs);
        assert_eq!(root_of(Path::new("/other/x/b"), songs), Path::new("/other/x"));
        assert_eq!(album_of(songs, Path::new("/songs/a")), None);
        assert_eq!(album_of(songs, Path::new("/songs/a/b")).as_deref(), Some("a"));
    }
}
