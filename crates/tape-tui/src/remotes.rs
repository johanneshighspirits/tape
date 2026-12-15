//! Remote control for the whole run: MIDI Machine Control, and the phone
//! remote (a web page, see `tape_engine::web`) with, if needed, the Mac's own
//! Wi-Fi network. Nothing runs unless wanted: MIDI only while "MIDI remote"
//! is on in settings, the phone remote only after `s` (or `n`) in its panel,
//! until `s` again or quit. Its secret is kept in the config, so a phone that
//! saved the page finds it again next time (if the address stays). None of
//! this touches the audio thread: commands go through the engine's queue like
//! keys do.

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
const NETWORK_NAME: &str = "Tejp";

pub struct Remotes {
    midi: Option<MidiInput>,
    web: Option<WebRemote>,
    own: Option<OwnNetwork>,
    error: Option<String>,
    addrs: Vec<(String, Ipv4Addr)>,
    addrs_at: Option<Instant>,
}

impl Remotes {
    /// Starts MIDI if it is on in the preferences; the phone remote waits.
    pub fn start(midi_on: bool) -> Self {
        Remotes {
            midi: midi_on.then(MidiInput::start),
            web: None,
            own: None,
            error: None,
            addrs: Vec::new(),
            addrs_at: None,
        }
    }

    /// Forget commands sent before a song opened.
    pub fn clear(&self) {
        if let Some(midi) = &self.midi {
            midi.take();
        }
        if let Some(web) = &self.web {
            web.take();
        }
    }

    /// Once a frame: start or stop what the settings and the panel ask for,
    /// tell a connected phone how the deck stands, fill in the panel, and
    /// return the commands that came in. With everything off this does next
    /// to nothing.
    pub fn update(
        &mut self,
        app: &mut App,
        cfg: &mut Config,
        snap: &Snapshot,
        info: &EngineInfo,
    ) -> Vec<(RemoteFrom, Remote)> {
        // MIDI follows its setting: the CoreMIDI client only exists while on.
        if app.prefs.midi_remote != self.midi.is_some() {
            self.midi = app.prefs.midi_remote.then(MidiInput::start);
        }
        if app.settings.is_some() {
            app.midi_sources = self.midi.as_ref().map(|m| m.sources()).unwrap_or_default();
            app.midi_error = self.midi.as_ref().and_then(|m| m.error());
        }

        if let Some(on) = app.phone_request.take() {
            self.error = None;
            if on {
                self.start_web(cfg);
            } else {
                self.web = None;
                self.own = None;
            }
        }
        if let Some(make) = app.own_network_request.take() {
            if make {
                self.error = None;
                match OwnNetwork::start(NETWORK_NAME) {
                    Ok(n) => self.own = Some(n),
                    Err(e) => self.error = Some(e),
                }
            } else {
                self.own = None;
            }
            self.addrs_at = None; // look again now
        }

        let mut cmds: Vec<(RemoteFrom, Remote)> = Vec::new();
        if let Some(midi) = &self.midi {
            cmds.extend(midi.take().into_iter().map(|m| (RemoteFrom::Midi, Remote::from_mmc(m, info.sample_rate))));
        }
        if let Some(web) = &self.web {
            cmds.extend(web.take().into_iter().map(|r| (RemoteFrom::Phone, r)));
            if web.phone_connected() {
                web.set_status(status_json(app, snap, info));
            }
        }

        app.phone.on = self.web.is_some();
        if app.phone_panel {
            if self.web.is_some() && self.addrs_at.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                self.addrs = web::addresses();
                self.addrs_at = Some(Instant::now());
            }
            // On the Mac's own network the phone reaches its self-assigned address.
            let own = self.own.is_some();
            let ip = self.addrs.iter().find(|(_, ip)| ip.is_link_local() == own).map(|(_, ip)| *ip);
            app.phone = PhoneView {
                on: self.web.is_some(),
                url: self.web.as_ref().zip(ip).map(|(w, ip)| w.url(ip)),
                connected: self.web.as_ref().is_some_and(|w| w.phone_connected()),
                own_network: self.own.as_ref().map(|n| n.name.clone()),
                error: self.error.clone(),
            };
        }
        cmds
    }

    fn start_web(&mut self, cfg: &mut Config) {
        if self.web.is_some() {
            return;
        }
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
            Ok(w) => {
                self.web = Some(w);
                self.addrs_at = None;
            }
            Err(e) => self.error = Some(format!("The phone remote could not start: {e}")),
        }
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
    let points: [Option<u64>; NUM_LOCATES] = snap.locates;
    serde_json::json!({
        "pos": snap.position,
        "rate": info.sample_rate,
        "state": state,
        // Where things are, for the song map: locate points (null: not set),
        // L, R and where the last audio ends.
        "points": points,
        "l": app.song.l(),
        "r": app.song.r(),
        "len": app.song.length,
        // One per strip: a stereo pair is one ("1 + 2"), armed together.
        "tracks": snap.strips().into_iter().map(|(t, stereo)| serde_json::json!({
            "t": t + 1,
            "label": if stereo { format!("{} + {}", t + 1, t + 2) } else { (t + 1).to_string() },
            "name": app.names[t],
            "armed": snap.tracks[t].armed,
        })).collect::<Vec<_>>(),
        // What the stop button does next: "back", "to L", … (null: just stops).
        "stop": crate::app::StopReturn::next(snap, &app.song).map(|s| s.says()),
        "song": info.project_name,
        "rec": app.prefs.remote_record,
    })
    .to_string()
}
