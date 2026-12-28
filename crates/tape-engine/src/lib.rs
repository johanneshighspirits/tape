//! tape-engine: the macOS host for tape-core.
//!
//! Owns the audio device (Core Audio), the disk streaming threads and the song
//! folder. Front ends use [`Engine`] and speak the tape-core protocol:
//! [`Engine::send`] a [`Command`], read [`Engine::snapshot`] and [`Engine::meters`],
//! and call [`Engine::poll`] regularly for notices.

pub mod album;
mod bounce;
pub use bounce::{ShareMix, WAVE_BARS, wave_path};
pub mod ca;
mod disk;
pub mod folder_icon;
mod health;
pub mod import;
pub mod library;
pub mod midi;
pub mod project;
mod rt;
mod shared;
pub mod web;
pub mod wifi;

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tape_core::level::{self, Advice};
use tape_core::time::{format_counter, frames_to_ms};
use tape_core::{Command, Deck, Meters, NUM_TRACKS, Snapshot, TransportState};

use crate::bounce::BounceJob;
use crate::ca::{AudioObjectID, DeviceInfo, HalUnit};
use crate::disk::{Block, RecMsg, SessionSlot, TakeDone};
use crate::health::{DeviceWatch, Event, Health, Trouble};
use crate::project::Project;
use crate::rt::Rt;
use crate::shared::Shared;

pub use crate::ca::list_devices;
pub use crate::disk::WIND_DB;

/// Which audio device to use.
#[derive(Debug, Clone, Default)]
pub enum DeviceChoice {
    /// The system default.
    #[default]
    Default,
    /// A device number from `list_devices` (1-based), a UID, or part of a name.
    Named(String),
}

#[derive(Debug, Clone)]
pub struct EngineOptions {
    pub project_dir: PathBuf,
    pub input: DeviceChoice,
    pub output: DeviceChoice,
    /// Requested I/O buffer size in frames.
    pub buffer_frames: u32,
    /// Sample rate for a new song (an existing song keeps its own).
    pub new_sample_rate: u32,
    /// Added to the measured round-trip latency (can be negative).
    pub latency_adjust_ms: f32,
    /// Also record what the computer plays (music apps, the browser): a
    /// stereo input after the device's own (see [`EngineInfo::computer_input`]).
    pub computer_audio: bool,
    /// Where the tape stands (frames): a song opened again goes on where it
    /// was, without winding there.
    pub start_at: u64,
}

/// An input's volume on the audio device, in dB (see `Engine::input_volume`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputVolume {
    pub db: f32,
    pub min_db: f32,
    pub max_db: f32,
    /// One control for all the device's inputs (the Mac's mic has one).
    pub all_inputs: bool,
}

impl InputVolume {
    /// One step of ← →: a 24th of the range, in half dBs, at least 0.5 dB.
    pub fn step(&self) -> f32 {
        (((self.max_db - self.min_db) / 24.0) * 2.0).round().max(1.0) / 2.0
    }
}

#[derive(Debug, Clone)]
pub struct EngineInfo {
    pub project_name: String,
    pub project_dir: PathBuf,
    pub sample_rate: u32,
    pub buffer_frames: u32,
    pub input_name: String,
    pub output_name: String,
    pub input_channels: u32,
    /// Round-trip latency used to line up overdubs, in frames.
    pub latency_frames: u64,
    /// The first of the two inputs (left, right) carrying what the computer
    /// plays, when tapped: always the last two. Never monitored, as it is
    /// heard already.
    pub computer_input: Option<u16>,
}

impl EngineInfo {
    /// Whether input `ch` (0-based) is the computer's sound.
    pub fn is_computer(&self, ch: u16) -> bool {
        self.computer_input.is_some_and(|c| ch >= c)
    }
}

