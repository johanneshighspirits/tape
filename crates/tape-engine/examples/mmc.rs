//! Send MIDI Machine Control to a running Tape, without MIDI hardware: makes
//! a virtual MIDI source "Tape MMC test", waits for Tape to connect, sends.
//!
//!   cargo run -p tape-engine --example mmc -- play
//!   cargo run -p tape-engine --example mmc -- stop | pause | rew | ff | rec | punch-out
//!   cargo run -p tape-engine --example mmc -- locate 1:30     (m:ss, or h:mm:ss)
//!   cargo run -p tape-engine --example mmc -- point 2         (locate point 1–4)

use std::time::Duration;

use tape_engine::midi::VirtualSource;

fn command(args: &[String]) -> Result<Vec<u8>, String> {
    let one = |b: u8| Ok(vec![b]);
    match args.first().map(String::as_str) {
        Some("stop") => one(0x01),
        Some("play") => one(0x02),
        Some("ff") => one(0x04),
        Some("rew") => one(0x05),
        Some("rec") => one(0x06),
        Some("punch-out") => one(0x07),
        Some("pause") => one(0x09),
        Some("locate") => {
            let text = args.get(1).ok_or("locate needs a time, like 1:30")?;
            let parts: Vec<u8> =
                text.split(':').map(|p| p.parse().map_err(|_| format!("bad time {text}"))).collect::<Result<_, _>>()?;
            let (h, m, s) = match parts[..] {
                [m, s] => (0, m, s),
                [h, m, s] => (h, m, s),
                _ => return Err(format!("bad time {text}")),
            };
            // 25 fps (type 1 in the hours byte), no frames.
            Ok(vec![0x44, 0x06, 0x01, 0b0010_0000 | h, m, s, 0, 0])
        }
        Some("point") => {
            let n: u8 = args.get(1).and_then(|n| n.parse().ok()).filter(|n| (1..=4).contains(n)).ok_or("point 1–4")?;
            Ok(vec![0x44, 0x02, 0x00, 0x08 + n - 1])
        }
        _ => Err("usage: mmc play|stop|pause|rew|ff|rec|punch-out|locate m:ss|point n".into()),
    }
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = command(&args)?;
    let source = VirtualSource::new("Tape MMC test")?;
    // Give Tape a moment to see the new source and connect to it.
    std::thread::sleep(Duration::from_millis(1500));
    let mut msg = vec![0xF0, 0x7F, 0x7F, 0x06];
    msg.extend(cmd);
    msg.push(0xF7);
    source.send(&msg)?;
    println!("sent {}", msg.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "));
    std::thread::sleep(Duration::from_millis(300));
    Ok(())
}
