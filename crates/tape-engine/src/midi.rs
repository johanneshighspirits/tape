//! MIDI input for remote control: MIDI Machine Control (MMC) from every MIDI
//! source, such as an audio interface's MIDI in.
//!
//! Minimal hand-written CoreMIDI bindings, like `ca.rs`: only calls that exist
//! since Mac OS X 10.0, so this also runs on Yosemite (the Rust MIDI crates may
//! use newer calls). A thread of its own runs a CoreMIDI client with a run
//! loop, so it hears when devices come and go and reconnects. Incoming bytes
//! are read on CoreMIDI's thread and queued for the UI to collect.
//!
//! The first CoreMIDI client in a process can take seconds to connect to the
//! MIDI server, so starting never waits for it: until then there are simply
//! no sources. Keep one input for the life of the app.

#![allow(non_upper_case_globals, non_snake_case)]

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use core_foundation::base::TCFType;
use core_foundation::runloop::CFRunLoop;
use core_foundation::string::{CFString, CFStringRef};
use tape_core::mmc::{Mmc, MmcReader};

type OSStatus = i32;
type MIDIObjectRef = u32;
type MIDIClientRef = MIDIObjectRef;
type MIDIPortRef = MIDIObjectRef;
type MIDIEndpointRef = MIDIObjectRef;

/// `MIDIPacketList`: a u32 count, then packets of (u64 timestamp, u16 length,
/// bytes), packed to 4 bytes. Only read through raw pointers.
#[repr(C)]
struct MIDIPacketList {
    num_packets: u32,
}

#[repr(C)]
struct MIDINotification {
    message_id: i32,
    message_size: u32,
}

const kMIDIMsgSetupChanged: i32 = 1;

type MIDIReadProc = extern "C" fn(*const MIDIPacketList, *mut c_void, *mut c_void);
type MIDINotifyProc = extern "C" fn(*const MIDINotification, *mut c_void);

#[link(name = "CoreMIDI", kind = "framework")]
unsafe extern "C" {
    static kMIDIPropertyDisplayName: CFStringRef;
    fn MIDIClientCreate(
        name: CFStringRef,
        notify: Option<MIDINotifyProc>,
        refcon: *mut c_void,
        out: *mut MIDIClientRef,
    ) -> OSStatus;
    fn MIDIClientDispose(client: MIDIClientRef) -> OSStatus;
    fn MIDIInputPortCreate(
        client: MIDIClientRef,
        name: CFStringRef,
        read: MIDIReadProc,
        refcon: *mut c_void,
        out: *mut MIDIPortRef,
    ) -> OSStatus;
    fn MIDIPortDispose(port: MIDIPortRef) -> OSStatus;
    fn MIDIGetNumberOfSources() -> usize;
    fn MIDIGetSource(index: usize) -> MIDIEndpointRef;
    fn MIDIPortConnectSource(port: MIDIPortRef, source: MIDIEndpointRef, refcon: *mut c_void) -> OSStatus;
    fn MIDIPortDisconnectSource(port: MIDIPortRef, source: MIDIEndpointRef) -> OSStatus;
    fn MIDIObjectGetStringProperty(obj: MIDIObjectRef, property: CFStringRef, out: *mut CFStringRef) -> OSStatus;
    fn MIDISourceCreate(client: MIDIClientRef, name: CFStringRef, out: *mut MIDIEndpointRef) -> OSStatus;
    fn MIDIReceived(source: MIDIEndpointRef, packets: *const MIDIPacketList) -> OSStatus;
    fn MIDIEndpointDispose(endpoint: MIDIEndpointRef) -> OSStatus;
}

/// Commands not collected yet are dropped past this many.
const QUEUE_MAX: usize = 64;

struct State {
    port: AtomicU32,
    /// One reader per source, so split SysEx from two sources can't mix.
    readers: Mutex<HashMap<MIDIEndpointRef, MmcReader>>,
    events: Mutex<VecDeque<Mmc>>,
    /// Sources connected now, with their names.
    sources: Mutex<Vec<(MIDIEndpointRef, String)>>,
    /// Set by the thread once it runs its loop; cleared when it ends.
    run_loop: Mutex<Option<CFRunLoop>>,
    /// Why MIDI could not start, if it couldn't.
    error: Mutex<Option<String>>,
    quit: AtomicBool,
}

/// Listens for MMC on all MIDI sources until dropped.
pub struct MidiInput {
    state: Arc<State>,
    thread: Option<JoinHandle<()>>,
}

