//! Tape: an 8-track tape recorder in the terminal.

mod app;
/// Lets the Intel build run on OS X 10.10.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
mod compat;
mod config;
mod font;
mod hints;
mod passwords;
mod picker;
mod prefs;
mod remotes;
mod screen;
mod share;
#[cfg(test)]
mod shots;
mod song_share;
mod ui;
mod upgrade;
/// Tejp.app: a window instead of the terminal.
#[cfg(feature = "window")]
mod window;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::Parser;
use ratatui::crossterm::event::{Event, KeyEventKind};
use tape_core::{Command, ExportKind};
use tape_engine::{DeviceChoice, Engine, EngineOptions, album};

use crate::app::App;
use crate::config::Config;
use crate::picker::Outcome;
use crate::remotes::Remotes;
use crate::screen as event;

#[derive(Parser)]
#[command(
    name = "tejp",
    version,
    about = "An 8-track tape recorder for the terminal",
    after_help = "Upgrade to the latest release: tejp upgrade"
)]
struct Cli {
    /// Song to open, or create if it does not exist: a name in the songs folder,
    /// or a path (anything with a /). Leave out to choose from a list.
    song: Option<PathBuf>,

    /// Keep songs in this folder from now on.
    #[arg(long, value_name = "FOLDER")]
    songs_dir: Option<PathBuf>,

    /// List audio devices and exit.
    #[arg(long)]
    list_devices: bool,

    /// Input device: number from --list-devices, part of its name, or "default".
    #[arg(long, value_name = "DEVICE")]
    input: Option<String>,

    /// Output device: number from --list-devices, part of its name, or "default".
    #[arg(long, value_name = "DEVICE")]
    output: Option<String>,

    /// I/O buffer size in frames (smaller = lower latency, more CPU).
    #[arg(long, value_name = "FRAMES")]
    buffer: Option<u32>,

    /// Sample rate for a new song. Existing songs keep their own rate.
    #[arg(long, value_name = "HZ", default_value_t = 48_000)]
    rate: u32,

    /// Set up sharing songs as listening links (e s): your share server's
    /// address, such as https://my-tape.vercel.app; asks for its upload key.
    /// "off" forgets it.
    #[arg(long, value_name = "URL")]
    share_server: Option<String>,

    /// Extra latency compensation in milliseconds (positive moves overdubs earlier).
    #[arg(long, value_name = "MS", allow_hyphen_values = true)]
    latency_adjust: Option<f32>,

    /// Development: exit with code 75 when the binary is rebuilt (while stopped),
    /// so scripts/dev.sh can restart the new build.
    #[arg(long, hide = true)]
    dev_reload: bool,
}

/// Exit code that tells scripts/dev.sh to start the rebuilt binary.
const RELOAD_EXIT_CODE: i32 = 75;

/// Watches the running executable for a rebuild.
struct ReloadWatch {
    path: std::path::PathBuf,
    built: Option<std::time::SystemTime>,
    last_check: std::time::Instant,
}

impl ReloadWatch {
    fn new() -> Option<Self> {
        let path = std::env::current_exe().ok()?;
        let built = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        Some(Self { path, built, last_check: std::time::Instant::now() })
    }

    fn rebuilt(&mut self) -> bool {
        if self.last_check.elapsed() < Duration::from_millis(500) {
            return false;
        }
        self.last_check = std::time::Instant::now();
        let now = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        now.is_some() && now != self.built
    }
}

fn choice(name: &Option<String>) -> DeviceChoice {
    match name.as_deref() {
        None | Some("default") => DeviceChoice::Default,
        Some(n) => DeviceChoice::Named(n.to_string()),
    }
}

fn list_devices() -> Result<(), String> {
    let devices = tape_engine::list_devices().map_err(|e| e.to_string())?;
    let def_in = tape_engine::ca::default_input().ok();
    let def_out = tape_engine::ca::default_output().ok();
    println!("{:>3}  {:<40} {:>4} {:>4}", "#", "device", "in", "out");
    for (i, d) in devices.iter().enumerate() {
        let mut marks = Vec::new();
        if Some(d.id) == def_in {
            marks.push("default input");
        }
        if Some(d.id) == def_out {
            marks.push("default output");
        }
        if d.is_bluetooth() {
            marks.push("bluetooth");
        }
        let marks = if marks.is_empty() { String::new() } else { format!("  ({})", marks.join(", ")) };
        println!("{:>3}  {:<40} {:>4} {:>4}{marks}", i + 1, d.name, d.inputs, d.outputs);
    }
    println!("\nUse: tejp <song> --input <# or name> --output <# or name>");
    Ok(())
}

