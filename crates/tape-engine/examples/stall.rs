//! The audio device stops in the middle of a take, on real audio hardware:
//! cargo run -p tape-engine --example stall -- <new-song-folder>
use std::time::{Duration, Instant};

use tape_core::{Command, TransportState};
use tape_engine::{DeviceChoice, Engine, EngineOptions};

fn wait(engine: &mut Engine, secs: f32) {
    let until = Instant::now() + Duration::from_secs_f32(secs);
    while Instant::now() < until {
        for n in engine.poll() {
            println!("  {n:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn main() {
    let dir = std::env::args().nth(1).expect("song folder");
    let mut e = Engine::open(EngineOptions {
        project_dir: dir.into(),
        input: DeviceChoice::Default,
        output: DeviceChoice::Default,
        buffer_frames: 128,
        new_sample_rate: 48_000,
        latency_adjust_ms: 0.0,
        computer_audio: false,
        start_at: 0,
    })
    .unwrap_or_else(|err| panic!("open failed: {err}"));
    e.send(Command::SetMasterVolume(-60.0));
    e.send(Command::SetArm { track: 0, armed: true });
    e.send(Command::Record);
    wait(&mut e, 2.0);
    assert_eq!(e.snapshot().transport, TransportState::Recording);
    assert_eq!(e.audio_trouble(), None);

    e.simulate_stall(true);
    wait(&mut e, 1.5);
    println!("stalled: {:?}", e.audio_trouble());
    assert!(e.audio_trouble().is_some_and(|t| t.contains("take is saved")));
    assert_eq!(e.snapshot().transport, TransportState::Stopped);
    let saved = e.song_length();
    println!("saved {:.2} s before the device is back", saved as f64 / 48_000.0);
    assert!(saved > 48_000);
    e.send(Command::Play); // must not start by itself later

    e.simulate_stall(false);
    wait(&mut e, 2.0);
    let s = e.snapshot();
    println!("back: trouble={:?} transport={:?}", e.audio_trouble(), s.transport);
    assert_eq!(e.audio_trouble(), None);
    assert_eq!(s.transport, TransportState::Stopped);
    assert_eq!(e.song_length(), saved, "nothing recorded after the gap");

    e.send(Command::ReturnToZero);
    wait(&mut e, 0.5);
    e.send(Command::Play);
    wait(&mut e, 1.0);
    assert!(e.snapshot().rolling, "plays again");
    println!("ok");
}
