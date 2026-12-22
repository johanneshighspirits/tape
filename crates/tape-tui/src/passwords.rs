//! The shared songs' passwords, by the songs' ids on the share server: one
//! file in Tejp's own folder that only this user can read. They are kept out
//! of the song folders, which get copied, zipped and sent around.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// One reader or writer at a time: uploads finish on threads of their own.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn path() -> Option<PathBuf> {
    Some(crate::config::app_dir()?.join("passwords.json"))
}

fn read() -> BTreeMap<String, String> {
    path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Replaces the file in one go, so a crash can't leave half of it.
fn write(all: &BTreeMap<String, String>) -> Option<()> {
    let path = path()?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let tmp = path.with_extension("tmp");
    // A new file each time: `mode` only applies to those.
    let _ = std::fs::remove_file(&tmp);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).ok()?;
    file.write_all(serde_json::to_string_pretty(all).ok()?.as_bytes()).ok()?;
    std::fs::rename(&tmp, &path).ok()
}

pub fn get(id: &str) -> Option<String> {
    let _lock = lock();
    read().remove(id)
}

/// True once the password is safely in the file.
pub fn set(id: &str, password: &str) -> bool {
    let _lock = lock();
    let mut all = read();
    if all.get(id).is_some_and(|p| p == password) {
        return true;
    }
    all.insert(id.to_string(), password.to_string());
    write(&all).is_some()
}

pub fn forget(id: &str) {
    let _lock = lock();
    let mut all = read();
    if all.remove(id).is_some() {
        let _ = write(&all);
    }
}