/// A bare name or "album/song" means a song in the songs folder; anything else
/// with a / is a path.
fn resolve_song(arg: &Path, songs_dir: &Path) -> PathBuf {
    let text = arg.to_string_lossy();
    // "album/song" is in the songs folder too, unless a song is at that path.
    let in_album = text.split('/').count() == 2
        && text.split('/').all(|part| !part.is_empty() && !part.starts_with(['.', '~']))
        && !tape_engine::library::is_song(arg);
    if in_album || !(text.contains('/') || text == "." || text == "..") {
        songs_dir.join(arg)
    } else {
        config::expand_tilde(&text)
    }
}

/// `--share-server`: remember the server and its upload key.
fn setup_share(cfg: &mut Config, url: &str) -> Result<(), String> {
    if url == "off" {
        cfg.share = None;
        cfg.save();
        println!("Sharing is off.");
        return Ok(());
    }
    let url = share::normalize_url(url)?;
    println!("Share server: {url}");
    print!("Upload key (TAPE_UPLOAD_KEY in the server's settings): ");
    std::io::Write::flush(&mut std::io::stdout()).ok();
    let key = read_secret()?;
    println!();
    if key.len() < 24 {
        return Err("that key is too short: the server's TAPE_UPLOAD_KEY has 24 characters or more".into());
    }
    let last_password = cfg.share.take().and_then(|s| s.last_password);
    cfg.share = Some(share::ShareServer { url, key, last_password });
    cfg.save();
    println!("Saved. In a song, e s shares L–R as a link with a password.");
    Ok(())
}

/// A line from the terminal without showing it (or from a pipe as it is).
fn read_secret() -> Result<String, String> {
    use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use ratatui::crossterm::terminal;
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
        return Ok(line.trim().to_string());
    }
    terminal::enable_raw_mode().map_err(|e| e.to_string())?;
    let mut key = String::new();
    let result = loop {
        match event::read() {
            Ok(Event::Key(k)) if k.kind == KeyEventKind::Press => match k.code {
                KeyCode::Enter => break Ok(key.trim().to_string()),
                KeyCode::Esc => break Err("cancelled".to_string()),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => break Err("cancelled".into()),
                KeyCode::Backspace => {
                    key.pop();
                }
                KeyCode::Char(c) => key.push(c),
                _ => {}
            },
            Ok(_) => {}
            Err(e) => break Err(e.to_string()),
        }
    };
    terminal::disable_raw_mode().ok();
    result
}

