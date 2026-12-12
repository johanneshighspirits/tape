//! Tape: an 8-track tape recorder in the terminal.

mod app;
mod config;
mod font;
mod ui;

use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use tape_engine::{DeviceChoice, Engine, EngineOptions};

use crate::app::App;
use crate::config::Config;

#[derive(Parser)]
#[command(name = "tape", version, about = "An 8-track tape recorder for the terminal")]
struct Cli {
    /// Song folder to open, or create if it does not exist.
    #[arg(required_unless_present = "list_devices")]
    song: Option<PathBuf>,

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

    /// Extra latency compensation in milliseconds (positive moves overdubs earlier).
    #[arg(long, value_name = "MS", allow_hyphen_values = true)]
    latency_adjust: Option<f32>,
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
    println!("\nUse: tape <song> --input <# or name> --output <# or name>");
    Ok(())
}

fn run() -> Result<(), String> {
    let cli = Cli::parse();
    if cli.list_devices {
        return list_devices();
    }
    let song = cli.song.expect("clap requires it");

    // Device choices are remembered between runs; flags override and are saved.
    let mut cfg = Config::load();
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

    let engine = Engine::open(EngineOptions {
        project_dir: song,
        input: choice(&cfg.input),
        output: choice(&cfg.output),
        buffer_frames: cfg.buffer,
        new_sample_rate: cli.rate,
        latency_adjust_ms: cfg.latency_adjust_ms,
    })?;
    cfg.save();

    let mut terminal = ratatui::init();
    let result = ui_loop(&mut terminal, engine);
    ratatui::restore();
    result
}

fn ui_loop(terminal: &mut ratatui::DefaultTerminal, mut engine: Engine) -> Result<(), String> {
    let mut app = App::new();
    let frame_time = Duration::from_millis(33);
    while !app.quit {
        for notice in engine.poll() {
            app.notify(notice);
        }
        let snap = engine.snapshot();
        let meters = engine.meters();
        app.update_meters(&snap, &meters);
        let progress = engine.mixdown_progress();
        terminal
            .draw(|f| ui::draw(f, &app, &snap, engine.info(), progress))
            .map_err(|e| e.to_string())?;

        if event::poll(frame_time).map_err(|e| e.to_string())? {
            // Handle everything that queued up during the frame.
            loop {
                if let Event::Key(key) = event::read().map_err(|e| e.to_string())?
                    && key.kind == KeyEventKind::Press
                {
                    let snap = engine.snapshot();
                    for cmd in app.handle_key(key, &snap, engine.info()) {
                        engine.send(cmd);
                    }
                }
                if !event::poll(Duration::ZERO).map_err(|e| e.to_string())? {
                    break;
                }
            }
        }
    }
    // Dropping the engine stops audio, finishes any take and saves the song.
    drop(engine);
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("tape: {e}");
        std::process::exit(1);
    }
}
