//! Sharing from the song list (s on a song): the same panel as e s in the
//! open song, but the mix is made from the song's folder, so no audio device
//! is needed. And how many mixes each shared song has on the server.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use tape_engine::ShareMix;

use crate::app::{ShareKey, ShareView, Shared};
use crate::config::Config;
use crate::share::{Removal, ShareRecord, ShareServer, Upload, mix_counts};

/// The share panel for one song of the list. It has the keys until it closes.
pub struct SongShare {
    dir: PathBuf,
    /// The song's folder name: the title it is shared under.
    title: String,
    /// None once closed.
    pub view: Option<ShareView>,
    password: String,
    mix: Option<ShareMix>,
    upload: Option<Upload>,
    removal: Option<Removal>,
}

impl SongShare {
    pub fn new(dir: PathBuf, title: String, server: &ShareServer) -> Self {
        let mut view = ShareView::open(&dir, &server.url, server.last_password.as_deref().unwrap_or_default());
        // Has it changed since it was shared? (Nothing left to mix: no new one.)
        if matches!(view, ShareView::Done { .. })
            && let Ok(mix) = ShareMix::new(&dir)
        {
            view.compare(mix.fingerprint());
        }
        SongShare { dir, title, view: Some(view), password: String::new(), mix: None, upload: None, removal: None }
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// The server is being talked to: the panel stays until it answers.
    pub fn busy(&self) -> bool {
        self.upload.is_some() || self.removal.is_some()
    }

    pub fn progress(&self) -> Option<f32> {
        self.mix.as_ref()?.progress()
    }

    pub fn key(&mut self, key: KeyEvent, server: &ShareServer) {
        if self.busy() {
            return;
        }
        // s after a failure or a delete: from the start again.
        let over = matches!(self.view, Some(ShareView::Failed(_) | ShareView::DeleteFailed(_) | ShareView::Deleted));
        if over && key.code == KeyCode::Char('s') {
            *self = SongShare::new(self.dir.clone(), self.title.clone(), server);
            return;
        }
        match ShareView::key(&mut self.view, key) {
            ShareKey::Share(password) => {
                self.password = password;
                match ShareMix::new(&self.dir) {
                    Err(e) => self.view = Some(ShareView::Failed(e)),
                    Ok(mut mix) => {
                        // Shared before, and nothing changed: the links at once.
                        match ShareRecord::unchanged(&self.dir, &server.url, &self.password, mix.fingerprint()) {
                            Some(r) => self.view = Some(ShareView::shared(r, Shared::UpToDate)),
                            None => {
                                mix.start();
                                self.mix = Some(mix);
                            }
                        }
                    }
                }
            }
            ShareKey::Unshare => match ShareRecord::load(&self.dir) {
                Some(record) => self.removal = Some(Removal::start(server.clone(), self.dir.clone(), record)),
                None => self.view = Some(ShareView::DeleteFailed("this song isn't shared".into())),
            },
            ShareKey::Kept | ShareKey::Used | ShareKey::Ignored => {}
        }
        // Closed while mixing: stop that.
        if self.view.is_none() {
            self.mix = None;
        }
    }

    /// See to the mix, the upload and the delete. True when the song's link
    /// changed: it was shared, or taken off the server.
    pub fn poll(&mut self, cfg: &mut Config) -> bool {
        if let Some(done) = self.mix.as_mut().and_then(ShareMix::poll) {
            let mix = self.mix.take().map(|m| m.fingerprint().to_string());
            self.view = Some(match (done, cfg.share.clone()) {
                (Ok(mp3), Some(server)) => {
                    let (dir, title, password) = (self.dir.clone(), self.title.clone(), self.password.clone());
                    self.upload = Some(Upload::start(server, dir, mp3, title, password, mix));
                    ShareView::Uploading
                }
                (Ok(_), None) => ShareView::Failed("sharing isn't set up on this Mac any more".into()),
                (Err(e), _) => ShareView::Failed(e),
            });
        }
        if let Some(result) = self.upload.as_ref().and_then(Upload::poll) {
            self.upload = None;
            if let Ok(r) = &result {
                cfg.remember_share_password(&r.password);
            }
            self.view = Some(match result {
                Ok(r) => ShareView::shared(r, Shared::Sent),
                Err(e) => ShareView::Failed(e),
            });
            return true;
        }
        if let Some(result) = self.removal.as_ref().and_then(Removal::poll) {
            self.removal = None;
            self.view = Some(match result {
                Ok(()) => ShareView::Deleted,
                Err(e) => ShareView::DeleteFailed(e),
            });
            return true;
        }
        false
    }
}

/// Asking the server how many mixes the shared songs have, on a thread of its
/// own. No answer (offline, an older server) leaves the counts as they were.
pub struct Counting {
    rx: Receiver<HashMap<String, u32>>,
}

impl Counting {
    /// None if none of `records` is on `server`.
    pub fn start<'a>(server: &ShareServer, records: impl Iterator<Item = &'a ShareRecord>) -> Option<Self> {
        let ids: Vec<String> = records.filter(|r| r.server == server.url).map(|r| r.id.clone()).collect();
        if ids.is_empty() {
            return None;
        }
        let server = server.clone();
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("tape-mix-counts".into())
            .spawn(move || {
                if let Some(counts) = mix_counts(&server, &ids) {
                    let _ = tx.send(counts);
                }
            })
            .ok()?;
        Some(Counting { rx })
    }

    /// The counts by song id. Err once there will be none.
    pub fn poll(&self) -> Result<Option<HashMap<String, u32>>, ()> {
        match self.rx.try_recv() {
            Ok(counts) => Ok(Some(counts)),
            Err(std::sync::mpsc::TryRecvError::Empty) => Ok(None),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(()),
        }
    }
}
