//! Headless smoke test on real audio hardware:
//! cargo run -p tape-engine --example smoke -- <song-folder>
use std::time::{Duration, Instant};

use tape_core::{Command, TransportState};
use tape_engine::{DeviceChoice, Engine, EngineOptions, Notice};

fn wait(engine: &mut Engine, secs: f32) {
    let until = Instant::now() + Duration::from_secs_f32(secs);
    while Instant::now() < until {
        for n in engine.poll() {
            match n {
                Notice::Info(t) => println!("  info: {t}"),
                Notice::Warn(t) => println!("  WARN: {t}"),
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn main() {
    let dir = std::env::args().nth(1).expect("song folder");
    let open = |start_at| {
        Engine::open(EngineOptions {
            project_dir: dir.clone().into(),
            input: DeviceChoice::Default,
            output: DeviceChoice::Default,
            buffer_frames: 128,
            new_sample_rate: 48_000,
            latency_adjust_ms: 0.0,
            computer_audio: std::env::args().any(|a| a == "--computer"),
            start_at,
        })
        .unwrap_or_else(|err| panic!("open failed: {err}"))
    };
    let mut e = open(0);
    let i = e.info().clone();
    println!(
        "opened: {} Hz, buf {}, in {} ch, latency {} frames ({:.1} ms)",
        i.sample_rate,
        i.buffer_frames,
        i.input_channels,
        i.latency_frames,
        i.latency_ms()
    );

    // Mute everything so the test is silent on the speakers.
    e.send(Command::SetMasterVolume(-60.0));
    e.send(Command::SetArm { track: 2, armed: true });
    e.send(Command::Record);
    wait(&mut e, 2.0);
    let s = e.snapshot();
    println!(
        "recording: transport={:?} rolling={} pos={} rec_t3={}",
        s.transport, s.rolling, s.position, s.tracks[2].recording
    );
    assert_eq!(s.transport, TransportState::Recording);
    assert!(s.rolling && s.tracks[2].recording);
    e.send(Command::Stop);
    wait(&mut e, 0.5);

    e.send(Command::SetArm { track: 2, armed: false });
    e.send(Command::ReturnToZero);
    e.send(Command::Play);
    wait(&mut e, 1.0);
    let s = e.snapshot();
    println!("playing: pos={} ({:.2}s) rolling={}", s.position, s.position as f64 / 48_000.0, s.rolling);
    assert!(s.rolling && s.position > 30_000);

    e.send(Command::FastForward);
    wait(&mut e, 1.0);
    let s = e.snapshot();
    println!("winding: {:?} pos={:.1}s", s.transport, s.position as f64 / 48_000.0);
    e.send(Command::Stop);
    e.send(Command::StoreLocate(0));
    e.send(Command::Export(tape_core::ExportKind::MixAndMp3));
    wait(&mut e, 1.5);
    e.send(Command::UndoLastTake);
    wait(&mut e, 0.3);
    e.send(Command::SetMasterVolume(0.0));
    wait(&mut e, 1.2);
    drop(e);
    println!("closed ok");

    // Opened again further on: there at once, without winding.
    let at = 48_000 * 10;
    let mut e = open(at);
    let until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < until {
        let s = e.snapshot();
        assert_eq!((s.transport, s.position), (TransportState::Stopped, at));
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("reopened at {:.1}s, standing still", at as f64 / 48_000.0);
}