impl EngineInfo {
    pub fn latency_ms(&self) -> f64 {
        frames_to_ms(self.latency_frames, self.sample_rate)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    Info(String),
    Warn(String),
}

pub struct Engine {
    info: EngineInfo,
    project: Project,
    session_slot: SessionSlot,
    commands: rtrb::Producer<Command>,
    snapshots: triple_buffer::Output<Snapshot>,
    shared: Arc<Shared>,
    takes: mpsc::Receiver<Result<TakeDone, String>>,
    hal: Option<HalUnit>,
    rt: *mut Rt,
    aggregate: Option<AudioObjectID>,
    /// The tap of the computer's sound, inside the aggregate. Dropped after it.
    tap: Option<ca::SystemTap>,
    threads: Vec<JoinHandle<()>>,
    bounce: Option<BounceJob>,
    /// Where the running share export writes its MP3.
    share_out: Option<std::path::PathBuf>,
    /// A finished share export's MP3, until the front end takes it.
    shared_mp3: Option<std::path::PathBuf>,
    /// The device recorded from (inside the aggregate, if there is one) and its
    /// input channel count: input channels below it belong to this device.
    input_device: AudioObjectID,
    input_device_channels: u32,
    /// Whether the audio still runs, and its devices are there.
    health: Health,
    devices: Arc<DeviceWatch>,
    /// The audio stopped by itself while recording.
    cut_take: bool,
    /// When the running level check started.
    level_check: Option<Instant>,
    /// Finished takes not yet announced, so one pass gives one notice.
    saved: Vec<TakeDone>,
    saved_at: Instant,
    notices: VecDeque<Notice>,
    last_save_check: Instant,
    underruns_seen: u32,
    overruns_seen: u32,
    missing_seen: u32,
    /// Since when reading the inputs fails, and whether the user knows.
    input_failing: Option<(Instant, bool)>,
}

/// Reading the inputs fails for this long: more than a hiccup at the start.
const INPUT_FAILING: Duration = Duration::from_millis(500);

/// Why a song opens without the computer's sound: it comes at another rate.
fn tap_rate_notice(tap_rate: u32, rate: u32) -> String {
    format!(
        "Can't record the computer's sound in this song: macOS gives it at {tap_rate} Hz, and the song is at {rate} \
         Hz. The other inputs work"
    )
}

fn resolve(devices: &[DeviceInfo], choice: &DeviceChoice, input: bool) -> Result<DeviceInfo, String> {
    let usable = |d: &DeviceInfo| if input { d.inputs > 0 } else { d.outputs > 0 };
    let kind = if input { "input" } else { "output" };
    let found = match choice {
        DeviceChoice::Default => {
            let id = if input { ca::default_input() } else { ca::default_output() }.map_err(|e| e.to_string())?;
            devices.iter().find(|d| d.id == id).cloned()
        }
        DeviceChoice::Named(name) => {
            let lower = name.to_lowercase();
            name.parse::<usize>()
                .ok()
                .and_then(|i| devices.get(i.wrapping_sub(1)).cloned())
                .or_else(|| devices.iter().find(|d| d.uid == *name).cloned())
                .or_else(|| devices.iter().find(|d| d.name.to_lowercase() == lower).cloned())
                .or_else(|| devices.iter().find(|d| d.name.to_lowercase().contains(&lower)).cloned())
        }
    };
    match found {
        Some(d) if usable(&d) => Ok(d),
        Some(d) => Err(format!("\"{}\" has no {kind} channels", d.name)),
        None => Err(format!("no {kind} device matches {choice:?} (run `tejp --list-devices`)")),
    }
}

/// The chosen device, or macOS's default while the chosen one isn't
/// connected (the interface is off or unplugged): the song still opens, with
/// a note. The choice itself is kept, so the device is used again once it's back.
/// Also says whether the device is macOS's default.
fn resolve_or_default(
    devices: &[DeviceInfo],
    choice: &DeviceChoice,
    input: bool,
    default: impl FnOnce() -> Result<DeviceInfo, String>,
    notes: &mut Vec<Notice>,
) -> Result<(DeviceInfo, bool), String> {
    let chosen = resolve(devices, choice, input);
    let DeviceChoice::Named(_) = choice else { return chosen.map(|d| (d, true)) };
    let missing = matches!(&chosen, Err(e) if e.starts_with("no "));
    if !missing {
        return chosen.map(|d| (d, false));
    }
    let fallback = default()?;
    let kind = if input { "input" } else { "output" };
    notes.push(Notice::Info(format!(
        "The chosen {kind} isn't connected: using \"{}\", the macOS default, until it's back",
        fallback.name
    )));
    Ok((fallback, true))
}

impl Engine {
    pub fn open(opts: EngineOptions) -> Result<Engine, String> {
        let devices = ca::list_devices().map_err(|e| e.to_string())?;
        let mut fallbacks = Vec::new();
        let devs = &devices;
        let default = |input| move || resolve(devs, &DeviceChoice::Default, input);
        let (input, input_is_default) = resolve_or_default(&devices, &opts.input, true, default(true), &mut fallbacks)?;
        let (output, _) = resolve_or_default(&devices, &opts.output, false, default(false), &mut fallbacks)?;

        let (mut project, recovered) = Project::open_or_create(&opts.project_dir, opts.new_sample_rate)
            .map_err(|e| format!("opening {}: {e}", opts.project_dir.display()))?;
        let rate = project.session.sample_rate;

        // Each device to the song's rate. Some won't change (Bluetooth
        // headphones keep theirs): with two devices that's fine as long as one
        // runs at the song's rate, as macOS converts the other.
        let at_rate = |dev: &DeviceInfo| -> Result<(), String> {
            let rates = ca::available_rates(dev.id);
            if !rates.is_empty() && !rates.contains(&(rate as f64)) {
                let list: Vec<String> = rates.iter().map(|r| format!("{}", *r as u32)).collect();
                return Err(format!(
                    "\"{}\" does not support {rate} Hz (this song's rate). It supports: {}",
                    dev.name,
                    list.join(", ")
                ));
            }
            ca::set_sample_rate(dev.id, rate as f64).map_err(|e| {
                let now = ca::sample_rate(dev.id).map(|r| format!(" (it runs at {} Hz)", r as u32)).unwrap_or_default();
                format!("\"{}\" won't switch to {rate} Hz, this song's rate{now}: {e}", dev.name)
            })
        };
        let mut input = input;
        let mut input_ok = at_rate(&input);
        let output_ok = if output.id == input.id { input_ok.clone() } else { at_rate(&output) };
        let mut notices: VecDeque<Notice> = recovered.into_iter().map(Notice::Info).collect();
        notices.extend(fallbacks);
        // The default input stuck at its own rate: usually Bluetooth
        // headphones whose mic a call is using (16 kHz). Record from the Mac's
        // own microphone, or other hardware that runs at the song's rate.
        if input_ok.is_err() && input_is_default {
            let mut spares: Vec<&DeviceInfo> =
                devices.iter().filter(|d| d.is_real_input() && d.id != input.id && d.id != output.id).collect();
            spares.sort_by_key(|d| !d.is_built_in());
            if let Some(spare) = spares.into_iter().find(|d| at_rate(d).is_ok()) {
                let now =
                    ca::sample_rate(input.id).map(|r| format!(" (it runs at {} Hz)", r as u32)).unwrap_or_default();
                notices.push_back(Notice::Info(format!(
                    "\"{}\" won't switch to {rate} Hz{now}, maybe a call is using it: recording from \"{}\"",
                    input.name, spare.name
                )));
                input = spare.clone();
                input_ok = Ok(());
            }
        }
        // One device for both, or neither at the song's rate: nothing to
        // convert from.
        let converted = |name: &str| {
            Notice::Info(format!("\"{name}\" stays at its own rate; macOS converts it to the song's {rate} Hz"))
        };
        let master = match (&input_ok, &output_ok) {
            (Ok(()), Ok(())) => ca::Master::Output,
            (Err(e), _) if input.id == output.id => return Err(e.clone()),
            (Err(e), Err(_)) => return Err(e.clone()),
            (Ok(()), Err(_)) => {
                notices.push_back(converted(&output.name));
                ca::Master::Input
            }
            (Err(_), Ok(())) => {
                notices.push_back(converted(&input.name));
                ca::Master::Output
            }
        };
        if output.is_bluetooth() {
            notices.push_back(Notice::Warn(format!(
                "\"{}\" is Bluetooth: expect a lot of latency. Use wired headphones for recording.",
                output.name
            )));
        }

        // The computer's own sound, as two more inputs.
        let tap = if opts.computer_audio {
            match ca::SystemTap::create().map(|tap| (tap.sample_rate().ok(), tap)) {
                // Together they would silence the device's own inputs too.
                Ok((Some(tap_rate), _)) if (tap_rate - rate as f64).abs() > 0.5 => {
                    notices.push_back(Notice::Warn(tap_rate_notice(tap_rate as u32, rate)));
                    None
                }
                Ok((_, tap)) => {
                    if ca::audio_capture_allowed() == Some(false) {
                        notices.push_back(Notice::Warn(
                            "macOS doesn't let your terminal record the computer's sound, so it records silence: \
                             add the terminal app under System Settings › Privacy & Security › Screen & System \
                             Audio Recording › System Audio Recording Only, then reopen the song"
                                .into(),
                        ));
                    }
                    Some(tap)
                }
                Err(e) => {
                    notices.push_back(Notice::Warn(format!("Can't record the computer's sound: {e}")));
                    None
                }
            }
        } else {
            None
        };

        // One clock for input and output: use the device directly, or combine
        // two (and the tap).
        let (device_id, aggregate, out_offset) = if input.id == output.id && tap.is_none() {
            (input.id, None, 0)
        } else {
            let agg = ca::create_aggregate(&input, &output, master, tap.as_ref()).map_err(|e| e.to_string())?;
            let _ = ca::set_sample_rate(agg, rate as f64);
            if ca::sample_rate(agg).map_or(true, |r| (r - rate as f64).abs() > 0.5) {
                ca::destroy_aggregate(agg);
                let failed = input_ok.err().or(output_ok.err());
                return Err(failed.unwrap_or_else(|| format!("the audio devices won't run at {rate} Hz together")));
            }
            (agg, Some(agg), if input.id == output.id { 0 } else { input.outputs })
        };
        let device = ca::device_info(device_id).map_err(|e| e.to_string())?;
        let in_channels = device.inputs;
        let computer_input = tap.as_ref().filter(|_| in_channels >= 2).map(|_| (in_channels - 2) as u16);
        let buffer_frames = ca::set_buffer_size(device_id, opts.buffer_frames);
        let latency_in = ca::direction_latency(device_id, ca::kAudioObjectPropertyScopeInput) + buffer_frames;
        let latency_out = ca::direction_latency(device_id, ca::kAudioObjectPropertyScopeOutput) + buffer_frames;
        let adjust = (opts.latency_adjust_ms as f64 * rate as f64 / 1000.0) as i64;
        let latency_frames = (latency_in as i64 + latency_out as i64 + adjust).max(0) as u64;

        let info = EngineInfo {
            project_name: project.name(),
            project_dir: project.dir.clone(),
            sample_rate: rate,
            buffer_frames,
            input_name: input.name.clone(),
            output_name: output.name.clone(),
            input_channels: in_channels,
            latency_frames,
            computer_input,
        };

        // Queues between threads.
        let shared = Arc::new(Shared::new());
        let mut play_producers = Vec::new();
        let mut play_consumers = Vec::new();
        for _ in 0..NUM_TRACKS {
            let (p, c) = rtrb::RingBuffer::<Block>::new(disk::PLAY_QUEUE_BLOCKS);
            play_producers.push(p);
            play_consumers.push(c);
        }
        let (grain_tx, grain_rx) = rtrb::RingBuffer::<disk::Grain>::new(disk::GRAIN_QUEUE);
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::<Command>::new(1024);
        let (rec_tx, rec_rx) = rtrb::RingBuffer::<RecMsg>::new(disk::REC_QUEUE);
        let (take_tx, take_rx) = mpsc::channel();

        // A new song: input 1 on track 1, 2 on 2… Only the input device's own,
        // which come first: not the output device's or the computer's sound.
        project.session.spread_inputs(input.inputs.min(in_channels) as u16);

        // The deck starts with the song's saved settings.
        let mut deck = Deck::of_session(&project.session);
        deck.position = opts.start_at;
        for t in deck.tracks.iter_mut() {
            if in_channels > 0 && t.input as u32 >= in_channels {
                t.input %= in_channels as u16;
            }
        }
        let (snap_in, snap_out) = triple_buffer::triple_buffer(&deck.snapshot(false, [false; NUM_TRACKS]));

        let session_slot: SessionSlot = Arc::new(Mutex::new(Arc::new(project.session.clone())));
        let mut threads = Vec::new();
        {
            let (sh, slot, dir) = (shared.clone(), session_slot.clone(), project.audio_dir());
            threads.push(
                std::thread::Builder::new()
                    .name("tape-reader".into())
                    .spawn(move || disk::reader_thread(sh, play_producers, grain_tx, slot, dir, rate))
                    .map_err(|e| e.to_string())?,
            );
        }
        {
            let cfg = disk::WriterConfig {
                audio_dir: project.audio_dir(),
                sample_rate: rate,
                first_take: project.session.next_take,
                latency: latency_frames,
            };
            let sh = shared.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("tape-writer".into())
                    .spawn(move || disk::writer_thread(sh, rec_rx, cfg, take_tx))
                    .map_err(|e| e.to_string())?,
            );
        }

