//! Per-machine settings: the songs folder, which devices to use and the
//! preferences from the settings page. Stored in
//! ~/Library/Application Support/Tape/config.json.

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
    pub prefs: crate::prefs::Prefs,
    /// The phone remote's secret, made the first time it starts.
    pub remote_token: Option<String>,
    /// Where songs are shared as listening links (`tape --share-server`).
    pub share: Option<crate::share::ShareServer>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            songs_dir: None,
            input: None,
            output: None,
            buffer: 128,
            latency_adjust_ms: 0.0,
            prefs: Default::default(),
            remote_token: None,
            share: None,
        }
    }
}

fn path() -> Option<PathBuf> {
    Some(home()?.join("Library/Application Support/Tape/config.json"))
}

impl Config {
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
    home().map(|h| h.join("Music/Tape")).unwrap_or_else(|| PathBuf::from("Tape"))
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