/// Runs Tejp; the exit code when all is well.
fn run() -> Result<i32, String> {
    // `tejp upgrade` (a song called "upgrade" opens from the list, or as ./upgrade).
    if std::env::args_os().nth(1).is_some_and(|a| a == "upgrade") && std::env::args_os().len() == 2 {
        if cfg!(feature = "window") {
            return Err("tejp upgrade is for the terminal tejp: get the new Tejp.app the way you got this one".into());
        }
        return upgrade::run().map(|()| 0);
    }
    // (Finder on old systems can add an argument of its own, -psn_….)
    let cli = Cli::parse_from(std::env::args_os().filter(|a| !a.to_string_lossy().starts_with("-psn_")));
    if cli.list_devices {
        return list_devices().map(|()| 0);
    }

    // Tape is now Tejp: its settings and songs move to the new names once.
    let moved = config::migrate_from_tape();
    for m in &moved {
        println!("Tape is now Tejp. Moved {m}");
    }
    // Device choices are remembered between runs; flags override and are saved.
    let mut cfg = Config::load();
    if let Some(url) = &cli.share_server {
        return setup_share(&mut cfg, url).map(|()| 0);
    }
    if cli.input.is_some() {
        cfg.input = cli.input.filter(|n| n != "default");
    }
    if cli.output.is_some() {
        cfg.output = cli.output.filter(|n| n != "default");
    }
    if let Some(b) = cli.buffer {
        cfg.buffer = b;
    }
    if let Some(ms) = cli.latency_adjust {
        cfg.latency_adjust_ms = ms;
    }
    if let Some(dir) = &cli.songs_dir {
        let dir = config::expand_tilde(&dir.to_string_lossy());
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        cfg.songs_dir = Some(std::fs::canonicalize(&dir).unwrap_or(dir));
    }
    cfg.save();
    ui::set_theme(&cfg.prefs);

    // Remote control for the whole run: MIDI starts now if it is on in the
    // settings (connecting takes a moment the first time, in the background);
    // the phone remote only when turned on in its panel.
    let mut remotes = Remotes::start(cfg.prefs.midi_remote);

    // Is there a newer Tejp? Asked once a day, in the background.
    // (Not in Tejp.app: `tejp upgrade` doesn't update it.)
    if !cfg!(feature = "window") {
        upgrade::check_daily();
    }
    let mut terminal = screen::init();
    let what: Vec<&str> = moved.iter().filter_map(|m| m.split(':').next()).collect();
    let notice =
        (!what.is_empty()).then(|| format!("Tape is now Tejp: moved its {} to the new names", what.join(" and ")));
    let result = session(&mut terminal, &mut cfg, &mut remotes, cli.song.as_deref(), cli.rate, cli.dev_reload, notice);
    // Let go of the screen (its last frame ended) before leaving it.
    drop(terminal);
    screen::restore();
    if result? {
        println!("tejp: rebuilt, restarting…");
        return Ok(RELOAD_EXIT_CODE);
    }
    Ok(0)
}

