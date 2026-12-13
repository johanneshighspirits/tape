//! Remote control for the whole run: MIDI Machine Control, and the phone
//! remote (a web page, see `tape_engine::web`) with, if needed, the Mac's own
//! Wi-Fi network. The phone remote starts the first time its panel (w) opens
//! and then serves until Tape quits; its secret is kept in the config, so a
//! phone that saved the page finds it again next time (if the address stays).

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use tape_core::remote::Remote;
use tape_core::{NUM_LOCATES, Snapshot, TransportState};
use tape_engine::EngineInfo;
use tape_engine::midi::MidiInput;
use tape_engine::web::{self, WebRemote};
use tape_engine::wifi::OwnNetwork;

use crate::app::{App, PhoneView, RemoteFrom};
use crate::config::Config;

/// The name of the Mac's own Wi-Fi network.
const NETWORK_NAME: &str = "Tape";

pub struct Remotes {
    pub midi: MidiInput,
    web: Option<WebRemote>,
    own: Option<OwnNetwork>,
    error: Option<String>,
    addrs: Vec<(String, Ipv4Addr)>,
    addrs_at: Option<Instant>,
}

impl Remotes {
    pub fn start() -> Self {
        Remotes { midi: MidiInput::start(), web: None, own: None, error: None, addrs: Vec::new(), addrs_at: None }
    }

    /// Forget commands sent before a song opened.
    pub fn clear(&self) {
        self.midi.take();
        if let Some(web) = &self.web {
            web.take();
        }
    }

    /// Once a frame: start or stop what the panel asks for, tell the phone
    /// how the deck stands, fill in the panel, and return the commands that
    /// came in.
    pub fn update(
        &mut self,
        app: &mut App,
        cfg: &mut Config,
        snap: &Snapshot,
        info: &EngineInfo,
    ) -> Vec<(RemoteFrom, Remote)> {
        app.midi_sources = self.midi.sources();
        app.midi_error = self.midi.error();

        if app.phone_panel && self.web.is_none() && self.error.is_none() {
            let token = match &cfg.remote_token {
                Some(t) if t.len() >= 24 => t.clone(),
                _ => {
                    let t = web::new_token();
                    cfg.remote_token = Some(t.clone());
                    cfg.save();
                    t
                }
            };
            match WebRemote::start(&token) {
                Ok(w) => self.web = Some(w),
                Err(e) => self.error = Some(format!("The phone remote could not start: {e}")),
            }
        }
        if let Some(make) = app.own_network_request.take() {
            self.error = None;
            if make {
                match OwnNetwork::start(NETWORK_NAME) {
                    Ok(n) => self.own = Some(n),
                    Err(e) => self.error = Some(e),
                }
            } else {
                self.own = None;
            }
            self.addrs_at = None; // look again now
        }

        let mut cmds: Vec<(RemoteFrom, Remote)> =
            self.midi.take().into_iter().map(|m| (RemoteFrom::Midi, Remote::from_mmc(m, info.sample_rate))).collect();
        if let Some(web) = &self.web {
            cmds.extend(web.take().into_iter().map(|r| (RemoteFrom::Phone, r)));
            web.set_status(status_json(app, snap, info));
        }

        if app.phone_panel {
            if self.addrs_at.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                self.addrs = web::addresses();
                self.addrs_at = Some(Instant::now());
            }
            // On the Mac's own network the phone reaches its self-assigned address.
            let own = self.own.is_some();
            let ip = self.addrs.iter().find(|(_, ip)| ip.is_link_local() == own).map(|(_, ip)| *ip);
            app.phone = PhoneView {
                url: self.web.as_ref().zip(ip).map(|(w, ip)| w.url(ip)),
                connected: self.web.as_ref().is_some_and(|w| w.phone_connected()),
                own_network: self.own.as_ref().map(|n| n.name.clone()),
                error: self.error.clone(),
            };
        }
        cmds
    }
}

/// What the phone page shows (see `remote.html`).
fn status_json(app: &App, snap: &Snapshot, info: &EngineInfo) -> String {
    let state = match snap.transport {
        TransportState::Stopped => "stopped",
        TransportState::Playing => "playing",
        TransportState::Recording => "recording",
        TransportState::Rewinding => "rewinding",
        TransportState::FastForwarding => "forwarding",
    };
    let points: [bool; NUM_LOCATES] = std::array::from_fn(|i| snap.locates[i].is_some());
    serde_json::json!({
        "pos": snap.position,
        "rate": info.sample_rate,
        "state": state,
        "points": points,
        "song": info.project_name,
        "rec": app.prefs.remote_record,
    })
    .to_string()
}