        let watch = DeviceWatch::start(&input, &output, shared.clone()).map_err(|e| e.to_string())?;
        let rt = Box::new(Rt::new(
            deck,
            in_channels as usize,
            computer_input.map_or(in_channels as usize, usize::from),
            play_consumers,
            grain_rx,
            cmd_rx,
            rec_tx,
            snap_in,
            shared.clone(),
        ));

        let mut engine = Engine {
            info,
            project,
            session_slot,
            commands: cmd_tx,
            snapshots: snap_out,
            shared,
            takes: take_rx,
            hal: None,
            rt: Box::into_raw(rt),
            aggregate,
            tap,
            threads,
            bounce: None,
            share_out: None,
            shared_mp3: None,
            input_device: input.id,
            input_device_channels: input.inputs,
            health: Health::new(Instant::now()),
            devices: watch,
            cut_take: false,
            level_check: None,
            saved: Vec::new(),
            saved_at: Instant::now(),
            notices,
            last_save_check: Instant::now(),
            underruns_seen: 0,
            overruns_seen: 0,
            missing_seen: 0,
            input_failing: None,
        };
        // On failure, dropping `engine` cleans up threads and the aggregate device.
        engine.start_audio(device_id, in_channels, device.outputs, out_offset)?;
        Ok(engine)
    }

    fn start_audio(&mut self, device: AudioObjectID, in_ch: u32, outs: u32, out_offset: u32) -> Result<(), String> {
        let mut hal =
            HalUnit::new(device, self.info.sample_rate as f64, in_ch, outs, out_offset).map_err(|e| e.to_string())?;
        // SAFETY: the audio thread is not running yet.
        unsafe { (*self.rt).unit = hal.unit };
        hal.set_render_callback(rt::render, self.rt as *mut c_void).map_err(|e| e.to_string())?;
        hal.start().map_err(|e| e.to_string())?;
        self.hal = Some(hal);
        self.health = Health::new(Instant::now());
        Ok(())
    }

    /// The audio stopped by itself, or runs again.
    fn check_health(&mut self) {
        let gone = self.devices.input_gone() || self.devices.output_gone();
        let before = *self.snapshots.read();
        match self.health.update(Instant::now(), self.shared.callbacks.load(Ordering::Relaxed), gone) {
            Some(Event::Stopped) => {
                // Should the device recover, the tape must not roll on: a take
                // would go on out of time after the gap. The audio thread sees
                // this before it records anything more.
                if before.transport != TransportState::Stopped {
                    let _ = self.commands.push(Command::Stop);
                }
                self.cut_take = before.tracks.iter().any(|t| t.recording);
                self.shared.close_takes.store(true, Ordering::Relaxed);
                self.level_check = None;
            }
            Some(Event::Resumed) => {
                let msg = format!("{} is running again. The tape is stopped: `space` plays", self.device_names());
                self.notices.push_back(Notice::Info(msg));
            }
            None => {}
        }
    }

    /// The device in trouble, or both when it could be either.
    fn device_names(&self) -> String {
        let (input, output) = (&self.info.input_name, &self.info.output_name);
        match (self.devices.input_gone(), self.devices.output_gone()) {
            _ if input == output => format!("\"{input}\""),
            (true, false) => format!("\"{input}\""),
            (false, true) => format!("\"{output}\""),
            _ => format!("The audio (\"{input}\" / \"{output}\")"),
        }
    }

    /// While the audio doesn't run: what happened, for the user. The tape is
    /// stopped, and stays so when the audio is back.
    pub fn audio_trouble(&self) -> Option<String> {
        let trouble = self.health.trouble()?;
        let name = self.device_names();
        let take = if self.cut_take { "; the take is saved up to there" } else { "" };
        Some(match trouble {
            Trouble::Stalled => format!("{name} stopped responding{take}. Waiting for it to come back…"),
            Trouble::Gone => {
                format!("{name} disconnected{take}. The song goes on when it's back, or choose another in settings `,`")
            }
        })
    }

    /// The audio stopped, and opening the song again may get it back (the
    /// device was reconnected, or doesn't recover by itself).
    pub fn wants_reopen(&self) -> bool {
        self.bounce.is_none() && self.health.wants_reopen(Instant::now(), self.devices.returned())
    }

    /// For tests: stop or start the device behind the engine's back.
    #[doc(hidden)]
    pub fn simulate_stall(&mut self, stalled: bool) {
        if let Some(hal) = &self.hal {
            hal.pause(stalled);
        }
    }