/// Everything that happens on screen: first-run setup, the song picker and the
/// recorder. Returns true when a dev rebuild asks for a restart.
fn session(
    terminal: &mut screen::Screen,
    cfg: &mut Config,
    remotes: &mut Remotes,
    song: Option<&Path>,
    rate: u32,
    dev_reload: bool,
    notice: Option<String>,
) -> Result<bool, String> {
    let mut reload = if dev_reload { ReloadWatch::new() } else { None };
    let mut check = || reload.as_mut().is_some_and(|r| r.rebuilt());
    let songs_dir = match cfg.songs_dir.clone() {
        Some(dir) => dir,
        None => match picker::setup(terminal, &mut check)? {
            Outcome::Done(dir) => {
                cfg.songs_dir = Some(dir.clone());
                cfg.save();
                dir
            }
            Outcome::Quit => return Ok(false),
            Outcome::Reload => return Ok(true),
        },
    };

    // With a song on the command line, quitting it quits Tejp. Without one, the
    // picker comes back after each song.
    let use_picker = song.is_none();
    let mut start = Start::default();
    // Straight into a song: the one named, else the one open last time. With
    // no songs at all, a new "Untitled" with track 1 armed: one key to record.
    let mut next = match song {
        Some(s) => {
            let dir = resolve_song(s, &songs_dir);
            if album::is_album(&dir) {
                let name = s.display();
                return Err(format!("{name} is an album: open a song in it with  tejp \"{name}/<song>\""));
            }
            Some(dir)
        }
        None => match cfg.last_song.clone().filter(|d| tape_engine::library::is_song(d)) {
            Some(last) => Some(last),
            None if tape_engine::library::list_songs(&songs_dir).is_ok_and(|s| s.is_empty()) => {
                Some(untitled_dir(&songs_dir))
            }
            None => None,
        },
    };
    let mut last: Option<PathBuf> = None;
    // The albums left open in the song list.
    let mut open_albums = std::collections::HashSet::new();
    // The audio setup before a change in settings, while the song reopens.
    let mut undo: Option<(Option<String>, Option<String>, u32, bool)> = None;
    // Tries left to open the song again after the audio device came back.
    let mut reconnect = 0;
    // Shown in the song picker: what moved when Tape became Tejp.
    let mut message = notice;
    loop {
        let dir = match next.take() {
            Some(dir) => dir,
            None if use_picker => {
                match picker::pick(
                    terminal,
                    &songs_dir,
                    last.as_deref(),
                    message.take(),
                    rate,
                    &mut check,
                    &mut open_albums,
                    cfg,
                )? {
                    Outcome::Done(dir) => dir,
                    Outcome::Quit => return Ok(false),
                    Outcome::Reload => return Ok(true),
                }
            }
            None => return Ok(false),
        };
        // A new untitled song is ready to record: `r` starts. (Not when it
        // reopens after a change in settings: then it stays as it was.)
        if start.locate.is_none() && is_blank_untitled(&dir) {
            start.arm = vec![0];
        }
        let opened = Engine::open(EngineOptions {
            project_dir: dir.clone(),
            input: choice(&cfg.input),
            output: choice(&cfg.output),
            buffer_frames: cfg.buffer,
            new_sample_rate: rate,
            latency_adjust_ms: cfg.latency_adjust_ms,
            computer_audio: cfg.computer_audio,
            start_at: start.locate.unwrap_or(0),
        });
        let engine = match opened {
            Ok(engine) => engine,
            Err(e) if undo.is_some() => {
                let Some((input, output, buffer, computer)) = undo.take() else { unreachable!() };
                (cfg.input, cfg.output, cfg.buffer, cfg.computer_audio) = (input, output, buffer, computer);
                cfg.save();
                start.notice = Some(format!("Kept the audio as it was: {e}"));
                next = Some(dir);
                continue;
            }
            // Just plugged in, it may need a moment.
            Err(_) if reconnect > 0 => {
                reconnect -= 1;
                std::thread::sleep(Duration::from_secs(1));
                next = Some(dir);
                continue;
            }
            Err(e) if use_picker => {
                message = Some(format!("Couldn't open {}: {e}{}", config::tilde(&dir), device_hint(&e)));
                last = Some(dir);
                start = Start::default();
                continue;
            }
            Err(e) => return Err(format!("{e}{}", device_hint(&e))),
        };
        undo = None;
        reconnect = 0;
        // Tejp's icon on the song's folder in Finder (on its own thread).
        tape_engine::folder_icon::mark(&dir);
        if cfg.last_song.as_ref() != Some(&dir) {
            cfg.last_song = Some(dir.clone());
            cfg.save();
        }
        match ui_loop(terminal, engine, use_picker, &mut check, cfg, remotes, std::mem::take(&mut start))? {
            Outcome::Done(Leave::Songs) => {}
            Outcome::Done(Leave::Rename(renamed, mut resume)) => {
                // The song is closed and saved: rename its folder, then open it
                // again as it was (armed tracks, counter).
                let root = album::root_of(&dir, &songs_dir);
                match album::move_song(&root, &dir, &renamed) {
                    Ok(()) => {
                        resume.notice = Some(format!("Saved as {}", album::full_name(&root, &renamed)));
                        next = Some(renamed);
                    }
                    Err(e) => {
                        resume.notice = Some(format!("Couldn't rename the song: {e}"));
                        next = Some(dir.clone());
                    }
                }
                start = resume;
                continue;
            }
            Outcome::Done(Leave::Reconnect(resume)) => {
                reconnect = 5;
                start = resume;
                next = Some(dir.clone());
                continue;
            }
            Outcome::Done(Leave::Reopen(change, mut resume)) => {
                // Should the song not open with the change, it opens again
                // as it was.
                undo = Some((cfg.input.clone(), cfg.output.clone(), cfg.buffer, cfg.computer_audio));
                resume.settings = Some(match change {
                    app::AudioChange::Buffer(frames) => {
                        cfg.buffer = frames;
                        app::SettingsRow::Buffer
                    }
                    app::AudioChange::Input(device) => {
                        cfg.input = device;
                        app::SettingsRow::Input
                    }
                    app::AudioChange::Output(device) => {
                        cfg.output = device;
                        app::SettingsRow::Output
                    }
                    app::AudioChange::Computer(on) => {
                        cfg.computer_audio = on;
                        app::SettingsRow::Computer
                    }
                });
                cfg.save();
                start = resume;
                next = Some(dir.clone());
                continue;
            }
            Outcome::Quit => return Ok(false),
            Outcome::Reload => return Ok(true),
        }
        last = Some(dir);
    }
}

