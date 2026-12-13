//! Lists which input gains macOS lets Tape change, per device and channel.
fn main() {
    for d in tape_engine::list_devices().expect("devices") {
        if d.inputs == 0 {
            continue;
        }
        println!("{} ({} inputs)", d.name, d.inputs);
        for ch in 0..d.inputs {
            match tape_engine::ca::input_gain_control(d.id, ch) {
                Some(c) => println!(
                    "  in {}: element {} {:.1}..{:.1} dB, now {:?}",
                    ch + 1,
                    c.element,
                    c.min_db,
                    c.max_db,
                    tape_engine::ca::gain_db(&c)
                ),
                None => println!("  in {}: hardware only", ch + 1),
            }
        }
    }
}
