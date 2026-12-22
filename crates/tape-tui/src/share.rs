//! Sharing a song as a listening link: the L–R mix as an MP3, uploaded to
//! the user's own share server (the web app in `web/`, deployed on Vercel),
//! which answers with a link and a password for the band, and the band
//! page's link: one page listing every song shared with that password.
//!
//! The server is set once with `tape --share-server <URL>` (the upload key is
//! asked for, not typed on the command line). Each song remembers its link in
//! `share.json` in its folder, so sharing it again replaces the mix behind the
//! same link, and the shared mix's fingerprint, so sharing an unchanged song
//! (same mix, same password) needs no mixing and no upload. The password is the user's own, asked for each time with the
//! song's password (or else the last one used) filled in, so a band can keep
//! one password for all its songs. Uploads run on a thread of their own,
//! never near the audio thread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::passwords;

/// Where songs are shared to: from the config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShareServer {
    pub url: String,
    pub key: String,
    /// The password last shared with, offered for the next song.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_password: Option<String>,
}

/// The shortest password (counting what matters: not spaces or dashes).
pub const PASSWORD_MIN: usize = 6;
pub const PASSWORD_MAX: usize = 128;

/// Why `password` won't do, if it won't. The server checks the same.
pub fn password_problem(password: &str) -> Option<String> {
    let n = password.chars().filter(|c| !c.is_whitespace() && *c != '-').count();
    if n < PASSWORD_MIN {
        Some(format!("at least {PASSWORD_MIN} characters, please (spaces and dashes don't count)"))
    } else if n > PASSWORD_MAX {
        Some(format!("at most {PASSWORD_MAX} characters"))
    } else {
        None
    }
}

/// A song's link, kept in its folder as `share.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShareRecord {
    pub server: String,
    pub id: String,
    pub link: String,
    /// Empty in the file: it is kept apart from the song (see `passwords`).
    /// Empty here too for a song shared from another Mac.
    #[serde(default)]
    pub password: String,
    /// The band page: every song shared with this password (servers since
    /// Tape 0.5 have one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub band: Option<String>,
    /// The shared mix's fingerprint (`Engine::mix_fingerprint`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mix: Option<String>,
    /// How many mixes of the song the server has, when last heard: 0 if the
    /// song is gone from it, None if it never said (older servers don't).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mixes: Option<u32>,
}

const RECORD_FILE: &str = "share.json";

impl ShareRecord {
    pub fn load(song_dir: &Path) -> Option<Self> {
        let mut record: Self = serde_json::from_str(&std::fs::read_to_string(song_dir.join(RECORD_FILE)).ok()?).ok()?;
        if record.password.is_empty() {
            record.password = passwords::get(&record.id).unwrap_or_default();
        } else {
            // From before 0.24, with its password in the song's folder: move it.
            let _ = record.save(song_dir);
        }
        Some(record)
    }

    /// The song's record if sharing now would change nothing: shared to
    /// `server` with `password`, still there, and the mix is still `mix`.
    pub fn unchanged(song_dir: &Path, server: &str, password: &str, mix: &str) -> Option<Self> {
        Self::load(song_dir).filter(|r| {
            r.server == server && r.password == password && r.mix.as_deref() == Some(mix) && r.mixes != Some(0)
        })
    }

    /// Forget the song's link (once the song is off the server).
    pub fn forget(song_dir: &Path) {
        let _ = std::fs::remove_file(song_dir.join(RECORD_FILE));
    }