    pub fn info(&self) -> &EngineInfo {
        &self.info
    }

    /// The label of a track ("" when it has none).
    pub fn track_name(&self, track: usize) -> &str {
        &self.project.session.tracks[track].name
    }

    /// Name a track (an empty name clears it) and save the song.
    pub fn rename_track(&mut self, track: usize, name: &str) {
        let name = name.trim();
        let Some(td) = self.project.session.tracks.get_mut(track) else { return };
        if td.name == name {
            return;
        }
        td.name = name.to_string();
        if let Err(e) = self.project.save() {
            self.notices.push_back(Notice::Warn(format!("Could not save the song: {e}")));
        }
    }

    /// Song length in frames: where the last finished take ends.
    pub fn song_length(&self) -> u64 {
        self.project.session.end_frame()
    }

    /// Where a track has audio (merged regions) and how many takes it holds.
    pub fn track_audio(&self, track: usize) -> (Vec<(u64, u64)>, usize) {
        let session = &self.project.session;
        (session.audio_regions(track), session.tracks[track].segments.len())
    }

    /// Wind and scrub sound volumes in dB; None turns the sound off.
    pub fn set_wind_volume(&self, wind_db: Option<f32>, scrub_db: Option<f32>) {
        self.shared.wind_gain.store(disk::db_to_gain(wind_db).to_bits(), Ordering::Relaxed);
        self.shared.scrub_gain.store(disk::db_to_gain(scrub_db).to_bits(), Ordering::Relaxed);
    }

    /// The L and R markers as set (None: automatic).
    pub fn song_marks(&self) -> (Option<u64>, Option<u64>) {
        (self.project.session.song_start, self.project.session.song_end)
    }

    /// Send a command. Project commands (undo, export, markers) run here; the
    /// rest go to the audio thread.
    pub fn send(&mut self, cmd: Command) {
        match cmd {
            // Not kept for later: the tape would start by itself.
            Command::Play
            | Command::Record
            | Command::Rewind
            | Command::FastForward
            | Command::ReturnToZero
            | Command::Locate(_)
            | Command::RecallLocate(_)
            | Command::Nudge(_)
            | Command::Wind(_)
            | Command::CheckLevels
                if self.health.trouble().is_some() => {}
            Command::UndoLastTake => self.undo_last_take(),
            Command::RedoTake => self.redo_take(),
            Command::CheckLevels => self.toggle_level_check(),
            Command::Export(kind) => self.start_export(kind),
            Command::SetSongStart(at) => self.set_song_start(at),
            Command::SetSongEnd(at) => self.set_song_end(at),
            Command::MarkSound => self.set_marks_from_sound(true),
            other => {
                if self.commands.push(other).is_err() {
                    self.notices.push_back(Notice::Warn("Engine busy, command dropped".into()));
                }
            }
        }
    }

    /// The latest machine state.
    pub fn snapshot(&mut self) -> Snapshot {
        let mut snap = *self.snapshots.read();
        // The audio thread can't say so itself when it isn't running.
        if self.health.trouble().is_some() {
            snap.transport = TransportState::Stopped;
            snap.rolling = false;
            snap.locate_to = None;
            for t in &mut snap.tracks {
                t.recording = false;
            }
        }
        snap
    }

    /// Peak levels since the last call.
    pub fn meters(&self) -> Meters {
        Meters {
            input: std::array::from_fn(|t| Shared::take_peak(&self.shared.input_peak[t])),
            track: std::array::from_fn(|t| Shared::take_peak(&self.shared.track_peak[t])),
            master: [Shared::take_peak(&self.shared.master_peak[0]), Shared::take_peak(&self.shared.master_peak[1])],
        }
    }

    /// Export progress (0..1) while one is running.
    pub fn mixdown_progress(&self) -> Option<f32> {
        self.bounce.as_ref().map(|b| b.progress.load(Ordering::Relaxed) as f32 / 1000.0)
    }

    /// Housekeeping; call a few times per second. Returns notices for the user.
    pub fn poll(&mut self) -> Vec<Notice> {
        self.check_health();
        while let Ok(result) = self.takes.try_recv() {
            match result {
                Ok(done) => self.take_finished(done),
                Err(e) => self.notices.push_back(Notice::Warn(e)),
            }
        }

        if !self.saved.is_empty() && self.saved_at.elapsed() >= Duration::from_millis(250) {
            let takes = std::mem::take(&mut self.saved);
            let msg = saved_notice(&takes, self.info.sample_rate);
            self.notices.push_back(Notice::Info(msg));
        }

        if self.level_check.is_some_and(|t| t.elapsed().as_secs_f32() >= level::CHECK_SECS) {
            self.level_check = None;
            self.finish_level_check();
        }

        if self.bounce.as_ref().is_some_and(|b| b.is_done()) {
            let mut job = self.bounce.take().expect("checked");
            let share = self.share_out.take();
            match job.join() {
                Ok(_) if share.is_some() => self.shared_mp3 = share,
                Ok(what) => self.notices.push_back(Notice::Info(format!("Exported {what}"))),
                Err(e) => self.notices.push_back(Notice::Warn(format!("Export failed: {e}"))),
            }
        }

        let under = self.shared.play_underruns.load(Ordering::Relaxed);
        if under != self.underruns_seen {
            self.underruns_seen = under;
            self.notices.push_back(Notice::Warn("Playback dropout: the disk could not keep up".into()));
        }
        let over = self.shared.rec_overruns.load(Ordering::Relaxed);
        if over != self.overruns_seen {
            self.overruns_seen = over;
            self.notices.push_back(Notice::Warn("Recording overrun: some input was lost".into()));
        }

        // The takes would be silent, with nothing else to show for it.
        match self.shared.input_error.load(Ordering::Relaxed) {
            0 => self.input_failing = None,
            status => {
                let (since, told) = self.input_failing.get_or_insert((Instant::now(), false));
                if !*told && since.elapsed() >= INPUT_FAILING {
                    *told = true;
                    self.notices.push_back(Notice::Warn(format!(
                        "No sound comes in from \"{}\" (Core Audio error {status}): takes would be silent. Reopen \
                         the song, or check the device in settings `,`",
                        self.info.input_name
                    )));
                }
            }
        }

        let missing = self.shared.missing_files.load(Ordering::Relaxed);
        if missing != self.missing_seen {
            self.missing_seen = missing;
            self.notices.push_back(Notice::Warn(format!(
                "{missing} audio file(s) missing or unreadable in audio/ (played as silence)"
            )));
        }

        if self.last_save_check.elapsed() >= Duration::from_secs(1) {
            self.last_save_check = Instant::now();
            let snap = self.snapshot();
            if self.project.session.differs_from(&snap) {
                self.project.session.apply_snapshot(&snap);
                self.save();
            }
        }
        self.notices.drain(..).collect()
    }

    fn save(&mut self) {
        if let Err(e) = self.project.save() {
            self.notices.push_back(Notice::Warn(format!("Could not save session: {e}")));
        }
    }

    fn publish_session(&mut self) {
        if let Ok(mut slot) = self.session_slot.lock() {
            *slot = Arc::new(self.project.session.clone());
        }
    }