fn name_of(obj: MIDIObjectRef) -> String {
    let mut s: CFStringRef = std::ptr::null();
    // SAFETY: CoreMIDI fills `s` with a +1 CFString on success.
    if unsafe { MIDIObjectGetStringProperty(obj, kMIDIPropertyDisplayName, &mut s) } == 0 && !s.is_null() {
        unsafe { CFString::wrap_under_create_rule(s) }.to_string()
    } else {
        "MIDI".into()
    }
}

/// Walk a packet list, handing each packet's bytes to `f`.
///
/// # Safety
/// `list` must point to a valid `MIDIPacketList` from CoreMIDI.
unsafe fn for_each_packet(list: *const MIDIPacketList, mut f: impl FnMut(&[u8])) {
    unsafe {
        let count = std::ptr::read_unaligned(list as *const u32);
        let mut p = (list as *const u8).add(4);
        for _ in 0..count {
            let len = std::ptr::read_unaligned(p.add(8) as *const u16) as usize;
            let data = p.add(10);
            f(std::slice::from_raw_parts(data, len));
            let next = data.add(len);
            // MIDIPacketNext: on ARM the next packet starts 4-aligned.
            p = if cfg!(target_arch = "aarch64") { ((next as usize + 3) & !3) as *const u8 } else { next };
        }
    }
}

extern "C" fn read_proc(list: *const MIDIPacketList, refcon: *mut c_void, src: *mut c_void) {
    // SAFETY: refcon is the `State` the input keeps alive while the port exists.
    let state = unsafe { &*(refcon as *const State) };
    let mut found = Vec::new();
    {
        let mut readers = state.readers.lock().unwrap_or_else(|e| e.into_inner());
        let reader = readers.entry(src as usize as MIDIEndpointRef).or_default();
        unsafe { for_each_packet(list, |bytes| reader.feed(bytes, &mut found)) };
    }
    if !found.is_empty() {
        let mut events = state.events.lock().unwrap_or_else(|e| e.into_inner());
        for e in found {
            if events.len() < QUEUE_MAX {
                events.push_back(e);
            }
        }
    }
}

extern "C" fn notify_proc(msg: *const MIDINotification, refcon: *mut c_void) {
    // SAFETY: as in `read_proc`; `msg` is valid for this call.
    let state = unsafe { &*(refcon as *const State) };
    if unsafe { (*msg).message_id } == kMIDIMsgSetupChanged {
        reconnect(state);
    }
}