    pub fn save(&self, song_dir: &Path) -> Result<(), String> {
        // The password stays with the song only if it can't be put away.
        let mut file = self.clone();
        if self.password.is_empty() || passwords::set(&self.id, &self.password) {
            file.password.clear();
        }
        let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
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
    /// Upload `mp3` (the mix with fingerprint `mix`) for the song in
    /// `song_dir` behind `password`, on a thread of its own.
    pub fn start(
        server: ShareServer,
        song_dir: PathBuf,
        mp3: PathBuf,
        title: String,
        password: String,
        mix: Option<String>,
    ) -> Upload {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("tape-share".into())
            .spawn(move || {
                let _ = tx.send(upload(&server, &song_dir, &mp3, &title, &password, mix));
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
    #[serde(default)]
    band: Option<String>,
    #[serde(rename = "putUrl")]
    put_url: String,
}

pub(crate) fn agent() -> ureq::Agent {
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

/// Why the server said no: its own words (a size limit, a full bucket, a
/// password it won't take) where it gave them.
fn refused(status: u16, text: &str, what: &str) -> String {
    let reason =
        serde_json::from_str::<serde_json::Value>(text).ok().and_then(|v| v.get("error")?.as_str().map(String::from));
    match (status, reason) {
        (401, _) => "the share server refused the upload key: set it again with tejp --share-server".into(),
        (400 | 409 | 413 | 507, Some(reason)) => reason,
        _ => format!("{what} failed (HTTP {status})"),
    }
}

fn upload(
    server: &ShareServer,
    song_dir: &Path,
    mp3: &Path,
    title: &str,
    password: &str,
    mix: Option<String>,
) -> Result<ShareRecord, String> {
    let agent = agent();
    let auth = format!("Bearer {}", server.key);
    let known = ShareRecord::load(song_dir).filter(|r| r.server == server.url);
    let bytes = std::fs::read(mp3).map_err(|e| format!("reading the MP3: {e}"))?;
    // The waveform and length measured while mixing, for the listening page
    // (left out if missing: the page does without).
    let wave: Option<serde_json::Value> =
        std::fs::read_to_string(tape_engine::wave_path(mp3)).ok().and_then(|t| serde_json::from_str(&t).ok());

    let start = |id: Option<&str>| -> Result<(u16, String), String> {
        let mut body = serde_json::json!({ "title": title, "password": password, "size": bytes.len() });
        if let Some(id) = id {
            body["id"] = id.into();
        }
        if let Some(wave) = &wave {
            body["seconds"] = wave["seconds"].clone();
            body["peaks"] = wave["peaks"].clone();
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
    if status == 404 && known.is_some() {
        (status, text) = start(None)?;
    }
    if status != 200 {
        return Err(refused(status, &text, "starting the upload"));
    }
    let started: Started = serde_json::from_str(&text).map_err(|e| format!("odd answer from the server: {e}"))?;

    // The link is signed for exactly this type and length.
    let res = agent
        .put(&started.put_url)
        .header("Content-Type", "audio/mpeg")
        .send(&bytes[..])
        .map_err(|e| why(&server.url, e))?;
    if !res.status().is_success() {
        return Err(refused(res.status().as_u16(), "", "uploading the MP3"));
    }

    let mut res = agent
        .post(format!("{}/api/songs/{}/ready", server.url, started.id))
        .header("Authorization", &auth)
        .send_empty()
        .map_err(|e| why(&server.url, e))?;
    let text = res.body_mut().read_to_string().unwrap_or_default();
    if !res.status().is_success() {
        return Err(refused(res.status().as_u16(), &text, "finishing the upload"));
    }
    let mixes = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v.get("mixes")?.as_u64());

    let record = ShareRecord {
        server: server.url.clone(),
        id: started.id,
        link: started.link,
        password: password.to_string(),
        band: started.band,
        mix,
        mixes: mixes.map(|n| n as u32),
    };
    record.save(song_dir)?;
    Ok(record)
}

/// How many mixes `server` has of each of these songs: 0 for one it doesn't
/// have. None if it can't be asked, or is too old to say.
pub fn mix_counts(server: &ShareServer, ids: &[String]) -> Option<HashMap<String, u32>> {
    #[derive(Deserialize)]
    struct Counts {
        mixes: HashMap<String, u32>,
    }
    let agent = agent();
    let mut all = HashMap::new();
    // The server counts at most this many at a time.
    for ids in ids.chunks(200) {
        let mut res = agent
            .post(format!("{}/api/mixes", server.url))
            .header("Authorization", format!("Bearer {}", server.key))
            .header("Content-Type", "application/json")
            .send(serde_json::json!({ "ids": ids }).to_string())
            .ok()?;
        if !res.status().is_success() {
            return None;
        }
        all.extend(serde_json::from_str::<Counts>(&res.body_mut().read_to_string().ok()?).ok()?.mixes);
    }
    Some(all)
}

/// Take a shared song off `server`: its link stops working, every mix of it
/// goes, and it leaves its band page. A song the server no longer has counts
/// as gone. Only for a song shared to this server (its upload key is the key).
pub fn unshare(server: &ShareServer, record: &ShareRecord) -> Result<(), String> {
    if record.server != server.url {
        return Err(format!("it was shared to {}, not this share server: delete it there", record.server));
    }
    let mut res = agent()
        .post(format!("{}/api/songs/{}/delete", server.url, record.id))
        .header("Authorization", format!("Bearer {}", server.key))
        .send_empty()
        .map_err(|e| why(&server.url, e))?;
    match res.status().as_u16() {
        200 | 404 => {
            passwords::forget(&record.id);
            Ok(())
        }
        status => {
            let text = res.body_mut().read_to_string().unwrap_or_default();
            Err(refused(status, &text, "deleting the song"))
        }
    }
}

/// A delete under way, on a thread of its own (as uploads are).
pub struct Removal {
    rx: Receiver<Result<(), String>>,
}

impl Removal {
    /// Take the song in `song_dir` off `server`, then forget its link.
    pub fn start(server: ShareServer, song_dir: PathBuf, record: ShareRecord) -> Removal {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("tape-unshare".into())
            .spawn(move || {
                let done = unshare(&server, &record);
                if done.is_ok() {
                    ShareRecord::forget(&song_dir);
                }
                let _ = tx.send(done);
            })
            .expect("spawn unshare thread");
        Removal { rx }
    }

    pub fn poll(&self) -> Option<Result<(), String>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the delete stopped".into())),
        }
    }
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
    fn passwords_need_six_characters_that_count() {
        assert!(password_problem("ab cd-e").is_some());
        assert_eq!(password_problem("garage band"), None);
        assert_eq!(password_problem("räksmörgås"), None);
        assert!(password_problem(&"x".repeat(PASSWORD_MAX + 1)).is_some());
    }

    #[test]
    fn passwords_are_kept_out_of_the_song_folder() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("tape-share-password-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(RECORD_FILE);
        // As Tejp saved it before: the password moves out when it is read.
        std::fs::write(&file, r#"{"server":"https://s","id":"old-song","link":"l","password":"garage band"}"#).unwrap();
        assert_eq!(ShareRecord::load(&dir).unwrap().password, "garage band");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("garage") && text.contains(r#""password": """#), "older Tejps still read it: {text}");
        assert_eq!(ShareRecord::load(&dir).unwrap().password, "garage band", "and it is still known");
        let kept = crate::config::app_dir().unwrap().join("passwords.json");
        assert_eq!(std::fs::metadata(kept).unwrap().permissions().mode() & 0o777, 0o600, "for this user only");
        // On another Mac: the link, without its password.
        passwords::forget("old-song");
        assert_eq!(ShareRecord::load(&dir).unwrap().password, "");
        std::fs::remove_dir_all(&dir).unwrap();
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
            band: Some("https://s/b/b".into()),
            mix: Some("0123456789abcdef".into()),
            mixes: None,
        };
        ShareRecord { mixes: Some(0), ..r.clone() }.save(&dir).unwrap();
        assert_eq!(ShareRecord::unchanged(&dir, "https://s", "p", "0123456789abcdef"), None, "gone from the server");
        r.save(&dir).unwrap();
        assert_eq!(ShareRecord::load(&dir), Some(r.clone()));
        assert_eq!(ShareRecord::unchanged(&dir, "https://s", "p", "0123456789abcdef"), Some(r));
        assert_eq!(ShareRecord::unchanged(&dir, "https://s", "p", "fedcba9876543210"), None, "a new mix");
        assert_eq!(ShareRecord::unchanged(&dir, "https://s", "other", "0123456789abcdef"), None, "a new password");
        assert_eq!(ShareRecord::unchanged(&dir, "https://t", "p", "0123456789abcdef"), None, "another server");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