    fn take_finished(&mut self, done: TakeDone) {
        let snap = self.snapshot();
        self.project.session.apply_snapshot(&snap);
        let kept = self.project.add_take(&done);
        self.save();
        self.project.remove_sidecar(&done.file);
        if kept {
            self.publish_session();
            let _ = self.commands.push(Command::Refresh(done.track));
            self.saved.push(done);
            self.saved_at = Instant::now();
        }
    }

    fn undo_last_take(&mut self) {
        if self.snapshot().transport == TransportState::Recording {
            self.notices.push_back(Notice::Warn("Stop recording before undoing".into()));
            return;
        }
        let undone = self.project.session.undo_last_pass();
        if undone.is_empty() {
            self.notices.push_back(Notice::Info("Nothing to undo".into()));
            return;
        }
        self.save();
        self.publish_session();
        for (track, _) in &undone {
            let _ = self.commands.push(Command::Refresh(*track as u8));
        }
        let msg = match undone.as_slice() {
            [(track, seg)] => format!("Undid take {} on track {} (file kept: audio/{})", seg.take, track + 1, seg.file),
            _ => {
                let takes: Vec<u32> = undone.iter().map(|(_, s)| s.take).collect();
                let tracks: Vec<usize> = undone.iter().map(|(t, _)| *t).collect();
                format!("Undid {} on {} (files kept in audio/)", take_range(&takes), track_list(&tracks))
            }
        };
        self.notices.push_back(Notice::Info(msg));
    }

    fn redo_take(&mut self) {
        if self.snapshot().transport == TransportState::Recording {
            self.notices.push_back(Notice::Warn("Stop recording before redoing".into()));
            return;
        }
        let redone = self.project.session.redo_last_pass();
        if redone.is_empty() {
            self.notices.push_back(Notice::Info("Nothing to redo".into()));
            return;
        }
        self.save();
        self.publish_session();
        for (track, _) in &redone {
            let _ = self.commands.push(Command::Refresh(*track as u8));
        }
        let msg = match redone.as_slice() {
            [(track, seg)] => format!("Redid take {} on track {}", seg.take, track + 1),
            _ => {
                let takes: Vec<u32> = redone.iter().map(|(_, s)| s.take).collect();
                let tracks: Vec<usize> = redone.iter().map(|(t, _)| *t).collect();
                format!("Redid {} on {}", take_range(&takes), track_list(&tracks))
            }
        };
        self.notices.push_back(Notice::Info(msg));
    }

    /// The audio device's own volume for input `ch` (0-based), before the
    /// sound reaches Tejp, when macOS lets Tejp change it (the Mac's mic and
    /// some USB mics do; interfaces mostly have a gain knob instead).
    pub fn input_volume(&self, ch: u16) -> Option<InputVolume> {
        let control = self.volume_control(ch)?;
        Some(InputVolume {
            db: ca::gain_db(&control)?,
            min_db: control.min_db,
            max_db: control.max_db,
            all_inputs: control.element == 0,
        })
    }

    /// Set input `ch`'s device volume (kept in its range); what it is after.
    pub fn set_input_volume(&self, ch: u16, db: f32) -> Option<InputVolume> {
        let control = self.volume_control(ch)?;
        ca::set_gain_db(&control, db).ok()?;
        self.input_volume(ch)
    }

    fn volume_control(&self, ch: u16) -> Option<ca::GainControl> {
        (u32::from(ch) < self.input_device_channels).then(|| ca::input_gain_control(self.input_device, ch as u32))?
    }

    /// Seconds left in the running level check.
    pub fn level_check_remaining(&self) -> Option<f32> {
        self.level_check.map(|t| (level::CHECK_SECS - t.elapsed().as_secs_f32()).max(0.0))
    }

    fn toggle_level_check(&mut self) {
        if self.level_check.take().is_some() {
            self.notices.push_back(Notice::Info("Level check cancelled".into()));
            return;
        }
        if self.info.input_channels == 0 {
            self.notices.push_back(Notice::Warn("This audio device has no inputs".into()));
            return;
        }
        if !self.snapshot().any_armed() {
            self.notices.push_back(Notice::Info("Arm the tracks to check first: select with `1–8`, press `a`".into()));
            return;
        }
        for p in &self.shared.check_peak {
            Shared::take_peak(p);
        }
        self.level_check = Some(Instant::now());
    }

    fn finish_level_check(&mut self) {
        let snap = self.snapshot();
        // Tracks sharing an input are one check.
        let mut inputs: BTreeMap<u16, f32> = BTreeMap::new();
        let peaks: Vec<f32> = self.shared.check_peak.iter().map(Shared::take_peak).collect();
        for t in snap.armed_tracks() {
            // The computer's two sides are one sound.
            let ch = snap.tracks[t].input;
            let ch = if self.info.is_computer(ch) { self.info.computer_input.unwrap_or(ch) } else { ch };
            let peak = inputs.entry(ch).or_default();
            *peak = peak.max(peaks[t]);
        }
        if inputs.is_empty() {
            self.notices.push_back(Notice::Info("No tracks armed: nothing was checked".into()));
            return;
        }
        let mut adjusted = HashSet::new();
        let results: Vec<(u16, GainResult)> = inputs
            .into_iter()
            .map(|(ch, peak)| (ch, self.apply_advice(ch, level::advise(peak), &mut adjusted)))
            .collect();
        let warn = results.iter().any(|(_, r)| r.needs_you());
        let computer = |ch: u16| self.info.is_computer(ch);
        let msg = match results.as_slice() {
            [(ch, r)] if computer(*ch) => r.computer_sentence(),
            [(ch, r)] => r.sentence(*ch + 1),
            _ => {
                let items: Vec<String> = results
                    .iter()
                    .map(|(ch, r)| if computer(*ch) { r.item("computer") } else { r.item(&format!("in {}", ch + 1)) })
                    .collect();
                format!("Levels: {}", items.join(" · "))
            }
        };
        self.notices.push_back(if warn { Notice::Warn(msg) } else { Notice::Info(msg) });
    }

    /// Change the input's gain on the device when macOS allows it; otherwise
    /// (or for what is left past the end of its range) say what to turn.
    fn apply_advice(&mut self, ch: u16, advice: Advice, adjusted: &mut HashSet<(u32, u32)>) -> GainResult {
        let (peak, change) = match advice {
            Advice::NoSignal => return GainResult::NoSignal,
            Advice::Good { peak_db } => return GainResult::Good(peak_db),
            Advice::Change { peak_db, by_db } => (Some(peak_db), by_db),
            Advice::Clipped => (None, level::CLIP_STEP_DB),
        };
        let control = (u32::from(ch) < self.input_device_channels)
            .then(|| ca::input_gain_control(self.input_device, ch as u32))
            .flatten()
            // A main control shared by several inputs is changed once.
            .filter(|c| !adjusted.contains(&(c.device, c.element)));
        let applied = control.and_then(|c| {
            let before = ca::gain_db(&c)?;
            let after = ca::set_gain_db(&c, before + change).ok()?;
            adjusted.insert((c.device, c.element));
            Some(after - before)
        });
        let applied = applied.filter(|a| a.abs() >= 0.25).unwrap_or(0.0);
        GainResult::Change { peak, applied, left: change - applied }
    }

