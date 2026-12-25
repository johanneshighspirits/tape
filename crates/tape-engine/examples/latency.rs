//! Print the latency figures Core Audio reports for every device.
use tape_engine::ca::*;
fn main() {
    for d in list_devices().unwrap() {
        let i = direction_latency(d.id, kAudioObjectPropertyScopeInput);
        let o = direction_latency(d.id, kAudioObjectPropertyScopeOutput);
        println!("{:<28} in {:>5}  out {:>5}  rate {}", d.name, i, o, sample_rate(d.id).unwrap_or(0.0));
    }
    let (inp, out) = (default_input().unwrap(), default_output().unwrap());
    let (a, b) = (device_info(inp).unwrap(), device_info(out).unwrap());
    let agg = create_aggregate(&a, &b, Master::Output, None).unwrap();
    println!(
        "aggregate in {}  out {}",
        direction_latency(agg, kAudioObjectPropertyScopeInput),
        direction_latency(agg, kAudioObjectPropertyScopeOutput)
    );
    destroy_aggregate(agg);
}
