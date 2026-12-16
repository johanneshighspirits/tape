//! Keeping Tejp up to date from its GitHub releases.
//!
//! `tejp upgrade` downloads the latest release, checks it against its
//! published SHA-256, makes sure it runs, and swaps it in for the running
//! binary in one rename, so a failed download never leaves half a Tejp.
//!
//! Once a day, in the background, Tejp also asks which release is the latest
//! (the answer kept in `update.json` beside the config), and the song list
//! mentions a newer one. Offline, nothing happens: it asks again next time.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const REPO: &str = "johanneshighspirits/tape";
const ASSET: &str = "tejp-macos.tar.gz";
const CHECK_EVERY: Duration = Duration::from_secs(24 * 3600);

/// This build's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// "v0.15.0" or "0.15.0" as numbers, to compare.
fn version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok());
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// Whether `latest` is a newer version than `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!((version(latest), version(current)), (Some(l), Some(c)) if l > c)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: String,
}

fn latest_release(agent: &ureq::Agent) -> Result<Release, String> {
    let mut res = agent
        .get(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .header("User-Agent", "tejp")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("can't reach GitHub: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("GitHub answered HTTP {}", res.status().as_u16()));
    }
    let text = res.body_mut().read_to_string().map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| format!("odd answer from GitHub: {e}"))
}