    fn counter(&self, frames: u64) -> String {
        format_counter(frames, self.project.session.sample_rate)
    }

    fn save_marks(&mut self, note: String) {
        match self.project.save() {
            Ok(()) => self.notices.push_back(Notice::Info(note)),
            Err(e) => self.notices.push_back(Notice::Warn(format!("Could not save the song: {e}"))),
        }
    }

    /// After a new song's first take: put L where the sound starts and R
    /// where it ends, so the count-in and the silence after are left out.
    /// Leaves markers already set alone; sets none when it hears nothing.
    pub fn mark_sound(&mut self) {
        let session = &self.project.session;
        if session.song_start.is_some() || session.song_end.is_some() {
            return;
        }
        self.set_marks_from_sound(false);
    }

    /// L and R around the sound recorded. `asked` (`L a`): replaces markers
    /// already set, and says so when there is no sound to set them around.
    fn set_marks_from_sound(&mut self, asked: bool) {
        let session = &self.project.session;
        let mut reader = disk::TrackReader::new(&self.project.audio_dir());
        let tracks: Vec<usize> = (0..NUM_TRACKS).filter(|&t| !session.tracks[t].segments.is_empty()).collect();
        let mut buf = Vec::new();
        let span = sound_span(session.end_frame(), session.sample_rate, |pos, out| {
            buf.resize(out.len(), 0.0);
            out.fill(0.0);
            for &t in &tracks {
                reader.read(session, t, pos, &mut buf);
                for (o, s) in out.iter_mut().zip(&buf) {
                    *o = o.max(s.abs());
                }
            }
        });
        let Some((start, end)) = span else {
            if asked {
                let quiet = if session.end_frame() == 0 {
                    "nothing is recorded yet"
                } else {
                    "no sound that goes on, only noise and short bursts"
                };
                self.notices.push_back(Notice::Warn(format!("L and R not set: {quiet}")));
            }
            return;
        };
        let session = &mut self.project.session;
        let (was_start, was_end) = (session.song_start, session.song_end);
        session.song_start = (start > 0).then_some(start);
        session.song_end = (end < session.end_frame()).then_some(end);
        if (session.song_start, session.song_end) == (was_start, was_end) && !asked {
            return;
        }
        let note = format!("L and R set around the sound: {} to {}", self.counter(start), self.counter(end));
        self.save_marks(note);
    }

    fn set_song_start(&mut self, at: Option<u64>) {
        let session = &self.project.session;
        if let (Some(at), Some(end)) = (at, session.song_end)
            && at >= end
        {
            let msg = format!("L must be before R ({})", self.counter(end));
            self.notices.push_back(Notice::Warn(msg));
            return;
        }
        self.project.session.song_start = at;
        let note = match at {
            Some(at) => format!("L set: the song starts at {}", self.counter(at)),
            None => "L cleared: the song starts at the beginning of the tape".to_string(),
        };
        self.save_marks(note);
    }

    fn set_song_end(&mut self, at: Option<u64>) {
        let start = self.project.session.song_start.unwrap_or(0);
        if let Some(at) = at
            && at <= start
        {
            let msg = format!("R must be after L ({})", self.counter(start));
            self.notices.push_back(Notice::Warn(msg));
            return;
        }
        self.project.session.song_end = at;
        let note = match at {
            Some(at) => format!("R set: the song ends at {}", self.counter(at)),
            None => "R cleared: the song ends where the last audio ends".to_string(),
        };
        self.save_marks(note);
    }

    fn start_export(&mut self, kind: tape_core::ExportKind) {
        use tape_core::ExportKind;
        if self.bounce.is_some() {
            self.notices.push_back(Notice::Info("An export is already running".into()));
            return;
        }
        if self.project.session.end_frame() == 0 {
            self.notices.push_back(Notice::Info("Nothing recorded yet".into()));
            return;
        }
        let range = self.project.session.song_range();
        if range.is_empty() {
            self.notices.push_back(Notice::Warn("Nothing to export: R must be after L".into()));
            return;
        }
        let (out, target) = match kind {
            // Sharing replaces one file: the song's shared mix, not a mixdown to keep.
            ExportKind::Share => (self.project.mixdown_dir().join("share"), "mixdown/share.mp3".to_string()),
            ExportKind::Mix | ExportKind::MixAndMp3 | ExportKind::Mp3 => {
                let base = bounce::next_mixdown_base(&self.project.mixdown_dir());
                let name = base.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                (base, format!("mixdown/{name}"))
            }
            ExportKind::Tracks => {
                let dir = bounce::next_stems_dir(&self.project.stems_dir());
                let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                (dir, format!("stems/{name}/"))
            }
        };
        let spec = bounce::ExportSpec {
            kind,
            session: Arc::new(self.project.session.clone()),
            snap: self.snapshot(),
            audio_dir: self.project.audio_dir(),
            range,
            out: out.clone(),
            title: self.project.name(),
        };
        self.share_out = (kind == ExportKind::Share).then(|| out.with_extension("mp3"));
        self.bounce = Some(bounce::start(spec, target));
    }

    /// A fingerprint of the L–R mix as an export would make it now (see
    /// `bounce::mix_fingerprint`): unchanged means the same MP3.
    pub fn mix_fingerprint(&mut self) -> String {
        let snap = self.snapshot();
        let session = &self.project.session;
        bounce::mix_fingerprint(session, &snap, &session.song_range(), &self.project.name())
    }

    /// A share export's MP3, once, when it is done: for the front end to upload.
    pub fn take_shared_mp3(&mut self) -> Option<std::path::PathBuf> {
        self.shared_mp3.take()
    }

    /// The running export: its kind and where it writes.
    pub fn export_running(&self) -> Option<(tape_core::ExportKind, &str)> {
        self.bounce.as_ref().map(|b| (b.kind, b.target.as_str()))
    }

    fn shutdown(&mut self) {
        // Stop audio first so nothing touches `rt` any more.
        self.hal = None;
        if !self.rt.is_null() {
            // SAFETY: created by Box::into_raw in `open`; the audio unit is gone.
            drop(unsafe { Box::from_raw(self.rt) });
            self.rt = std::ptr::null_mut();
        }
        self.shared.quit.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        // Takes finished during shutdown.
        while let Ok(result) = self.takes.try_recv() {
            if let Ok(done) = result {
                self.take_finished(done);
            }
        }
        if let Some(mut job) = self.bounce.take() {
            job.cancel.store(true, Ordering::Relaxed);
            let _ = job.join();
        }
        if let Some(agg) = self.aggregate.take() {
            ca::destroy_aggregate(agg);
        }
        self.tap = None;
    }
}

/// What a level check did for one input.
#[derive(Debug, Clone, Copy, PartialEq)]
enum GainResult {
    NoSignal,
    Good(f32),
    /// `applied` dB were set on the device; `left` dB is for you to turn.
    /// `peak` is None when the input clipped.
    Change {
        peak: Option<f32>,
        applied: f32,
        left: f32,
    },
}

impl GainResult {
    /// Something the player has to do by hand.
    fn needs_you(self) -> bool {
        match self {
            GainResult::NoSignal => true,
            GainResult::Good(_) => false,
            GainResult::Change { left, .. } => left.abs() >= 0.5,
        }
    }