/// How long to wait for a key before the next frame: the screen rate from
/// the settings while the tape or a meter moves (an armed track's input
/// meter, a meter falling back), otherwise a slow look for anything new (the
/// lamps blink every 400 ms).
fn frame_time(snap: &tape_core::Snapshot, app: &app::App) -> Duration {
    if app.perf {
        // Performance mode: a quick look four times a second (the meters
        // are read, nothing drawn), and just after the counter's next second.
        let rate = u64::from(snap.sample_rate.max(1));
        let to_next = (rate - snap.position % rate) * 1000 / rate;
        return Duration::from_millis((to_next + 2).min(250));
    }
    let moving = snap.transport != tape_core::TransportState::Stopped || snap.any_armed() || app.meters_moving();
    if moving { Duration::from_secs(1) / app.prefs.screen_rate.clamp(1, 120) } else { Duration::from_millis(100) }
}

/// What performance mode watches to decide whether to draw: the counter's
/// whole second, the transport and what is armed or recording.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    second: u64,
    transport: tape_core::TransportState,
    rolling: bool,
    armed: u32,
    recording: u32,
    perf: bool,
}

impl Look {
    fn of(snap: &tape_core::Snapshot, perf: bool) -> Self {
        let bits = |f: fn(&tape_core::TrackState) -> bool| {
            snap.tracks.iter().enumerate().filter(|(_, t)| f(t)).fold(0, |b, (i, _)| b | 1 << i)
        };
        Look {
            second: snap.position / u64::from(snap.sample_rate.max(1)),
            transport: snap.transport,
            rolling: snap.rolling,
            armed: bits(|t| t.armed),
            recording: bits(|t| t.recording),
            perf,
        }
    }
}

/// After an error opening the audio (not the song's files): how to choose
/// other devices.
fn device_hint(error: &str) -> &'static str {
    if error.starts_with("opening ") {
        ""
    } else {
        ". To use other devices, quit and run  tejp --list-devices  then  tejp --input <#> --output <#>"
    }
}

/// How a song opens: tracks to arm, where to put the counter, a message.
#[derive(Default)]
struct Start {
    arm: Vec<usize>,
    locate: Option<u64>,
    selected: Option<usize>,
    notice: Option<String>,
    /// Open with the settings page on this row (it was open, or changed the audio).
    settings: Option<app::SettingsRow>,
    /// An untitled song has a new take: ask its name.
    recorded: bool,
}

/// How the user left a song (besides quitting).
enum Leave {
    /// Back to the song list.
    Songs,
    /// Named an untitled song: rename it and open it again like this.
    Rename(PathBuf, Start),
    /// Chose a new audio buffer size or device: open the song again with
    /// it, like this.
    Reopen(app::AudioChange, Start),
    /// The audio device stopped, and may work again now: open the song again.
    Reconnect(Start),
}

/// A folder for a new untitled song: "Untitled", or "Untitled 2"… if taken.
/// One left without a take is used again, so they don't pile up.
pub(crate) fn untitled_dir(songs_dir: &Path) -> PathBuf {
    (1..)
        .map(|n| songs_dir.join(if n == 1 { UNTITLED.to_string() } else { format!("{UNTITLED} {n}") }))
        .find(|d| !d.exists() || (tape_engine::library::is_song(d) && is_blank_untitled(d)))
        .expect("some name is free")
}

/// An untitled song with nothing recorded, not even an undone take (or not
/// made yet).
fn is_blank_untitled(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| is_untitled(&n.to_string_lossy()))
        && tape_engine::library::audio_file_count(dir) == 0
}

const UNTITLED: &str = "Untitled";

fn is_untitled(name: &str) -> bool {
    name == UNTITLED || name.strip_prefix(UNTITLED).is_some_and(|n| n.trim().parse::<u32>().is_ok())
}

/// Put the preferences to work: colors in the UI, sound and scrub speed in
/// the engine.
fn apply_prefs(engine: &mut Engine, prefs: &prefs::Prefs) {
    ui::set_theme(prefs);
    engine.set_wind_volume(prefs.wind_db, prefs.scrub_db);
    engine.send(tape_core::Command::SetScrubSpeed(prefs.scrub_speed));
}

