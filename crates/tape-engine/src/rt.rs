//! The real-time audio callback.
//!
//! Runs on Core Audio's I/O thread. Rules: no allocation, no locks, no file I/O,
//! no logging. Everything it needs is preallocated in `Rt`.

use std::ffi::c_void;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tape_core::{Command, Deck, Mixer, NUM_TRACKS, Snapshot, Source, Tape};

use crate::ca::{AudioBuffer, AudioBufferList, AudioUnit, AudioUnitRender, OSStatus};
use crate::disk::{Block, GRAIN, Grain, REC_CHUNK, RecMsg};
use crate::shared::Shared;

/// Largest block Core Audio may ask for in one callback.
pub const MAX_FRAMES: usize = 4096;

pub struct Rt {
    pub deck: Deck,
    mixer: Mixer,
    /// Tape saturation per track, on playback.
    tapes: [Tape; NUM_TRACKS],
    pub unit: AudioUnit,
    in_channels: usize,
    /// Inputs below this may be monitored; the rest (the computer's own
    /// sound) never are: it is heard already, and would play twice.
    monitored_channels: usize,
    in_bufs: Vec<Vec<f32>>,
    /// Backing store for a variable-length AudioBufferList (u64 for alignment).
    in_list: Vec<u64>,
    play_bufs: Vec<Vec<f32>>,
    silence: Vec<f32>,
    /// Stands in for the right channel on a mono output device.
    spare_out: Vec<f32>,
    play_queues: Vec<rtrb::Consumer<Block>>,
    /// Wind sound from the reader, and how far into the front grain we are.
    grains: rtrb::Consumer<Grain>,
    grain_at: usize,
    generation: [u32; NUM_TRACKS],
    pending_refresh: [bool; NUM_TRACKS],
    needs_cue: bool,
    was_rolling: bool,
    rec_active: [bool; NUM_TRACKS],
    rec_stop_pending: [bool; NUM_TRACKS],
    commands: rtrb::Consumer<Command>,
    rec_queue: rtrb::Producer<RecMsg>,
    snapshots: triple_buffer::Input<Snapshot>,
    shared: Arc<Shared>,
}