    /// The full advice for a single input `n` (1-based).
    fn sentence(self, n: u16) -> String {
        let amount = level::db_amount;
        let dir = |db: f32| if db < 0.0 { "down" } else { "up" };
        match self {
            GainResult::NoSignal => {
                format!("No signal on input {n}: check the cable and the gain on the interface")
            }
            GainResult::Good(p) => format!("Input {n} level is good (peaks {p:.1} dBFS)"),
            GainResult::Change { peak: None, applied, left } => {
                let done = if applied != 0.0 { format!("gain lowered {}", amount(applied)) } else { String::new() };
                match (done.is_empty(), left.abs() >= 0.5) {
                    (false, false) => {
                        format!("Input {n} clipped: {done}. Play again and press `g` to check")
                    }
                    (false, true) => {
                        format!(
                            "Input {n} clipped: {done} (its minimum); turn the source down at least {} more",
                            amount(left)
                        )
                    }
                    _ => format!(
                        "Input {n} clipped: decrease its gain by at least {}, then check again (g)",
                        amount(left)
                    ),
                }
            }
            GainResult::Change { peak: Some(p), applied, left } => {
                let why = if left < 0.0 { "to avoid clipping" } else { "for a stronger signal" };
                if applied == 0.0 {
                    let verb = if left < 0.0 { "Decrease" } else { "Increase" };
                    format!("{verb} input {n} gain by {} {why} (peaks {p:.1} dBFS)", amount(left))
                } else if left.abs() < 0.5 {
                    let verb = if applied < 0.0 { "lowered" } else { "raised" };
                    format!(
                        "Input {n} gain {verb} {} (peaks were {p:.1} dBFS). Press g to check again",
                        amount(applied)
                    )
                } else {
                    let end = if applied < 0.0 { "minimum" } else { "maximum" };
                    format!(
                        "Input {n} gain at its {end} ({} {}); turn the source {} about {} more {why}",
                        dir(applied),
                        amount(applied),
                        dir(left),
                        amount(left)
                    )
                }
            }
        }
    }

    /// The advice for the computer's sound: it has no gain but the volume
    /// of the app playing (Tejp hears it before the Mac's own volume).
    fn computer_sentence(self) -> String {
        let amount = level::db_amount;
        match self {
            GainResult::NoSignal => "No sound from the computer: play something in another app. Still none? \
                 Allow your terminal in System Settings › Privacy & Security › Screen & System Audio Recording"
                .into(),
            GainResult::Good(p) => format!("The computer's sound is at a good level (peaks {p:.1} dBFS)"),
            GainResult::Change { peak: None, left, .. } => {
                format!("The computer's sound clipped: turn it down at least {} in the app playing it", amount(left))
            }
            GainResult::Change { peak: Some(p), left, .. } => {
                let (dir, why) =
                    if left < 0.0 { ("down", "to avoid clipping") } else { ("up", "for a stronger signal") };
                format!(
                    "Turn the computer's sound {dir} {} in the app playing it {why} (peaks {p:.1} dBFS)",
                    amount(left)
                )
            }
        }
    }

    /// A short form for a list of several inputs; `name` is "in 3".
    fn item(self, name: &str) -> String {
        let amount = level::db_amount;
        let signed = |db: f32| format!("{}{}", if db < 0.0 { "−" } else { "+" }, amount(db));
        let turn = |db: f32| format!("turn {} {}", if db < 0.0 { "down" } else { "up" }, amount(db));
        match self {
            GainResult::NoSignal => format!("{name} no signal"),
            GainResult::Good(_) => format!("{name} good"),
            GainResult::Change { peak, applied, left } => {
                let clip = if peak.is_none() { " clipped," } else { "" };
                match (applied != 0.0, left.abs() >= 0.5) {
                    (true, false) => format!("{name}{clip} set {}", signed(applied)),
                    (true, true) => {
                        format!("{name}{clip} set {}, {} more", signed(applied), turn(left))
                    }
                    _ => format!("{name}{clip} {}", turn(left)),
                }
            }
        }
    }
}

/// "take 5" or "takes 5–7".
fn take_range(takes: &[u32]) -> String {
    match (takes.iter().min(), takes.iter().max()) {
        (Some(a), Some(b)) if a != b => format!("takes {a}–{b}"),
        (Some(a), _) => format!("take {a}"),
        _ => String::new(),
    }
}

/// "track 2" or "tracks 1, 2, 4".
fn track_list(tracks: &[usize]) -> String {
    let mut t: Vec<usize> = tracks.iter().map(|t| t + 1).collect();
    t.sort_unstable();
    t.dedup();
    let names: Vec<String> = t.iter().map(|t| t.to_string()).collect();
    format!("{} {}", if t.len() == 1 { "track" } else { "tracks" }, names.join(", "))
}