/// Runs one song until the user leaves it: Done for back to the song list,
/// Quit to leave Tape, Reload for a dev rebuild.
fn ui_loop(
    terminal: &mut screen::Screen,
    mut engine: Engine,
    back_to_songs: bool,
    reload: picker::ReloadCheck,
    cfg: &mut Config,
    remotes: &mut Remotes,
    start: Start,
) -> Result<Outcome<Leave>, String> {
    let mut app = App::new();
    app.prefs = cfg.prefs;
    apply_prefs(&mut engine, &app.prefs);
    remotes.clear(); // nothing from before the song opened
    app.back_to_songs = back_to_songs;
    app.names = std::array::from_fn(|t| engine.track_name(t).to_string());
    if let Some(songs_dir) = &cfg.songs_dir {
        let root = album::root_of(&engine.info().project_dir, songs_dir);
        app.albums = album::albums(&root);
        app.song_root = Some(root);
    }
    let mut reloading = false;
    app.share_server = cfg.share.as_ref().map(|s| s.url.clone());
    app.share_password = cfg.share.as_ref().and_then(|s| s.last_password.clone()).unwrap_or_default();
    let mut upload: Option<share::Upload> = None;
    let mut removal: Option<share::Removal> = None;
    let mut volume_read: Option<Instant> = None;
    // The fingerprint of the mix being exported to share, for its record.
    let mut sharing_mix: Option<String> = None;
    for track in &start.arm {
        engine.send(Command::SetArm { track: *track as u8, armed: true });
    }
    // An armed track opens selected in the mixer, ready to record on.
    if let Some(&track) = start.arm.first() {
        app.selected = track;
        app.focus = app::Focus::Mixer;
    }
    if let Some(track) = start.selected {
        app.selected = track;
    }
    if let Some(text) = start.notice {
        app.info(text);
    }
    if let Some(row) = start.settings {
        app.settings = app::SettingsRow::ALL.iter().position(|r| *r == row);
    }
    // Devices to choose from in settings.
    let devices = tape_engine::list_devices().unwrap_or_default();
    let device = |d: &tape_engine::ca::DeviceInfo| app::Device { uid: d.uid.clone(), name: d.name.clone() };
    app.inputs = devices.iter().filter(|d| d.inputs > 0).map(device).collect();
    app.outputs = devices.iter().filter(|d| d.outputs > 0).map(device).collect();
    app.input_choice = cfg.input.clone();
    app.computer_input = engine.info().computer_input;
    app.output_choice = cfg.output.clone();
    // An untitled song asks for a name once its first take is done.
    let untitled = is_untitled(&engine.info().project_name);
    let mut asked_name = false;
    let mut recorded = start.recorded;
    let mut reconnect = false;
    let mut rename: Option<PathBuf> = None;
    let mut rebuffer: Option<app::AudioChange> = None;
    // Performance mode draws only when something shown changes: a key, the
    // counter's second, the transport or arming, or after a while anyway.
    let mut drawn: Option<(Look, Instant)> = None;
    let mut keyed = false;
    while !app.quit {
        // Never restart mid-take: wait until the transport is stopped.
        if engine.snapshot().transport == tape_core::TransportState::Stopped && reload() {
            reloading = true;
            break;
        }
        for notice in engine.poll() {
            app.notify(notice);
        }
        let trouble = engine.audio_trouble();
        if trouble != app.audio_trouble {
            app.audio_trouble = trouble;
            keyed = true; // draw it at once, in performance mode too
        }
        // Not while something is being typed or sent.
        let busy = upload.is_some() || removal.is_some() || app.share.is_some();
        let typing = app.naming.is_some() || app.song_name.is_some();
        if engine.wants_reopen() && !busy && !typing {
            reconnect = true;
            break;
        }
        let snap = engine.snapshot();
        for (from, remote) in remotes.update(&mut app, cfg, &snap, engine.info()) {
            let snap = engine.snapshot();
            for cmd in app.remote(from, remote, &snap) {
                engine.send(cmd);
            }
        }
        let snap = engine.snapshot();
        let meters = engine.meters();
        app.update_meters(&snap, &meters);
        let progress = engine.mixdown_progress();
        app.checking = engine.level_check_remaining();
        let (start, end) = engine.song_marks();
        app.song = app::SongView { length: ui::song_length(&snap, engine.song_length()), start, end };
        // Sharing (e s): the export's MP3 goes up on a thread of its own.
        if let Some(mp3) = engine.take_shared_mp3() {
            if let Some(server) = cfg.share.clone() {
                let info = engine.info();
                let (dir, title) = (info.project_dir.clone(), info.project_name.clone());
                let (password, mix) = (app.share_password.clone(), sharing_mix.take());
                upload = Some(share::Upload::start(server, dir, mp3, title, password, mix));
                app.share = Some(app::ShareView::Uploading);
            }
        } else if app.share == Some(app::ShareView::Mixing) && engine.export_running().is_none() {
            app.share = Some(app::ShareView::Failed("nothing was exported (see the message below)".into()));
        }
        if let Some(result) = upload.as_ref().and_then(|u| u.poll()) {
            upload = None;
            if let Ok(r) = &result {
                cfg.remember_share_password(&r.password);
            }
            app.share = Some(match result {
                Ok(r) => app::ShareView::shared(r, app::Shared::Sent),
                Err(e) => app::ShareView::Failed(e),
            });
        }
        // The links say if the song has changed since it was shared.
        if let Some(view @ app::ShareView::Done { .. }) = &mut app.share {
            view.compare(&engine.mix_fingerprint());
        }
        // Deleting the song from the share server (the share panel's d, y).
        if std::mem::take(&mut app.unshare_request) {
            let dir = engine.info().project_dir.clone();
            match (cfg.share.clone(), share::ShareRecord::load(&dir)) {
                (Some(server), Some(record)) => removal = Some(share::Removal::start(server, dir, record)),
                _ => app.share = Some(app::ShareView::DeleteFailed("this song isn't shared".into())),
            }
        }
        if let Some(result) = removal.as_ref().and_then(|r| r.poll()) {
            removal = None;
            app.share = Some(match result {
                Ok(()) => app::ShareView::Deleted,
                Err(e) => app::ShareView::DeleteFailed(e),
            });
        }
        if app.track_info {
            app.audio = std::array::from_fn(|t| engine.track_audio(t));
        }
        // The armed inputs' volumes on the audio device, read twice a second
        // (macOS's own settings can change them too), and set with [ ].
        if let Some((ch, db)) = app.input_volume_request.take() {
            engine.set_input_volume(ch, db);
            volume_read = None;
        }
        // (Not while the device is in trouble: it may take seconds to answer.)
        if app.audio_trouble.is_none() && volume_read.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
            let inputs: std::collections::BTreeSet<u16> = snap.armed_tracks().map(|t| snap.tracks[t].input).collect();
            app.input_volumes = inputs.into_iter().map(|ch| (ch, engine.input_volume(ch))).collect();
            volume_read = Some(Instant::now());
        }
        if untitled && !asked_name {
            recorded |= snap.tracks.iter().any(|t| t.recording);
            if app.audio_trouble.is_none()
                && recorded
                && snap.transport == tape_core::TransportState::Stopped
                && engine.song_length() > 0
            {
                asked_name = true;
                engine.mark_sound();
                app.ask_song_name(engine.info());
            }
        }
        app.perf = app.prefs.performance.applies(&snap);
        let look = Look::of(&snap, app.perf);
        let due = match drawn {
            Some((last, at)) if app.perf && !keyed => last != look || at.elapsed() >= Duration::from_millis(1500),
            _ => true,
        };
        if due {
            terminal.draw(|f| ui::draw(f, &app, &snap, engine.info(), progress)).map_err(|e| e.to_string())?;
            drawn = Some((look, Instant::now()));
            keyed = false;
        }

        // Keys are answered at once. Otherwise: the screen rate from the
        // settings while anything moves; unchanged frames cost the terminal
        // nothing.
        if event::poll(frame_time(&snap, &app)).map_err(|e| e.to_string())? {
            // Handle everything that queued up during the frame.
            keyed = true;
            loop {
                if let Event::Key(key) = event::read().map_err(|e| e.to_string())?
                    && key.kind == KeyEventKind::Press
                {
                    let snap = engine.snapshot();
                    for cmd in app.handle_key(key, &snap, engine.info()) {
                        if cmd == Command::Export(ExportKind::Share) {
                            // Shared before, and nothing changed: the links at once.
                            let mix = engine.mix_fingerprint();
                            let dir = &engine.info().project_dir;
                            let same = cfg
                                .share
                                .as_ref()
                                .and_then(|s| share::ShareRecord::unchanged(dir, &s.url, &app.share_password, &mix));
                            if let Some(r) = same {
                                app.share = Some(app::ShareView::shared(r, app::Shared::UpToDate));
                                continue;
                            }
                            sharing_mix = Some(mix);
                        }
                        engine.send(cmd);
                    }
                    if app.quit && (upload.is_some() || removal.is_some()) {
                        app.quit = false;
                        app.info("Wait a moment: the share server is still busy");
                    }
                    if let Some(name) = app.song_renamed.take() {
                        rename = Some(name);
                        break;
                    }
                    if let Some(change) = app.audio_change.take() {
                        rebuffer = Some(change);
                        break;
                    }
                    if let Some((track, name)) = app.renamed.take() {
                        engine.rename_track(track, &name);
                        app.names[track] = engine.track_name(track).to_string();
                    }
                    if std::mem::take(&mut app.prefs_changed) {
                        apply_prefs(&mut engine, &app.prefs);
                        cfg.prefs = app.prefs;
                        cfg.save();
                    }
                }
                if !event::poll(Duration::ZERO).map_err(|e| e.to_string())? {
                    break;
                }
            }
        }
        if rename.is_some() || rebuffer.is_some() {
            break;
        }
    }
    if rename.is_some() || rebuffer.is_some() || reconnect {
        // Open the song again as it is now (armed tracks, counter, selection).
        let snap = engine.snapshot();
        let resume = Start {
            arm: snap.armed_tracks().collect(),
            locate: Some(snap.position),
            selected: Some(app.selected),
            notice: reconnect.then(|| "Opened the audio again after it stopped. `space` plays".into()),
            settings: app.settings.map(|row| app::SettingsRow::ALL[row]),
            recorded: recorded && !asked_name,
        };
        drop(engine);
        return Ok(Outcome::Done(match (rename, rebuffer) {
            (Some(name), _) => Leave::Rename(name, resume),
            (None, Some(change)) => Leave::Reopen(change, resume),
            (None, None) => Leave::Reconnect(resume),
        }));
    }
    // Dropping the engine stops audio, finishes any take and saves the song.
    drop(engine);
    Ok(if reloading {
        Outcome::Reload
    } else if back_to_songs && !app.quit_all {
        Outcome::Done(Leave::Songs)
    } else {
        Outcome::Quit
    })
}