/// Connect the port to every source there is now (and let go of the rest).
fn reconnect(state: &State) {
    let port = state.port.load(Ordering::Acquire);
    if port == 0 {
        return;
    }
    let mut sources = state.sources.lock().unwrap_or_else(|e| e.into_inner());
    for (src, _) in sources.drain(..) {
        unsafe { MIDIPortDisconnectSource(port, src) };
    }
    for i in 0..unsafe { MIDIGetNumberOfSources() } {
        let src = unsafe { MIDIGetSource(i) };
        if src != 0 && unsafe { MIDIPortConnectSource(port, src, src as usize as *mut c_void) } == 0 {
            sources.push((src, name_of(src)));
        }
    }
    state.readers.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

impl MidiInput {
    /// Start listening. Returns at once; MIDI connects in the background.
    pub fn start() -> Self {
        let state = Arc::new(State {
            port: AtomicU32::new(0),
            readers: Mutex::new(HashMap::new()),
            events: Mutex::new(VecDeque::new()),
            sources: Mutex::new(Vec::new()),
            run_loop: Mutex::new(None),
            error: Mutex::new(None),
            quit: AtomicBool::new(false),
        });
        let st = state.clone();
        let thread = std::thread::Builder::new().name("tape-midi".into()).spawn(move || run(st));
        match thread {
            Ok(thread) => MidiInput { state, thread: Some(thread) },
            Err(e) => {
                *state.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                MidiInput { state, thread: None }
            }
        }
    }

    /// MMC commands received since the last call.
    pub fn take(&self) -> Vec<Mmc> {
        self.state.events.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect()
    }

    /// Names of the MIDI sources listened to.
    pub fn sources(&self) -> Vec<String> {
        self.state.sources.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(_, n)| n.clone()).collect()
    }

    /// Why MIDI is not working, if it isn't.
    pub fn error(&self) -> Option<String> {
        self.state.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The MIDI thread: a client and input port, then the run loop until stopped.
fn run(st: Arc<State>) {
    let fail = |msg: String| *st.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
    let refcon = Arc::as_ptr(&st) as *mut c_void;
    let name = CFString::new("Tape");
    let mut client = 0;
    let status = unsafe { MIDIClientCreate(name.as_concrete_TypeRef(), Some(notify_proc), refcon, &mut client) };
    if status != 0 {
        return fail(format!("MIDI is not available (error {status})"));
    }
    let port_name = CFString::new("Tape remote");
    let mut port = 0;
    let status = unsafe { MIDIInputPortCreate(client, port_name.as_concrete_TypeRef(), read_proc, refcon, &mut port) };
    if status != 0 {
        unsafe { MIDIClientDispose(client) };
        return fail(format!("MIDI input failed (error {status})"));
    }
    st.port.store(port, Ordering::Release);
    reconnect(&st);
    *st.run_loop.lock().unwrap_or_else(|e| e.into_inner()) = Some(CFRunLoop::get_current());
    // Notifications (devices added or removed) arrive on this run loop; it
    // sleeps until one does or until stopped (Drop keeps stopping it until
    // this thread ends, so a stop just before the loop starts isn't lost).
    while !st.quit.load(Ordering::Acquire) {
        CFRunLoop::run_in_mode(
            unsafe { core_foundation::runloop::kCFRunLoopDefaultMode },
            std::time::Duration::from_secs(3600),
            false,
        );
    }
    st.run_loop.lock().unwrap_or_else(|e| e.into_inner()).take();
    st.port.store(0, Ordering::Release);
    unsafe {
        MIDIPortDispose(port);
        MIDIClientDispose(client);
    }
}

impl Drop for MidiInput {
    fn drop(&mut self) {
        self.state.quit.store(true, Ordering::Release);
        let running = self.state.run_loop.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // Running: stop the loop until the thread ends (quick). Still
        // connecting: don't wait for it; it ends on its own once it sees `quit`.
        if let (Some(run_loop), Some(thread)) = (running, self.thread.take()) {
            while !thread.is_finished() {
                run_loop.stop();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let _ = thread.join();
        }
    }
}

/// A MIDI source of our own that other apps (and Tape) see like a device: for
/// testing remote control without hardware.
pub struct VirtualSource {
    client: MIDIClientRef,
    source: MIDIEndpointRef,
}

impl VirtualSource {
    pub fn new(name: &str) -> Result<Self, String> {
        let cf = CFString::new(name);
        let mut client = 0;
        let status = unsafe { MIDIClientCreate(cf.as_concrete_TypeRef(), None, std::ptr::null_mut(), &mut client) };
        if status != 0 {
            return Err(format!("MIDI is not available (error {status})"));
        }
        let mut source = 0;
        let status = unsafe { MIDISourceCreate(client, cf.as_concrete_TypeRef(), &mut source) };
        if status != 0 {
            unsafe { MIDIClientDispose(client) };
            return Err(format!("could not make a MIDI source (error {status})"));
        }
        Ok(VirtualSource { client, source })
    }

    /// Send bytes (one MIDI message or SysEx, at most 256 bytes) from the source.
    pub fn send(&self, bytes: &[u8]) -> Result<(), String> {
        let len = bytes.len().min(256);
        // u32 count, u64 timestamp (0: now), u16 length, the bytes.
        let mut buf = [0u8; 4 + 8 + 2 + 256 + 4];
        buf[..4].copy_from_slice(&1u32.to_ne_bytes());
        buf[12..14].copy_from_slice(&(len as u16).to_ne_bytes());
        buf[14..14 + len].copy_from_slice(&bytes[..len]);
        let status = unsafe { MIDIReceived(self.source, buf.as_ptr() as *const MIDIPacketList) };
        if status == 0 { Ok(()) } else { Err(format!("MIDI send failed (error {status})")) }
    }
}

impl Drop for VirtualSource {
    fn drop(&mut self) {
        unsafe {
            MIDIEndpointDispose(self.source);
            MIDIClientDispose(self.client);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> Option<T> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            if let Some(v) = f() {
                return Some(v);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    #[test]
    fn hears_mmc_from_a_source_that_appears_later() {
        let input = MidiInput::start();
        let name = format!("Tape test {}", std::process::id());
        let source = VirtualSource::new(&name).unwrap();
        // The new source is noticed and connected.
        wait_for(|| input.sources().contains(&name).then_some(())).expect("connects to the new source");
        source.send(&[0xF0, 0x7F, 0x7F, 0x06, 0x02, 0xF7]).unwrap();
        source.send(&[0x90, 60, 100]).unwrap(); // a note: ignored
        let got = wait_for(|| {
            let e = input.take();
            (!e.is_empty()).then_some(e)
        });
        assert_eq!(got, Some(vec![Mmc::Play]));
        drop(source);
        drop(input);
    }
}