fn saved_notice(takes: &[TakeDone], rate: u32) -> String {
    let longest = takes.iter().map(|t| t.frames).max().unwrap_or(0);
    let nums: Vec<u32> = takes.iter().map(|t| t.take).collect();
    let tracks: Vec<usize> = takes.iter().map(|t| t.track as usize).collect();
    let mut what = take_range(&nums);
    what[..1].make_ascii_uppercase();
    format!("{what} saved on {} ({})", track_list(&tracks), format_counter(longest, rate))
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Louder than this (peak, dBFS) is sound; below it, a recording's hiss and hum.
const SOUND_THRESHOLD_DB: f32 = -40.0;
/// Sound is looked for in windows this long.
const SOUND_WINDOW_MS: u64 = 10;
/// The song is where sound keeps going: at least half of this long after
/// its first sound (and before its last) is sound. Clicks, a cable going in
/// or sticks counting in are short bursts with silence between, so they
/// don't count.
const SOUND_STEADY_MS: u64 = 1000;
/// ...and half of this long right at its start (and end): so the last stick
/// of a count-in running straight into the song isn't taken for its start.
const SOUND_ONSET_MS: u64 = 250;
/// L goes this much before the first sound, so its attack (or a breath) stays.
const SOUND_PRE_ROLL_MS: u64 = 100;

/// Where the song in `len` frames starts and ends: from (a little before)
/// the first sound that goes on, to the end of the last sound that went on
/// for a while. Sound is a window louder than the threshold; it goes on when
/// at least half of the windows in the next (or, for the end, the last)
/// `SOUND_STEADY_MS`, and in the next `SOUND_ONSET_MS`, are sound too.
/// `read(pos, out)` fills `out` with the loudest track's level at each frame.
/// None when no sound goes on for long enough.
fn sound_span(len: u64, sample_rate: u32, mut read: impl FnMut(u64, &mut [f32])) -> Option<(u64, u64)> {
    let threshold = disk::db_to_gain(SOUND_THRESHOLD_DB);
    let window = (sample_rate as u64 * SOUND_WINDOW_MS / 1000).max(1);
    let chunk = window * 400;
    let mut buf = vec![0.0f32; chunk as usize];
    // Which windows are sound, and how many are up to each one.
    let mut loud = Vec::with_capacity(len.div_ceil(window) as usize);
    let mut pos = 0;
    while pos < len {
        let n = chunk.min(len - pos) as usize;
        read(pos, &mut buf[..n]);
        loud.extend(buf[..n].chunks(window as usize).map(|w| w.iter().any(|s| *s > threshold)));
        pos += n as u64;
    }
    let mut before = vec![0usize; loud.len() + 1];
    for (i, l) in loud.iter().enumerate() {
        before[i + 1] = before[i] + *l as usize;
    }
    let n = loud.len();
    // At least half of `span` windows from `i` on (or up to `i`, when `back`) are sound.
    let goes_on = |i: usize, span_ms: u64, back: bool| {
        let span = (span_ms / SOUND_WINDOW_MS) as usize;
        let count = if back {
            before[i + 1] - before[(i + 1).saturating_sub(span)]
        } else {
            before[(i + span).min(n)] - before[i]
        };
        count >= span.div_ceil(2)
    };
    let song = |i: usize, back: bool| loud[i] && goes_on(i, SOUND_ONSET_MS, back) && goes_on(i, SOUND_STEADY_MS, back);
    let first = (0..n).find(|&i| song(i, false))?;
    let last = (0..n).rev().find(|&i| song(i, true))?;
    let pre_roll = sample_rate as u64 * SOUND_PRE_ROLL_MS / 1000;
    Some(((first as u64 * window).saturating_sub(pre_roll), ((last as u64 + 1) * window).min(len)))
}

#[cfg(test)]
mod sound_span_tests {
    use super::sound_span;

    // At 1000 Hz: 10-frame windows, steady over 1000 frames, 100 of pre-roll.
    fn span(audio: &[f32]) -> Option<(u64, u64)> {
        sound_span(audio.len() as u64, 1000, |pos, out| {
            out.copy_from_slice(&audio[pos as usize..pos as usize + out.len()])
        })
    }

    fn noise(len: usize) -> Vec<f32> {
        vec![0.001; len]
    }

    #[test]
    fn finds_the_song_between_noise() {
        let mut audio = noise(20_000);
        audio[5_000..12_345].fill(0.3);
        assert_eq!(span(&audio), Some((4_900, 12_350)));
    }

    #[test]
    fn clicks_and_a_count_in_before_the_song_are_left_out() {
        let mut audio = noise(30_000);
        audio[300] = 0.9; // a click
        audio[2_000..2_060].fill(0.5); // a cable going in
        for beat in 0..4 {
            // Sticks counting in, half a second apart.
            audio[6_000 + beat * 500..6_000 + beat * 500 + 80].fill(0.6);
        }
        audio[8_000..20_000].fill(0.3);
        audio[25_000..25_040].fill(0.8); // the recording stopped with a thump
        assert_eq!(span(&audio), Some((7_900, 20_000)));
    }

    #[test]
    fn a_song_with_short_gaps_counts_as_one() {
        let mut audio = noise(20_000);
        for note in 0..20 {
            // Notes of 0.3 s with 0.2 s between.
            audio[4_000 + note * 500..4_000 + note * 500 + 300].fill(0.4);
        }
        assert_eq!(span(&audio), Some((3_900, 13_800)));
    }

    #[test]
    fn noise_and_clicks_alone_are_no_song() {
        assert_eq!(span(&noise(3_000)), None);
        let mut audio = noise(10_000);
        audio[1_000] = 0.9;
        audio[5_000..5_100].fill(0.9);
        assert_eq!(span(&audio), None);
    }

    #[test]
    fn sound_from_the_very_start_keeps_l_at_zero() {
        assert_eq!(span(&[0.5; 5_000]), Some((0, 5_000)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_device_that_is_gone_falls_back_to_the_default() {
        let dev = |id, name: &str, inputs, outputs| DeviceInfo {
            id,
            uid: format!("uid.{name}"),
            name: name.into(),
            inputs,
            outputs,
            transport: 0,
        };
        let mac = dev(1, "MacBook Pro Microphone", 1, 0);
        let devices = vec![mac.clone(), dev(2, "Speakers", 0, 2)];
        let default = || Ok(mac.clone());
        let mut notes = Vec::new();

        // The interface is unplugged: the song opens with the Mac's mic, and says so.
        let motu = DeviceChoice::Named("com_motu_driver_FWA_Engine:0000098910".into());
        let (d, is_default) = resolve_or_default(&devices, &motu, true, default, &mut notes).unwrap();
        assert_eq!((d.id, is_default), (1, true));
        assert!(matches!(&notes[..], [Notice::Info(n)]
            if n == "The chosen input isn't connected: using \"MacBook Pro Microphone\", the macOS default, until it's back"));

        // Connected: used as chosen, no note.
        let mut notes = Vec::new();
        let (d, is_default) =
            resolve_or_default(&devices, &DeviceChoice::Named("uid.Speakers".into()), false, default, &mut notes)
                .unwrap();
        assert_eq!((d.id, is_default, notes.len()), (2, false, 0));

        // There, but the wrong way round: still an error, not a silent switch.
        let wrong = DeviceChoice::Named("Speakers".into());
        assert!(resolve_or_default(&devices, &wrong, true, default, &mut notes).is_err());
    }

    #[test]
    fn computer_advice_points_at_the_app_playing() {
        let loud = GainResult::Change { peak: Some(-2.0), applied: 0.0, left: -8.0 };
        assert_eq!(
            loud.computer_sentence(),
            "Turn the computer's sound down 8 dB in the app playing it to avoid clipping (peaks -2.0 dBFS)"
        );
        assert!(GainResult::NoSignal.computer_sentence().contains("Screen & System Audio Recording"));
        assert_eq!(GainResult::Good(-9.0).item("computer"), "computer good");
    }

    #[test]
    fn level_advice_reads_well() {
        let suggest = GainResult::Change { peak: Some(-5.5), applied: 0.0, left: -4.5 };
        assert_eq!(suggest.sentence(1), "Decrease input 1 gain by 4.5 dB to avoid clipping (peaks -5.5 dBFS)");
        let set = GainResult::Change { peak: Some(-30.0), applied: 20.0, left: 0.0 };
        assert_eq!(set.sentence(2), "Input 2 gain raised 20 dB (peaks were -30.0 dBFS). Press g to check again");
        let partial = GainResult::Change { peak: Some(-2.0), applied: -3.0, left: -5.0 };
        assert!(
            partial.sentence(1).starts_with("Input 1 gain at its minimum (down 3 dB); turn the source down about 5 dB")
        );
        let clipped = GainResult::Change { peak: None, applied: 0.0, left: -6.0 };
        assert_eq!(clipped.sentence(3), "Input 3 clipped: decrease its gain by at least 6 dB, then check again (g)");
        assert_eq!(GainResult::Good(-9.0).item("in 4"), "in 4 good");
        assert_eq!(partial.item("in 1"), "in 1 set −3 dB, turn down 5 dB more");
        assert!(suggest.needs_you() && !set.needs_you());
    }

    #[test]
    fn take_notices_cover_a_pass() {
        let done = |take, track| TakeDone {
            take,
            track,
            file: String::new(),
            start: 0,
            frames: 48_000 * 3,
            latency: 0,
            pass: 5,
        };
        assert_eq!(saved_notice(&[done(5, 0)], 48_000), "Take 5 saved on track 1 (00:03:000)");
        assert_eq!(
            saved_notice(&[done(5, 0), done(6, 1), done(7, 3)], 48_000),
            "Takes 5–7 saved on tracks 1, 2, 4 (00:03:000)"
        );
    }
}
