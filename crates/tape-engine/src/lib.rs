//! tape-engine: the macOS host for tape-core.
//!
//! Owns the audio device (Core Audio), the disk streaming threads and the song
//! folder. Front ends use [`Engine`] and speak the tape-core protocol:
//! [`Engine::send`] a [`Command`], read [`Engine::snapshot`] and [`Engine::meters`],
//! and call [`Engine::poll`] regularly for notices.

mod bounce;
pub mod ca;
mod disk;
pub mod library;
pub mod project;
mod rt;
mod shared;

use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tape_core::time::{format_counter, frames_to_ms};
use tape_core::{Command, Deck, Meters, NUM_TRACKS, Snapshot, TransportState};

use crate::bounce::BounceJob;
use crate::ca::{AudioObjectID, DeviceInfo, HalUnit};
use crate::disk::{Block, RecMsg, SessionSlot, TakeDone};
use crate::project::Project;
use crate::rt::Rt;
use crate::shared::Shared;

pub use crate::ca::list_devices;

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
    threads: Vec<JoinHandle<()>>,
    bounce: Option<BounceJob>,
    notices: VecDeque<Notice>,
    last_save_check: Instant,
    underruns_seen: u32,
    overruns_seen: u32,
    missing_seen: u32,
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
        None => Err(format!("no {kind} device matches {choice:?} (run `tape --list-devices`)")),
    }
}