fn download(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut res = agent.get(url).header("User-Agent", "tejp").call().map_err(|e| format!("downloading: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("downloading {url}: HTTP {}", res.status().as_u16()));
    }
    res.body_mut().with_config().limit(200 * 1024 * 1024).read_to_vec().map_err(|e| format!("downloading: {e}"))
}

/// The parts of the release notes for versions after `current`, newest first.
fn notes_since(body: &str, current: &str) -> String {
    const HEAD: &str = "## What's new in ";
    let mut out = Vec::new();
    for section in body.split(HEAD).skip(1) {
        let v = section.split_whitespace().next().unwrap_or("");
        if !is_newer(v, current) {
            break;
        }
        out.push(format!("{HEAD}{}", section.trim_end()));
    }
    out.join("\n\n")
}

/// `tejp upgrade`: install the latest release over the running binary.
pub fn run() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("can't find tejp itself: {e}"))?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    if exe.components().any(|c| c.as_os_str() == "target") {
        return Err(format!("{} is a development build: update it with git pull and make install", exe.display()));
    }
    let agent = crate::share::agent();
    let release = latest_release(&agent)?;
    let latest = release.tag_name.trim_start_matches('v').to_string();
    remember(&latest);
    if !is_newer(&latest, CURRENT) {
        println!("tejp {CURRENT} is the latest.");
        return Ok(());
    }
    let dir = exe.parent().ok_or("tejp is in an odd place")?;
    writable(dir)?;
    println!("tejp {CURRENT} → {latest}");

    let base = format!("https://github.com/{REPO}/releases/download/{}", release.tag_name);
    print!("Downloading… ");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let archive = download(&agent, &format!("{base}/{ASSET}"))?;
    let sums = String::from_utf8_lossy(&download(&agent, &format!("{base}/{ASSET}.sha256"))?).into_owned();
    println!("{:.1} MB", archive.len() as f64 / 1e6);

    let work = std::env::temp_dir().join(format!("tejp-upgrade-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let result = install(&work, &archive, &sums, &latest, &exe);
    let _ = std::fs::remove_dir_all(&work);
    result?;

    println!("Installed {} ({latest})", exe.display());
    let notes = notes_since(&release.body, CURRENT);
    if !notes.is_empty() {
        println!("\n{notes}");
    }
    Ok(())
}

/// Check, unpack and try the download in `work`, then swap it in for `exe`.
fn install(work: &Path, archive: &[u8], sums: &str, latest: &str, exe: &Path) -> Result<(), String> {
    let tar = work.join(ASSET);
    std::fs::write(&tar, archive).map_err(|e| e.to_string())?;
    let want = sums.split_whitespace().next().unwrap_or("").to_lowercase();
    let got = sha256(&tar)?;
    if want.len() != 64 || got != want {
        return Err("the download doesn't match its checksum: nothing was changed".into());
    }
    let out = Command::new("/usr/bin/tar")
        .args(["-xzf", ASSET, "tejp"])
        .current_dir(work)
        .output()
        .map_err(|e| format!("unpacking: {e}"))?;
    if !out.status.success() {
        return Err(format!("unpacking: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let new = work.join("tejp");
    // It must run here and be what it says.
    let says = Command::new(&new).arg("--version").output().map_err(|e| format!("the new tejp won't run: {e}"))?;
    let says = String::from_utf8_lossy(&says.stdout);
    if !says.contains(latest) {
        return Err(format!("the new tejp says {:?}, not {latest}: nothing was changed", says.trim()));
    }
    // Next to the old one first (same disk), then one rename: the old file
    // stays whole until the new one takes its name.
    let dir = exe.parent().ok_or("tejp is in an odd place")?;
    let staged = dir.join(format!(".tejp-{latest}-{}", std::process::id()));
    std::fs::copy(&new, &staged).map_err(|e| format!("copying into {}: {e}", dir.display()))?;
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755));
    std::fs::rename(&staged, exe).map_err(|e| {
        let _ = std::fs::remove_file(&staged);
        format!("replacing {}: {e}", exe.display())
    })
}

fn sha256(path: &Path) -> Result<String, String> {
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()
        .map_err(|e| format!("checking the download: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap_or("").to_lowercase())
}

/// Whether tejp can write its new self into `dir`; if not, how to.
fn writable(dir: &Path) -> Result<(), String> {
    let probe = dir.join(format!(".tejp-probe-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(format!("{} needs an administrator to change: run  sudo tejp upgrade", dir.display()))
        }
        Err(e) => Err(format!("can't write to {}: {e}", dir.display())),
    }
}

// ---------------------------------------------------------------------------
// The daily check

#[derive(Serialize, Deserialize)]
struct Checked {
    /// When GitHub was last asked (seconds since 1970).
    at: u64,
    latest: String,
}

/// The latest release as last heard, once known.
static LATEST: Mutex<Option<String>> = Mutex::new(None);

fn checked_path() -> Option<PathBuf> {
    Some(crate::config::app_dir()?.join("update.json"))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn remember(latest: &str) {
    *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(latest.to_string());
    // Not under sudo: the file would end up the administrator's.
    if std::env::var_os("SUDO_USER").is_some() {
        return;
    }
    if let Some(path) = checked_path() {
        let text = serde_json::to_string(&Checked { at: now_secs(), latest: latest.into() }).unwrap_or_default();
        let _ = std::fs::write(path, text);
    }
}

/// Start the daily check on a thread of its own: what was heard last is
/// known at once; GitHub is asked again when that is a day old.
pub fn check_daily() {
    let known: Option<Checked> =
        checked_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok());
    if let Some(k) = &known {
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(k.latest.clone());
    }
    if known.is_some_and(|k| now_secs().saturating_sub(k.at) < CHECK_EVERY.as_secs()) {
        return;
    }
    let _ = std::thread::Builder::new().name("tejp-update-check".into()).spawn(|| {
        if let Ok(release) = latest_release(&crate::share::agent()) {
            remember(release.tag_name.trim_start_matches('v'));
        }
    });
}

/// A newer release than this one, if the daily check found one.
pub fn available() -> Option<String> {
    let latest = LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    is_newer(&latest, CURRENT).then_some(latest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(is_newer("v0.16.0", "0.15.0"));
        assert!(is_newer("0.15.10", "0.15.9"), "10 is more than 9");
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("v0.15.0", "0.15.0"));
        assert!(!is_newer("0.14.2", "0.15.0"));
        assert!(!is_newer("nonsense", "0.15.0"));
        assert!(!is_newer("0.16", "0.15.0"));
    }

    #[test]
    fn notes_cover_what_is_new_since_this_version() {
        let body =
            "## What's new in 0.17.0\n\n- C\n\n## What's new in 0.16.0\n\n- B\n\n## What's new in 0.15.0\n\n- A\n";
        assert_eq!(notes_since(body, "0.15.0"), "## What's new in 0.17.0\n\n- C\n\n## What's new in 0.16.0\n\n- B");
        assert_eq!(notes_since(body, "0.17.0"), "");
    }
}