#[cfg(not(feature = "window"))]
fn main() {
    match run() {
        Ok(0) => {}
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("tejp: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(feature = "window")]
fn main() {
    window::main(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn song_arguments_are_names_in_the_songs_folder_or_paths() {
        let songs = Path::new("/songs");
        let at = |arg: &str| resolve_song(Path::new(arg), songs);
        assert_eq!(at("taxman"), songs.join("taxman"));
        assert_eq!(at("revolver/taxman"), songs.join("revolver/taxman"));
        for path in ["./taxman", "/x/taxman", "a/b/c", "..", "../x", "x/..", "x/"] {
            assert_eq!(at(path), Path::new(path), "{path}");
        }
    }

    #[test]
    fn untitled_songs_are_numbered_and_recognized() {
        let root = std::env::temp_dir().join(format!("tape-untitled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(untitled_dir(&root), root.join("Untitled"));
        std::fs::create_dir_all(root.join("Untitled")).unwrap();
        assert_eq!(untitled_dir(&root), root.join("Untitled 2"));
        // A song nothing was recorded in is used again; one with a take isn't.
        std::fs::write(root.join("Untitled/session.json"), "{}").unwrap();
        assert_eq!(untitled_dir(&root), root.join("Untitled"));
        assert!(is_blank_untitled(&root.join("Untitled")));
        std::fs::create_dir_all(root.join("Untitled/audio")).unwrap();
        std::fs::write(root.join("Untitled/audio/take.wav"), "").unwrap();
        assert!(!is_blank_untitled(&root.join("Untitled")));
        assert_eq!(untitled_dir(&root), root.join("Untitled 2"));
        assert!(!is_blank_untitled(&root.join("Sun rise")), "a named song isn't armed");
        assert!(is_untitled("Untitled") && is_untitled("Untitled 2"));
        assert!(!is_untitled("Untitled love song") && !is_untitled("Sun rise"));
        let _ = std::fs::remove_dir_all(root);
    }
}