impl Rt {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        deck: Deck,
        in_channels: usize,
        monitored_channels: usize,
        play_queues: Vec<rtrb::Consumer<Block>>,
        grains: rtrb::Consumer<Grain>,
        commands: rtrb::Consumer<Command>,
        rec_queue: rtrb::Producer<RecMsg>,
        snapshots: triple_buffer::Input<Snapshot>,
        shared: Arc<Shared>,
    ) -> Self {
        let list_bytes = 8 + in_channels.max(1) * std::mem::size_of::<AudioBuffer>();
        let rate = deck.sample_rate();
        Self {
            deck,
            mixer: Mixer::new(),
            tapes: std::array::from_fn(|_| Tape::new(rate)),
            unit: ptr::null_mut(),
            in_channels,
            monitored_channels,
            in_bufs: (0..in_channels).map(|_| vec![0.0; MAX_FRAMES]).collect(),
            in_list: vec![0u64; list_bytes.div_ceil(8)],
            play_bufs: (0..NUM_TRACKS).map(|_| vec![0.0; MAX_FRAMES]).collect(),
            silence: vec![0.0; MAX_FRAMES],
            spare_out: vec![0.0; MAX_FRAMES],
            play_queues,
            grains,
            grain_at: 0,
            generation: [0; NUM_TRACKS],
            pending_refresh: [false; NUM_TRACKS],
            needs_cue: false,
            was_rolling: false,
            rec_active: [false; NUM_TRACKS],
            rec_stop_pending: [false; NUM_TRACKS],
            commands,
            rec_queue,
            snapshots,
            shared,
        }
    }

    /// Ask the reader to refill one track from the current position.
    fn cue_track(&mut self, t: usize) {
        self.generation[t] = self.generation[t].wrapping_add(1);
        self.shared.req_pos[t].store(self.deck.position, Ordering::Relaxed);
        self.shared.req_gen[t].store(self.generation[t], Ordering::Release);
        self.pending_refresh[t] = false;
    }

    fn cue_all(&mut self) {
        for t in 0..NUM_TRACKS {
            self.cue_track(t);
        }
        self.was_rolling = false;
    }

    fn all_ready(&self) -> bool {
        (0..NUM_TRACKS).all(|t| self.shared.ready_gen[t].load(Ordering::Acquire) == self.generation[t])
    }

    /// Pull input from the device into `in_bufs`.
    unsafe fn render_input(&mut self, flags: *mut u32, ts: *const c_void, frames: u32) -> bool {
        if self.in_channels == 0 {
            return false;
        }
        let list = self.in_list.as_mut_ptr() as *mut AudioBufferList;
        unsafe {
            (*list).mNumberBuffers = self.in_channels as u32;
            let first = ptr::addr_of_mut!((*list).mBuffers) as *mut AudioBuffer;
            for (i, buf) in self.in_bufs.iter_mut().enumerate() {
                *first.add(i) = AudioBuffer {
                    mNumberChannels: 1,
                    mDataByteSize: frames * 4,
                    mData: buf.as_mut_ptr() as *mut c_void,
                };
            }
            let status = AudioUnitRender(self.unit, flags, ts, 1, frames, list);
            self.shared.input_error.store(status, Ordering::Relaxed);
            status == 0
        }
    }

    /// Copy playback for track `t` at the current position into `play_bufs[t]`.
    fn pull_playback(&mut self, t: usize, n: usize) {
        let base = self.deck.position;
        let generation = self.generation[t];
        let queue = &mut self.play_queues[t];
        let out = &mut self.play_bufs[t][..n];
        let mut done = 0;
        while done < n {
            let want = base + done as u64;
            let Ok(b) = queue.peek() else {
                out[done..].fill(0.0);
                self.shared.play_underruns.fetch_add(1, Ordering::Relaxed);
                return;
            };
            if b.generation != generation || b.start + (b.data.len() as u64) <= want {
                let _ = queue.pop();
                continue;
            }
            if b.start > want {
                let gap = ((b.start - want) as usize).min(n - done);
                out[done..done + gap].fill(0.0);
                done += gap;
                continue;
            }
            let off = (want - b.start) as usize;
            let k = (b.data.len() - off).min(n - done);
            out[done..done + k].copy_from_slice(&b.data[off..off + k]);
            done += k;
            if off + k == b.data.len() {
                let _ = queue.pop();
            }
        }
    }

    /// Fill the playback buffers with wind sound (silence if none is ready).
    fn pull_wind(&mut self, n: usize) {
        let mut done = 0;
        while done < n {
            let Ok(grain) = self.grains.peek() else {
                for buf in &mut self.play_bufs {
                    buf[done..n].fill(0.0);
                }
                return;
            };
            let k = (GRAIN - self.grain_at).min(n - done);
            for (buf, data) in self.play_bufs.iter_mut().zip(&grain.data) {
                buf[done..done + k].copy_from_slice(&data[self.grain_at..self.grain_at + k]);
            }
            done += k;
            self.grain_at += k;
            if self.grain_at == GRAIN {
                let _ = self.grains.pop();
                self.grain_at = 0;
            }
        }
    }

    /// Throw away wind sound left over from the last wind.
    fn drop_wind(&mut self) {
        while self.grains.pop().is_ok() {}
        self.grain_at = 0;
    }

    /// Drop queued blocks from an old cue so the reader has room for the new one.
    fn discard_stale(&mut self) {
        for t in 0..NUM_TRACKS {
            let generation = self.generation[t];
            let queue = &mut self.play_queues[t];
            while let Ok(b) = queue.peek() {
                if b.generation == generation {
                    break;
                }
                let _ = queue.pop();
            }
        }
    }

    fn update_recording(&mut self, rolling: bool, n: usize) {
        // Tracks that start together, or join while others record, form one pass.
        let mut new_pass = !self.rec_active.iter().any(|&a| a);
        for t in 0..NUM_TRACKS {
            if self.rec_stop_pending[t] && self.rec_queue.push(RecMsg::Stop { track: t as u8 }).is_ok() {
                self.rec_stop_pending[t] = false;
            }
            let want = self.deck.should_record(t, rolling) && self.in_channels > 0;
            if want && !self.rec_active[t] && !self.rec_stop_pending[t] {
                let msg = RecMsg::Start { track: t as u8, position: self.deck.position, new_pass };
                if self.rec_queue.push(msg).is_ok() {
                    self.rec_active[t] = true;
                    new_pass = false;
                } else {
                    self.shared.rec_overruns.fetch_add(1, Ordering::Relaxed);
                }
            } else if !want && self.rec_active[t] {
                self.rec_active[t] = false;
                if self.rec_queue.push(RecMsg::Stop { track: t as u8 }).is_err() {
                    self.rec_stop_pending[t] = true;
                }
            }
            if self.rec_active[t] {
                let ch = (self.deck.tracks[t].input as usize).min(self.in_channels - 1);
                for chunk in self.in_bufs[ch][..n].chunks(REC_CHUNK) {
                    let mut data = [0.0f32; REC_CHUNK];
                    data[..chunk.len()].copy_from_slice(chunk);
                    let msg = RecMsg::Samples { track: t as u8, len: chunk.len() as u16, data };
                    if self.rec_queue.push(msg).is_err() {
                        self.shared.rec_overruns.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
    }

    unsafe fn process(&mut self, flags: *mut u32, ts: *const c_void, frames: u32, io: *mut AudioBufferList) {
        let count = self.shared.callbacks.load(Ordering::Relaxed);
        self.shared.callbacks.store(count.wrapping_add(1).max(1), Ordering::Relaxed);
        let n = frames as usize;
        let (out_l, out_r) = unsafe {
            let count = (*io).mNumberBuffers as usize;
            let first = ptr::addr_of_mut!((*io).mBuffers) as *mut AudioBuffer;
            let l = std::slice::from_raw_parts_mut((*first).mData as *mut f32, n);
            let r = if count > 1 {
                std::slice::from_raw_parts_mut((*first.add(1)).mData as *mut f32, n)
            } else {
                std::slice::from_raw_parts_mut(self.spare_out.as_mut_ptr(), n.min(MAX_FRAMES))
            };
            (l, r)
        };
        if n > MAX_FRAMES {
            out_l.fill(0.0);
            out_r.fill(0.0);
            return;
        }

        let have_input = unsafe { self.render_input(flags, ts, frames) };
        if !have_input {
            for b in &mut self.in_bufs {
                b[..n].fill(0.0);
            }
        }

        // 1. Commands from the control side.
        while let Ok(cmd) = self.commands.pop() {
            match cmd {
                Command::Refresh(t) if (t as usize) < NUM_TRACKS => self.pending_refresh[t as usize] = true,
                other => {
                    self.deck.handle(&other);
                }
            }
        }
        if self.deck.take_jump() {
            self.needs_cue = true;
        }

        // 2. Transport.
        let state = self.deck.state;
        if !state.is_winding() {
            if self.needs_cue {
                self.needs_cue = false;
                self.cue_all();
            }
            if !state.wants_roll() {
                for t in 0..NUM_TRACKS {
                    if self.pending_refresh[t] {
                        self.cue_track(t);
                    }
                }
            }
        }
        self.discard_stale();

        let rolling = state.wants_roll() && (self.was_rolling || self.all_ready());
        self.was_rolling = rolling;

        // 3. Playback; while winding, the wind sound instead.
        if state.is_winding() {
            self.pull_wind(n);
        } else {
            self.drop_wind();
            for t in 0..NUM_TRACKS {
                if rolling {
                    self.pull_playback(t, n);
                    // Through the tape, before the fader: how hard a take hit
                    // the tape depends on its recorded level, not the mix.
                    self.tapes[t].process(self.deck.tape, &mut self.play_bufs[t][..n]);
                } else {
                    self.play_bufs[t][..n].fill(0.0);
                    self.tapes[t].reset();
                }
            }
        }

        // 4. Recording and input meters.
        self.update_recording(rolling, n);
        if self.in_channels > 0 {
            for t in 0..NUM_TRACKS {
                if self.deck.tracks[t].armed {
                    let ch = (self.deck.tracks[t].input as usize).min(self.in_channels - 1);
                    let peak = self.in_bufs[ch][..n].iter().fold(0.0f32, |m, s| m.max(s.abs()));
                    Shared::bump_peak(&self.shared.input_peak[t], peak);
                    Shared::bump_peak(&self.shared.check_peak[t], peak);
                }
            }
        }

        // 5. Mix: tape, the input (monitoring on) or, for a track recording
        // with monitoring off, silence.
        {
            let mut sources: [&[f32]; NUM_TRACKS] = [&self.silence[..n]; NUM_TRACKS];
            for (t, src) in sources.iter_mut().enumerate() {
                *src = match self.deck.source(t, rolling) {
                    Source::Tape => &self.play_bufs[t][..n],
                    Source::Input if self.in_channels > 0 => {
                        let ch = (self.deck.tracks[t].input as usize).min(self.in_channels - 1);
                        if ch < self.monitored_channels { &self.in_bufs[ch][..n] } else { &self.silence[..n] }
                    }
                    Source::Input | Source::Silence => &self.silence[..n],
                };
            }
            self.mixer.process(&self.deck.tracks, self.deck.master_db, &sources, out_l, &mut out_r[..n]);

            // Channel meters: post-fader, pre-pan.
            let levels = tape_core::mixer::fader_levels(&self.deck.tracks);
            for (t, src) in sources.iter().enumerate() {
                if levels[t] > 0.0 {
                    let peak = src.iter().fold(0.0f32, |m, s| m.max(s.abs()));
                    Shared::bump_peak(&self.shared.track_peak[t], peak * levels[t]);
                }
            }
        }
        let peak = |buf: &[f32]| buf.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        Shared::bump_peak(&self.shared.master_peak[0], peak(out_l));
        Shared::bump_peak(&self.shared.master_peak[1], peak(&out_r[..n]));

        // 6. Move the tape.
        if state.is_winding() {
            let before = self.deck.position;
            self.deck.wind(frames);
            let speed = (self.deck.position as f64 - before as f64) / frames.max(1) as f64;
            self.shared.wind_pos.store(self.deck.position, Ordering::Relaxed);
            self.shared.wind_scrub.store(self.deck.scrubbing(), Ordering::Relaxed);
            self.shared.wind_speed.store((speed as f32).to_bits(), Ordering::Release);
        } else {
            self.shared.wind_speed.store(0, Ordering::Release);
        }
        if rolling && !state.is_winding() {
            self.deck.advance(frames);
        }

        self.snapshots.write(self.deck.snapshot(rolling, self.rec_active));
    }
}

/// Core Audio render callback. `ref_con` points at the engine's `Rt`.
pub unsafe extern "C" fn render(
    ref_con: *mut c_void,
    flags: *mut u32,
    ts: *const c_void,
    _bus: u32,
    frames: u32,
    io: *mut AudioBufferList,
) -> OSStatus {
    let rt = unsafe { &mut *(ref_con as *mut Rt) };
    unsafe { rt.process(flags, ts, frames, io) };
    0
}
