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

use tape_core::remote::{Remote, RemoteStatus};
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
    /// The status last sent to hardware remotes, and when.
    sent: Option<(RemoteStatus, Instant)>,
}

/// How often hardware remotes hear the status when nothing changes but the
/// position (a change of anything else goes out at once).
const STATUS_EVERY: Duration = Duration::from_millis(100);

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
            sent: None,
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
            let now = remote_status(app, snap, info.sample_rate);
            let due = match &self.sent {
                Some((last, at)) => !last.same_but_moving(&now) || at.elapsed() >= STATUS_EVERY,
                None => true,
            };
            if due {
                midi.send_to_remotes(&now.sysex());
                self.sent = Some((now, Instant::now()));
            }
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

/// How much sound a strip has, for its lamp on the phone: 0 none, 1 faint
/// (from -50 dB), 2 there (from -30 dB), 3 strong (from -12 dB). What is
/// coming in on an armed track, else what it plays; a stereo pair's louder
/// side. The meters' fall-back keeps it from flickering.
fn signal(app: &App, snap: &Snapshot, t: usize, stereo: bool) -> u8 {
    let level = |t: usize| if snap.tracks[t].armed { app.input_levels[t] } else { app.track_levels[t] };
    let peak = if stereo { level(t).max(level(t + 1)) } else { level(t) };
    match peak {
        p if p >= 0.25 => 3,
        p if p >= 0.0316 => 2,
        p if p >= 0.00316 => 1,
        _ => 0,
    }
}

/// What a hardware remote shows: its counter and its track lights.
fn remote_status(app: &App, snap: &Snapshot, sample_rate: u32) -> RemoteStatus {
    let bits = |f: &dyn Fn(usize) -> bool| (0..8).filter(|&t| f(t)).fold(0u8, |b, t| b | 1 << t);
    let points = (0..NUM_LOCATES).filter(|&i| snap.locates[i].is_some()).fold(0u8, |b, i| b | 1 << i);
    RemoteStatus {
        position_ms: snap.position * 1000 / sample_rate.max(1) as u64,
        playing: matches!(snap.transport, TransportState::Playing | TransportState::Recording),
        recording: snap.transport == TransportState::Recording,
        winding: matches!(snap.transport, TransportState::Rewinding | TransportState::FastForwarding),
        record_allowed: app.prefs.remote_record,
        // L and R can always be gone to: automatic ones are the tape's ends.
        locators: points | 1 << 4 | 1 << 5,
        armed: bits(&|t| snap.tracks.get(t).is_some_and(|s| s.armed)),
        muted: bits(&|t| snap.tracks.get(t).is_some_and(|s| s.mute)),
        soloed: bits(&|t| snap.tracks.get(t).is_some_and(|s| s.solo)),
        // Per track; both sides of a stereo pair get the pair's level.
        signal: {
            let mut sig = [0u8; 8];
            for (t, stereo) in snap.strips() {
                let s = signal(app, snap, t, stereo);
                sig.iter_mut().skip(t).take(1 + stereo as usize).for_each(|x| *x = s);
            }
            sig
        },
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
            "sig": signal(app, snap, t, stereo),
        })).collect::<Vec<_>>(),
        // What the stop button does next: "back", "to L", … (null: just stops).
        "stop": crate::app::StopReturn::next(snap, &app.song).map(|s| s.says()),
        "song": info.project_name,
        "rec": app.prefs.remote_record,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tape_core::{Command, Deck, NUM_TRACKS};

    #[test]
    fn lamps_show_what_a_track_hears_or_plays() {
        let mut deck = Deck::new(48_000);
        deck.handle(&Command::SetArm { track: 2, armed: true });
        deck.handle(&Command::SetLink { track: 4, on: true });
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        app.track_levels = [0.5, 0.01, 0.9, 0.0, 0.0, 0.05, 0.002, 0.0];
        app.input_levels[2] = 0.004;
        let sig: Vec<u8> = snap.strips().into_iter().map(|(t, stereo)| signal(&app, &snap, t, stereo)).collect();
        // 1 loud, 2 faint, 3 armed: its input (faint), not what it plays,
        // 4 silent, 5 + 6 the louder side, 7 under -50 dB, 8 silent.
        assert_eq!(sig, [3, 1, 1, 0, 2, 0, 0]);
    }

    #[test]
    fn hardware_remote_status() {
        let mut deck = Deck::new(48_000);
        deck.handle(&Command::SetArm { track: 7, armed: true });
        let mut snap = deck.snapshot(false, [false; NUM_TRACKS]);
        snap.position = 48_000 * 3 + 24_000;
        snap.locates[1] = Some(1000);
        snap.tracks[2].mute = true;
        snap.tracks[5].solo = true;
        let app = App::new();
        let s = remote_status(&app, &snap, 48_000);
        assert_eq!(s.position_ms, 3500);
        assert!(!s.playing && !s.recording && !s.winding);
        assert_eq!(s.locators, 0b11_0010);
        assert_eq!((s.armed, s.muted, s.soloed), (0b1000_0000, 0b0000_0100, 0b0010_0000));
        assert_eq!(s.signal, [0; 8], "silence");
        let mut app = App::new();
        app.track_levels = [0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        app.input_levels[7] = 0.05;
        assert_eq!(remote_status(&app, &snap, 48_000).signal, [3, 0, 0, 0, 0, 0, 0, 2], "8 armed: its input");
    }
}
