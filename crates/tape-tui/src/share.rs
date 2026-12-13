//! Sharing a song as a listening link: the L–R mix as an MP3, uploaded to
//! the user's own share server (the web app in `web/`, deployed on Vercel),
//! which answers with a link and a password for the band.
//!
//! The server is set once with `tape --share-server <URL>` (the upload key is
//! asked for, not typed on the command line). Each song remembers its link in
//! `share.json` in its folder, so sharing it again replaces the mix behind the
//! same link and password. Uploads run on a thread of their own, never near
//! the audio thread.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Where songs are shared to: from the config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShareServer {
    pub url: String,
    pub key: String,
}

/// A song's link, kept in its folder as `share.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShareRecord {
    pub server: String,
    pub id: String,
    pub link: String,
    pub password: String,
}

const RECORD_FILE: &str = "share.json";

impl ShareRecord {
    pub fn load(song_dir: &Path) -> Option<Self> {
        serde_json::from_str(&std::fs::read_to_string(song_dir.join(RECORD_FILE)).ok()?).ok()
    }

    fn save(&self, song_dir: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(song_dir.join(RECORD_FILE), text).map_err(|e| format!("saving the link: {e}"))
    }
}

/// The server's address as typed: no trailing slash, https unless local.
pub fn normalize_url(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    let url = if url.contains("://") { url.to_string() } else { format!("https://{url}") };
    let local = url.starts_with("http://localhost") || url.starts_with("http://127.0.0.1");
    if !url.starts_with("https://") && !local {
        return Err("the share server must use https:// (http only for localhost)".into());
    }
    Ok(url)
}

/// An upload under way.
pub struct Upload {
    rx: Receiver<Result<ShareRecord, String>>,
}

impl Upload {
    /// Upload `mp3` for the song in `song_dir`, on a thread of its own.
    pub fn start(server: ShareServer, song_dir: PathBuf, mp3: PathBuf, title: String) -> Upload {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("tape-share".into())
            .spawn(move || {
                let _ = tx.send(upload(&server, &song_dir, &mp3, &title));
            })
            .expect("spawn share thread");
        Upload { rx }
    }

    /// The result, once it is there.
    pub fn poll(&self) -> Option<Result<ShareRecord, String>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the upload stopped".into())),
        }
    }
}

#[derive(Deserialize)]
struct Started {
    id: String,
    link: String,
    #[serde(rename = "putUrl")]
    put_url: String,
    password: Option<String>,
}

fn agent() -> ureq::Agent {
    // rustls with ring: `install_default` only fails when one is set already.
    // (ring lacks post-quantum key exchange, hence rustls's deprecation note;
    // it keeps the build small and simple, which matters more for uploading
    // a song mix.)
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(600)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn why(server: &str, e: ureq::Error) -> String {
    match e {
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed | ureq::Error::HostNotFound => {
            format!("can't reach {server}: is the Mac online?")
        }
        e => format!("{e}"),
    }
}

fn refused(status: u16, what: &str) -> String {
    match status {
        401 => "the share server refused the upload key: set it again with tape --share-server".into(),
        _ => format!("{what} failed (HTTP {status})"),
    }
}

fn upload(server: &ShareServer, song_dir: &Path, mp3: &Path, title: &str) -> Result<ShareRecord, String> {
    let agent = agent();
    let auth = format!("Bearer {}", server.key);
    let known = ShareRecord::load(song_dir).filter(|r| r.server == server.url);

    let start = |id: Option<&str>| -> Result<(u16, String), String> {
        let mut body = serde_json::json!({ "title": title });
        if let Some(id) = id {
            body["id"] = id.into();
        }
        let mut res = agent
            .post(format!("{}/api/upload", server.url))
            .header("Authorization", &auth)
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|e| why(&server.url, e))?;
        let status = res.status().as_u16();
        Ok((status, res.body_mut().read_to_string().map_err(|e| e.to_string())?))
    };
    // A song the server no longer has (deleted there) gets a new link.
    let (mut status, mut text) = start(known.as_ref().map(|r| r.id.as_str()))?;
    let mut known = known;
    if status == 404 && known.is_some() {
        known = None;
        (status, text) = start(None)?;
    }
    if status != 200 {
        return Err(refused(status, "starting the upload"));
    }
    let started: Started = serde_json::from_str(&text).map_err(|e| format!("odd answer from the server: {e}"))?;
    let password = match (started.password, &known) {
        (Some(p), _) => p,
        (None, Some(r)) => r.password.clone(),
        (None, None) => return Err("the server kept an old password Tape doesn't know".into()),
    };

    let bytes = std::fs::read(mp3).map_err(|e| format!("reading the MP3: {e}"))?;
    let res = agent
        .put(&started.put_url)
        .header("Content-Type", "audio/mpeg")
        .send(&bytes[..])
        .map_err(|e| why(&server.url, e))?;
    if !res.status().is_success() {
        return Err(refused(res.status().as_u16(), "uploading the MP3"));
    }

    let res = agent
        .post(format!("{}/api/songs/{}/ready", server.url, started.id))
        .header("Authorization", &auth)
        .send_empty()
        .map_err(|e| why(&server.url, e))?;
    if !res.status().is_success() {
        return Err(refused(res.status().as_u16(), "finishing the upload"));
    }

    let record = ShareRecord { server: server.url.clone(), id: started.id, link: started.link, password };
    record.save(song_dir)?;
    Ok(record)
}

/// Put `text` on the clipboard (macOS `pbcopy`); false if that didn't work.
pub fn copy_to_clipboard(text: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new("/usr/bin/pbcopy").stdin(Stdio::piped()).spawn() else { return false };
    let wrote = child.stdin.take().is_some_and(|mut s| s.write_all(text.as_bytes()).is_ok());
    child.wait().is_ok_and(|s| s.success()) && wrote
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_addresses() {
        assert_eq!(normalize_url("tape-share.vercel.app/").unwrap(), "https://tape-share.vercel.app");
        assert_eq!(normalize_url("http://localhost:3000").unwrap(), "http://localhost:3000");
        assert!(normalize_url("http://example.com").is_err(), "no plain http on the internet");
    }

    #[test]
    fn a_song_remembers_its_link() {
        let dir = std::env::temp_dir().join(format!("tape-share-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(ShareRecord::load(&dir), None);
        let r = ShareRecord {
            server: "https://s".into(),
            id: "i".into(),
            link: "https://s/s/i".into(),
            password: "p".into(),
        };
        r.save(&dir).unwrap();
        assert_eq!(ShareRecord::load(&dir), Some(r));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
