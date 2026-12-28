//! Records the computer's own sound (a system audio tap), on real hardware:
//! cargo run -p tape-engine --example computer -- <song-folder>
//! Plays a system sound with afplay and prints the computer inputs' levels,
//! then checks that monitoring on doesn't play them back.
use std::process::Command as Shell;
use std::time::{Duration, Instant};

use tape_core::{Command, MonitorMode};
use tape_engine::{DeviceChoice, Engine, EngineOptions, Notice};

fn watch(e: &mut Engine, secs: f32) -> (f32, f32) {
    let (mut input, mut master) = (0.0f32, 0.0f32);
    let until = Instant::now() + Duration::from_secs_f32(secs);
    while Instant::now() < until {
        for n in e.poll() {
            match n {
                Notice::Info(t) => println!("  info: {t}"),
                Notice::Warn(t) => println!("  WARN: {t}"),
            }
        }
        let m = e.meters();
        input = input.max(m.input[0]).max(m.input[1]);
        master = master.max(m.master[0]).max(m.master[1]);
        std::thread::sleep(Duration::from_millis(30));
    }
    (input, master)
}

fn main() {
    let _ = tape_engine::list_devices();
    println!(
        "taps available: {}, own process object {:?}",
        tape_engine::ca::SystemTap::available(),
        tape_engine::ca::own_process_object()
    );
    let dir = std::env::args().nth(1).expect("song folder");
    let mut e = Engine::open(EngineOptions {
        project_dir: dir.into(),
        input: DeviceChoice::Default,
        output: DeviceChoice::Default,
        buffer_frames: 256,
        new_sample_rate: 48_000,
        latency_adjust_ms: 0.0,
        computer_audio: true,
        start_at: 0,
    })
    .unwrap_or_else(|err| panic!("open failed: {err}"));
    let i = e.info().clone();
    println!(
        "opened: in {} ch ({}), out {}, computer input {:?}",
        i.input_channels, i.input_name, i.output_name, i.computer_input
    );
    let c = i.computer_input.expect("no computer input");
    e.send(Command::SetInput { track: 0, channel: c });
    e.send(Command::SetInput { track: 1, channel: c + 1 });
    e.send(Command::SetArm { track: 0, armed: true });
    e.send(Command::SetArm { track: 1, armed: true });
    let (quiet, _) = watch(&mut e, 1.0);
    println!("silent computer: input peak {quiet:.4}");
    let mut player = Shell::new("afplay").args(["-v", "0.3", "/System/Library/Sounds/Submarine.aiff"]).spawn().unwrap();
    let (input, master) = watch(&mut e, 1.5);
    let _ = player.wait();
    println!("while afplay plays (monitor off): input peak {input:.4}, Tejp's output {master:.4}");
    e.send(Command::SetMonitor(MonitorMode::On));
    let mut player = Shell::new("afplay").args(["-v", "0.3", "/System/Library/Sounds/Submarine.aiff"]).spawn().unwrap();
    let (input, master) = watch(&mut e, 1.5);
    let _ = player.wait();
    println!("while afplay plays (monitor ON): input peak {input:.4}, Tejp's output {master:.4} (should be 0)");
    e.send(Command::SetMonitor(MonitorMode::Off));
    e.send(Command::SetArm { track: 0, armed: false });
    e.send(Command::SetArm { track: 1, armed: false });
    watch(&mut e, 0.2);
    drop(e);
    println!("closed ok");
}