impl Engine {
    pub fn open(opts: EngineOptions) -> Result<Engine, String> {
        let devices = ca::list_devices().map_err(|e| e.to_string())?;
        let input = resolve(&devices, &opts.input, true)?;
        let output = resolve(&devices, &opts.output, false)?;

        let (project, recovered) = Project::open_or_create(&opts.project_dir, opts.new_sample_rate)
            .map_err(|e| format!("opening {}: {e}", opts.project_dir.display()))?;
        let rate = project.session.sample_rate;

        for dev in [&input, &output] {
            let rates = ca::available_rates(dev.id);
            if !rates.is_empty() && !rates.contains(&(rate as f64)) {
                let list: Vec<String> = rates.iter().map(|r| format!("{}", *r as u32)).collect();
                return Err(format!(
                    "\"{}\" does not support {rate} Hz (this song's rate). It supports: {}",
                    dev.name,
                    list.join(", ")
                ));
            }
            ca::set_sample_rate(dev.id, rate as f64).map_err(|e| format!("\"{}\": {e}", dev.name))?;
        }

        let mut notices: VecDeque<Notice> = recovered.into_iter().map(Notice::Info).collect();
        if output.is_bluetooth() {
            notices.push_back(Notice::Warn(format!(
                "\"{}\" is Bluetooth: expect a lot of latency. Use wired headphones for recording.",
                output.name
            )));
        }

        // One clock for input and output: use the device directly, or combine two.
        let (device_id, aggregate, out_offset) = if input.id == output.id {
            (input.id, None, 0)
        } else {
            let agg = ca::create_aggregate(&input, &output).map_err(|e| e.to_string())?;
            let _ = ca::set_sample_rate(agg, rate as f64);
            (agg, Some(agg), input.outputs)
        };
        let device = ca::device_info(device_id).map_err(|e| e.to_string())?;
        let in_channels = device.inputs;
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
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::<Command>::new(1024);
        let (rec_tx, rec_rx) = rtrb::RingBuffer::<RecMsg>::new(disk::REC_QUEUE);
        let (take_tx, take_rx) = mpsc::channel();

        // The deck starts with the song's saved settings.
        let mut deck = Deck::new(rate);
        for cmd in project.session.restore_commands() {
            deck.handle(&cmd);
        }
        deck.locates = project.session.locates;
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
                    .spawn(move || disk::reader_thread(sh, play_producers, slot, dir))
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

        let rt = Box::new(Rt::new(deck, in_channels as usize, play_consumers, cmd_rx, rec_tx, snap_in, shared.clone()));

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
            threads,
            bounce: None,
            notices,
            last_save_check: Instant::now(),
            underruns_seen: 0,
            overruns_seen: 0,
            missing_seen: 0,
        };
        // On failure, dropping `engine` cleans up threads and the aggregate device.
        engine.start_audio(device_id, in_channels, device.outputs, out_offset)?;
        Ok(engine)
    }

    fn start_audio(&mut self, device: AudioObjectID, in_ch: u32, outs: u32, out_offset: u32) -> Result<(), String> {
        let mut hal = HalUnit::new(device, self.info.sample_rate as f64, in_ch, outs, out_offset)
            .map_err(|e| e.to_string())?;
        // SAFETY: the audio thread is not running yet.
        unsafe { (*self.rt).unit = hal.unit };
        hal.set_render_callback(rt::render, self.rt as *mut c_void).map_err(|e| e.to_string())?;
        hal.start().map_err(|e| e.to_string())?;
        self.hal = Some(hal);
        Ok(())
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

    /// The L and R markers as set (None: automatic).
    pub fn song_marks(&self) -> (Option<u64>, Option<u64>) {
        (self.project.session.song_start, self.project.session.song_end)
    }

    /// Send a command. Project commands (undo, export, markers) run here; the
    /// rest go to the audio thread.
    pub fn send(&mut self, cmd: Command) {
        match cmd {
            Command::UndoLastTake => self.undo_last_take(),
            Command::Export(kind) => self.start_export(kind),
            Command::SetSongStart(at) => self.set_song_start(at),
            Command::SetSongEnd(at) => self.set_song_end(at),
            other => {
                if self.commands.push(other).is_err() {
                    self.notices.push_back(Notice::Warn("Engine busy, command dropped".into()));
                }
            }
        }
    }

    /// The latest machine state.
    pub fn snapshot(&mut self) -> Snapshot {
        *self.snapshots.read()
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
        while let Ok(result) = self.takes.try_recv() {
            match result {
                Ok(done) => self.take_finished(done),
                Err(e) => self.notices.push_back(Notice::Warn(e)),
            }
        }

        if self.bounce.as_ref().is_some_and(|b| b.is_done()) {
            let mut job = self.bounce.take().expect("checked");
            match job.join() {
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
            let length = format_counter(done.frames, self.info.sample_rate);
            self.notices
                .push_back(Notice::Info(format!("Take {} saved on track {} ({length})", done.take, done.track + 1)));
        }
    }

    fn undo_last_take(&mut self) {
        if self.snapshot().transport == TransportState::Recording {
            self.notices.push_back(Notice::Warn("Stop recording before undoing".into()));
            return;
        }
        match self.project.session.undo_last_take() {
            Some((track, seg)) => {
                self.save();
                self.publish_session();
                let _ = self.commands.push(Command::Refresh(track as u8));
                self.notices.push_back(Notice::Info(format!(
                    "Undid take {} on track {} (file kept: audio/{})",
                    seg.take,
                    track + 1,
                    seg.file
                )));
            }
            None => self.notices.push_back(Notice::Info("Nothing to undo".into())),
        }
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
            ExportKind::Mix | ExportKind::MixAndMp3 => {
                let base = bounce::next_mixdown_base(&self.project.mixdown_dir());
                let name = base.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                (base, format!("mixdown/{name}"))
            }
            ExportKind::Tracks => {
                let dir = bounce::next_tracks_dir(&self.project.tracks_dir());
                let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                (dir, format!("tracks/{name}/"))
            }
        };
        let spec = bounce::ExportSpec {
            kind,
            session: Arc::new(self.project.session.clone()),
            snap: self.snapshot(),
            audio_dir: self.project.audio_dir(),
            range,
            out,
            title: self.project.name(),
        };
        self.bounce = Some(bounce::start(spec, target));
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
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}
