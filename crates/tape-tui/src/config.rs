//! Per-machine settings: the songs folder, which devices to use and the
//! preferences from the settings page. Stored in
//! ~/Library/Application Support/Tejp/config.json.
//!
//! Tejp was called Tape until 0.7: `migrate_from_tape` moves its settings,
//! and its songs from the default folder, to the new names once.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Where songs live. None until the first-run question is answered.
    pub songs_dir: Option<PathBuf>,
    pub input: Option<String>,
    pub output: Option<String>,
    pub buffer: u32,
    pub latency_adjust_ms: f32,
    /// Record what the computer plays, as two more inputs (settings).
    pub computer_audio: bool,
    pub prefs: crate::prefs::Prefs,
    /// The phone remote's secret, made the first time it starts.
    pub remote_token: Option<String>,
    /// Where songs are shared as listening links (`tejp --share-server`).
    pub share: Option<crate::share::ShareServer>,
    /// The song opened last: opened again at start.
    pub last_song: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            songs_dir: None,
            input: None,
            output: None,
            buffer: 128,
            latency_adjust_ms: 0.0,
            computer_audio: false,
            prefs: Default::default(),
            remote_token: None,
            share: None,
            last_song: None,
        }
    }
}

const APP_DIR: &str = "Library/Application Support/Tejp";
const SONGS_DIR: &str = "Music/Tejp";
/// Where they were while the app was called Tape.
const OLD_APP_DIR: &str = "Library/Application Support/Tape";
const OLD_SONGS_DIR: &str = "Music/Tape";

fn path() -> Option<PathBuf> {
    Some(app_dir()?.join("config.json"))
}

/// Tejp's own folder for settings and such.
pub fn app_dir() -> Option<PathBuf> {
    // Tests stay out of the user's own settings.
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("tejp-test-settings-{}", std::process::id())));
    }
    Some(home()?.join(APP_DIR))
}

/// Tape became Tejp: moves the settings folder, then the songs folder if it
/// is the old default, to the new names, unless something is there already.
/// Folders are renamed in place (same disk), so nothing is copied. Returns
/// what moved, to tell the user.
pub fn migrate_from_tape() -> Vec<String> {
    let mut moved = Vec::new();
    let Some(home) = home() else { return moved };
    let (old_app, new_app) = (home.join(OLD_APP_DIR), home.join(APP_DIR));
    if old_app.is_dir() && !new_app.exists() && std::fs::rename(&old_app, &new_app).is_ok() {
        moved.push(format!("settings: {} → {}", tilde(&old_app), tilde(&new_app)));
    }
    let (old_songs, new_songs) = (home.join(OLD_SONGS_DIR), home.join(SONGS_DIR));
    let mut cfg = Config::load();
    let chosen_old = match &cfg.songs_dir {
        Some(dir) => expand_tilde(&dir.to_string_lossy()) == old_songs,
        None => true,
    };
    if chosen_old && old_songs.is_dir() && !new_songs.exists() && std::fs::rename(&old_songs, &new_songs).is_ok() {
        moved.push(format!("songs: {} → {}", tilde(&old_songs), tilde(&new_songs)));
        if cfg.songs_dir.is_some() {
            cfg.songs_dir = Some(new_songs);
            cfg.save();
        }
    }
    moved
}

impl Config {
    /// Offer `password` for the next song shared.
    pub fn remember_share_password(&mut self, password: &str) {
        if let Some(server) = self.share.as_mut()
            && server.last_password.as_deref() != Some(password)
        {
            server.last_password = Some(password.to_string());
            self.save();
        }
    }

    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Saves it readable by this user only: it holds the share server's
    /// upload key and the phone remote's token.
    pub fn save(&self) {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(json) = serde_json::to_string_pretty(self) else { return };
        let file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&p);
        if let Ok(mut file) = file {
            // `mode` only applies to new files: tighten one made earlier.
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
            let _ = file.write_all(json.as_bytes());
        }
    }
}

/// The folder suggested on first run.
pub fn default_songs_dir() -> PathBuf {
    home().map(|h| h.join(SONGS_DIR)).unwrap_or_else(|| PathBuf::from("Tejp"))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Expand a leading `~` to the home folder.
pub fn expand_tilde(text: &str) -> PathBuf {
    match (text.strip_prefix('~'), home()) {
        (Some(rest), Some(h)) if rest.is_empty() || rest.starts_with('/') => h.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(text),
    }
}

/// Show a path with the home folder as `~`.
pub fn tilde(path: &std::path::Path) -> String {
    match home().and_then(|h| path.strip_prefix(&h).ok().map(|r| r.to_path_buf())) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}
