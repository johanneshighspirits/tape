//! What every input of a device hears, on real audio hardware:
//! cargo run -p tape-engine --example inputs -- <new-song-folder> <device> <rate> [--computer]
//! Prints each input's peak: a live analogue input is never exactly 0.
use std::time::{Duration, Instant};

use tape_core::{Command, NUM_TRACKS};
use tape_engine::{DeviceChoice, Engine, EngineOptions};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let device = DeviceChoice::Named(args[2].clone());
    let mut e = Engine::open(EngineOptions {
        project_dir: args[1].clone().into(),
        input: device.clone(),
        output: device,
        buffer_frames: 1024,
        new_sample_rate: args[3].parse().expect("rate"),
        latency_adjust_ms: 0.0,
        computer_audio: args.iter().any(|a| a == "--computer"),
        start_at: 0,
    })
    .unwrap_or_else(|err| panic!("open failed: {err}"));
    let i = e.info().clone();
    println!(
        "{} Hz, in {} ch, buf {}, computer {:?}",
        i.sample_rate, i.input_channels, i.buffer_frames, i.computer_input
    );
    e.send(Command::SetMasterVolume(-60.0));
    let channels: Vec<u16> = (0..i.input_channels as u16).collect();
    for group in channels.chunks(NUM_TRACKS) {
        for (t, &channel) in group.iter().enumerate() {
            e.send(Command::SetInput { track: t as u8, channel });
            e.send(Command::SetArm { track: t as u8, armed: true });
        }
        std::thread::sleep(Duration::from_millis(500));
        e.meters();
        let mut peak = [0.0f32; NUM_TRACKS];
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            for n in e.poll() {
                println!("  {n:?}");
            }
            let m = e.meters();
            for (p, v) in peak.iter_mut().zip(m.input) {
                *p = p.max(v);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        for (t, ch) in group.iter().enumerate() {
            println!("  input {:>2}: {:.7}", ch + 1, peak[t]);
        }
    }
}
