//! Tejp's icon on song folders and the songs folder, as Finder shows them.
//!
//! macOS keeps a folder's custom icon in a hidden `Icon\r` file inside it,
//! which moves with the folder when it is renamed. Setting it goes through
//! AppKit (`NSWorkspace setIcon:forFile:options:`) by way of osascript, as the
//! file window does: JavaScript for Automation is there from OS X 10.10.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// The icon, made from `assets/icon.svg` by `scripts/make-icon.sh`.
const ICNS: &[u8] = include_bytes!("../../../assets/tejp.icns");

/// Folders already handled while Tejp runs, so each costs one check at most.
static DONE: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Whether Finder already shows a custom icon for `dir`.
pub fn has_icon(dir: &Path) -> bool {
    dir.join("Icon\r").exists()
}

/// Give `dir` Tejp's icon unless it has a custom icon already. Returns at
/// once: the work, when there is any, runs on its own thread and failures
/// are ignored (an icon is a nicety, never worth an error).
pub fn mark(dir: &Path) {
    if !dir.is_dir() || has_icon(dir) {
        return;
    }
    {
        let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        if !done.get_or_insert_with(HashSet::new).insert(dir.to_path_buf()) {
            return;
        }
    }
    let dir = dir.to_path_buf();
    let _ = std::thread::Builder::new().name("folder icon".into()).spawn(move || {
        let _ = set_icon(&dir);
    });
}

fn set_icon(dir: &Path) -> Result<(), String> {
    // AppKit reads the icon from a file: one per version of it.
    let icns = std::env::temp_dir().join(format!("tejp-icon-{}.icns", ICNS.len()));
    if std::fs::metadata(&icns).map(|m| m.len() as usize).ok() != Some(ICNS.len()) {
        std::fs::write(&icns, ICNS).map_err(|e| e.to_string())?;
    }
    let script = r#"ObjC.import('AppKit');
function run(argv) {
    const image = $.NSImage.alloc.initWithContentsOfFile(argv[0]);
    return $.NSWorkspace.sharedWorkspace.setIconForFileOptions(image, argv[1], 0) ? 'ok' : 'failed';
}"#;
    let out = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", script])
        .arg(&icns)
        .arg(dir)
        .output()
        .map_err(|e| e.to_string())?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "ok" => Ok(()),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_is_a_mac_icon_file() {
        assert_eq!(&ICNS[..4], b"icns");
        assert_eq!(u32::from_be_bytes(ICNS[4..8].try_into().unwrap()) as usize, ICNS.len());
    }

    #[test]
    fn a_folder_gets_the_icon() {
        let dir = std::env::temp_dir().join(format!("tejp-icon-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!has_icon(&dir));
        set_icon(&dir).unwrap();
        assert!(has_icon(&dir), "Finder's Icon\\r file");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
