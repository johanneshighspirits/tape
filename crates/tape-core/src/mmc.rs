//! MIDI Machine Control (MMC): the MIDI standard for remote-controlling tape
//! machines. Messages are System Exclusive:
//!
//! ```text
//! F0 7F <device> 06 <command> [<command> ...] F7
//! ```
//!
//! Commands 01–3F are one byte; 40–77 are followed by a byte count and that
//! many data bytes. Every device ID is accepted (7F is "all call").

/// A machine command Tape acts on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mmc {
    Stop,
    Play,
    /// Play once a locate in progress has finished (Tape: the same as play).
    DeferredPlay,
    FastForward,
    Rewind,
    /// Punch in (from stop: record + play).
    RecordStrobe,
    /// Punch out, keep playing.
    RecordExit,
    Pause,
    /// Go to a time code position.
    Locate(MmcTime),
    /// Go to a stored position: general-purpose register GP0–GP7 (0–7).
    LocateRegister(u8),
    /// Store the current position in register GP0–GP7 (0–7): MOVE from the
    /// selected time code (where the machine is) into the register.
    StoreRegister(u8),
    /// Arm (record ready) or disarm track 1–8 (0–7).
    Arm {
        track: u8,
        on: bool,
    },
    /// Solo or unsolo track 1–8 (0–7). Not MMC, which has no solo: tejp's
    /// own message, read along with it (see `parse`).
    Solo {
        track: u8,
        on: bool,
    },
    /// Mute or unmute track 1–8 (0–7).
    Mute {
        track: u8,
        on: bool,
    },
}

/// A standard MMC time: hours, minutes, seconds, frames and 1/100 frames at
/// the frame rate the message says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MmcTime {
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
    pub frames: u8,
    pub subframes: u8,
    pub fps: f64,
}

impl MmcTime {
    /// From the five standard-time bytes `hr mn sc fr ff`.
    fn from_bytes(b: &[u8]) -> Option<Self> {
        let [hr, mn, sc, fr, ff] = *b else { return None };
        let fps = match (hr >> 5) & 0b11 {
            0 => 24.0,
            1 => 25.0,
            2 => 29.97,
            _ => 30.0,
        };
        Some(MmcTime {
            hours: hr & 0x1F,
            minutes: mn & 0x3F,
            seconds: sc & 0x3F,
            frames: fr & 0x1F,
            subframes: ff & 0x7F,
            fps,
        })
    }

    pub fn seconds(&self) -> f64 {
        self.hours as f64 * 3600.0
            + self.minutes as f64 * 60.0
            + self.seconds as f64
            + (self.frames as f64 + self.subframes as f64 / 100.0) / self.fps
    }

    /// The tape position, in frames at `sample_rate`.
    pub fn to_frames(&self, sample_rate: u32) -> u64 {
        (self.seconds() * sample_rate as f64).round() as u64
    }
}

const WRITE: u8 = 0x40;
const MASKED_WRITE: u8 = 0x41;
const LOCATE: u8 = 0x44;
const MOVE: u8 = 0x4C;
/// The field that holds the machine's current position.
const SELECTED_TIME_CODE: u8 = 0x01;
const LOCATE_FIELD: u8 = 0x00;
const LOCATE_TARGET: u8 = 0x01;
/// Field names of the general-purpose registers GP0–GP7.
const GP0: u8 = 0x08;
const GP7: u8 = 0x0F;
/// Track bitmap registers.
const RECORD_READY: u8 = 0x4F;
const TRACK_MUTE: u8 = 0x62;
/// Tejp's tracks.
const TRACKS: u8 = 8;

/// Where track `t` (0-based) is in a standard MMC track bitmap: byte 0 holds
/// video, a reserved bit, time code and aux tracks A and B in bits 0–4, then
/// tracks 1 and 2; each byte after holds 7 more tracks.
fn track_bit(t: u8) -> (usize, u8) {
    let n = t as usize + 5;
    (n / 7, 1 << (n % 7))
}

/// The arm or mute command for a track bitmap register.
fn track_cmd(register: u8, track: u8, on: bool) -> Option<Mmc> {
    match register {
        RECORD_READY => Some(Mmc::Arm { track, on }),
        TRACK_MUTE => Some(Mmc::Mute { track, on }),
        _ => None,
    }
}

/// The commands in one complete SysEx message (`F0 … F7`). Anything that is
/// not MMC, or that Tape does not use, gives nothing.
///
/// Also reads tejp's own solo message, which the hardware remote sends: MMC
/// has none. `F0 7D 'T' 'J' 01 02 <track 0–7> <on 0/1> F7` (7D is MIDI's
/// non-commercial ID, 'T' 'J' tejp, version 1, message 2: solo).
pub fn parse(msg: &[u8]) -> Vec<Mmc> {
    let mut out = Vec::new();
    if let [0xF0, 0x7D, b'T', b'J', 0x01, 0x02, track, on, 0xF7] = *msg {
        if track < TRACKS {
            out.push(Mmc::Solo { track, on: on != 0 });
        }
        return out;
    }
    let body = match msg {
        [0xF0, 0x7F, _device, 0x06, rest @ ..] => rest,
        _ => return out,
    };
    let body = body.strip_suffix(&[0xF7]).unwrap_or(body);
    let mut i = 0;
    while i < body.len() {
        let cmd = body[i];
        i += 1;
        if cmd >= 0x40 {
            // Extended command: a count, then that many bytes.
            let Some(&count) = body.get(i) else { break };
            let data = body.get(i + 1..i + 1 + count as usize).unwrap_or(&[]);
            i += 1 + count as usize;
            if cmd == WRITE {
                // Register, then its whole bitmap: every track it covers.
                if let [register, bitmap @ ..] = data {
                    for t in 0..TRACKS {
                        let (byte, bit) = track_bit(t);
                        if let Some(&b) = bitmap.get(byte) {
                            out.extend(track_cmd(*register, t, b & bit != 0));
                        }
                    }
                }
            }
            if cmd == MASKED_WRITE {
                // Register, byte number, mask, data: only the masked bits.
                if let [register, byte, mask, value, ..] = data {
                    for t in 0..TRACKS {
                        let (b, bit) = track_bit(t);
                        if b == *byte as usize && mask & bit != 0 {
                            out.extend(track_cmd(*register, t, value & bit != 0));
                        }
                    }
                }
            }
            if cmd == MOVE {
                // Destination, then source.
                if let [dest, SELECTED_TIME_CODE, ..] = data
                    && (GP0..=GP7).contains(dest)
                {
                    out.push(Mmc::StoreRegister(dest - GP0));
                }
            }
            if cmd == LOCATE {
                match data {
                    [LOCATE_TARGET, time @ ..] => {
                        if let Some(t) = MmcTime::from_bytes(time.get(..5).unwrap_or(&[])) {
                            out.push(Mmc::Locate(t));
                        }
                    }
                    [LOCATE_FIELD, field, ..] if (GP0..=GP7).contains(field) => {
                        out.push(Mmc::LocateRegister(field - GP0));
                    }
                    _ => {}
                }
            }
            continue;
        }
        out.extend(match cmd {
            0x01 => Some(Mmc::Stop),
            0x02 => Some(Mmc::Play),
            0x03 => Some(Mmc::DeferredPlay),
            0x04 => Some(Mmc::FastForward),
            0x05 => Some(Mmc::Rewind),
            0x06 => Some(Mmc::RecordStrobe),
            0x07 => Some(Mmc::RecordExit),
            0x09 => Some(Mmc::Pause),
            _ => None,
        });
    }
    out
}

/// Collects SysEx messages from a MIDI byte stream that may split them over
/// several packets, and turns the MMC ones into commands. Other MIDI (notes,
/// clock, ...) passes by; realtime bytes inside a SysEx are allowed.
#[derive(Debug, Default)]
pub struct MmcReader {
    sysex: Vec<u8>,
    inside: bool,
}

/// Longest SysEx kept; MMC messages are far shorter.
const SYSEX_MAX: usize = 256;

impl MmcReader {
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<Mmc>) {
        for &b in bytes {
            match b {
                0xF0 => {
                    self.sysex.clear();
                    self.sysex.push(b);
                    self.inside = true;
                }
                0xF7 if self.inside => {
                    self.sysex.push(b);
                    self.inside = false;
                    out.extend(parse(&self.sysex));
                    self.sysex.clear();
                }
                0xF8.. => {} // realtime: may appear anywhere
                0x80..=0xEF | 0xF1..=0xF6 => {
                    // Any other status byte ends a SysEx without its F7.
                    self.inside = false;
                    self.sysex.clear();
                }
                _ if self.inside && self.sysex.len() < SYSEX_MAX => self.sysex.push(b),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_commands() {
        assert_eq!(parse(&[0xF0, 0x7F, 0x7F, 0x06, 0x02, 0xF7]), [Mmc::Play]);
        assert_eq!(parse(&[0xF0, 0x7F, 0x00, 0x06, 0x01, 0xF7]), [Mmc::Stop], "any device ID");
        assert_eq!(
            parse(&[0xF0, 0x7F, 0x7F, 0x06, 0x05, 0x04, 0x09, 0xF7]),
            [Mmc::Rewind, Mmc::FastForward, Mmc::Pause]
        );
        assert!(parse(&[0xF0, 0x7E, 0x7F, 0x06, 0x01, 0xF7]).is_empty(), "not MMC");
        assert!(parse(&[0xF0, 0x7F, 0x7F, 0x07, 0x01, 0xF7]).is_empty(), "an MMC response, not a command");
    }

    #[test]
    fn locate_to_a_time() {
        // 25 fps (type 1), 0h 1m 30s 12 frames 50/100.
        let msg = [0xF0, 0x7F, 0x7F, 0x06, 0x44, 0x06, 0x01, 0b0010_0000, 1, 30, 12, 50, 0xF7];
        let [Mmc::Locate(t)] = parse(&msg)[..] else { panic!("{:?}", parse(&msg)) };
        assert_eq!((t.minutes, t.seconds, t.frames, t.fps), (1, 30, 12, 25.0));
        assert_eq!(t.to_frames(48_000), 90 * 48_000 + (12.5 / 25.0 * 48_000.0) as u64);
    }

    #[test]
    fn locate_to_a_register() {
        let msg = [0xF0, 0x7F, 0x7F, 0x06, 0x44, 0x02, 0x00, 0x09, 0xF7];
        assert_eq!(parse(&msg), [Mmc::LocateRegister(1)]);
    }

    #[test]
    fn store_in_a_register() {
        let msg = [0xF0, 0x7F, 0x7F, 0x06, 0x4C, 0x02, 0x0C, 0x01, 0xF7];
        assert_eq!(parse(&msg), [Mmc::StoreRegister(4)]);
        // From another register, not from where the machine is: not a store.
        assert!(parse(&[0xF0, 0x7F, 0x7F, 0x06, 0x4C, 0x02, 0x0C, 0x08, 0xF7]).is_empty());
    }

    #[test]
    fn tejps_solo_message() {
        assert_eq!(parse(&[0xF0, 0x7D, b'T', b'J', 0x01, 0x02, 0x02, 0x01, 0xF7]), [Mmc::Solo { track: 2, on: true }]);
        assert_eq!(parse(&[0xF0, 0x7D, b'T', b'J', 0x01, 0x02, 0x07, 0x00, 0xF7]), [Mmc::Solo { track: 7, on: false }]);
        assert!(parse(&[0xF0, 0x7D, b'T', b'J', 0x01, 0x02, 0x08, 0x01, 0xF7]).is_empty(), "no track 9");
        assert!(parse(&[0xF0, 0x7D, b'X', b'Y', 0x01, 0x02, 0x02, 0x01, 0xF7]).is_empty(), "someone else's");
    }

    #[test]
    fn arm_and_mute_tracks() {
        // MASKED WRITE to RECORD READY: byte 0, track 1 (bit 5) on.
        let msg = [0xF0, 0x7F, 0x7F, 0x06, 0x41, 0x04, 0x4F, 0x00, 0x20, 0x20, 0xF7];
        assert_eq!(parse(&msg), [Mmc::Arm { track: 0, on: true }]);
        // Track 3 is byte 1, bit 0; track 8 byte 1, bit 5. Mute 8 off.
        let msg = [0xF0, 0x7F, 0x7F, 0x06, 0x41, 0x04, 0x62, 0x01, 0x20, 0x00, 0xF7];
        assert_eq!(parse(&msg), [Mmc::Mute { track: 7, on: false }]);
        // WRITE the whole bitmap: tracks 2 and 3 armed, the rest not.
        let msg = [0xF0, 0x7F, 0x7F, 0x06, 0x40, 0x03, 0x4F, 0x40, 0x01, 0xF7];
        let on: Vec<bool> = parse(&msg)
            .into_iter()
            .map(|c| match c {
                Mmc::Arm { on, .. } => on,
                c => panic!("{c:?}"),
            })
            .collect();
        assert_eq!(on, [false, true, true, false, false, false, false, false]);
        // Another register (e.g. 0x53 TRACK SYNC MONITOR): nothing.
        assert!(parse(&[0xF0, 0x7F, 0x7F, 0x06, 0x41, 0x04, 0x53, 0x00, 0x20, 0x20, 0xF7]).is_empty());
    }

    #[test]
    fn unknown_extended_commands_are_skipped() {
        // 0x47 SHUTTLE with 3 data bytes, then PLAY.
        let msg = [0xF0, 0x7F, 0x7F, 0x06, 0x47, 0x03, 0x10, 0x20, 0x30, 0x02, 0xF7];
        assert_eq!(parse(&msg), [Mmc::Play]);
        assert!(parse(&[0xF0, 0x7F, 0x7F, 0x06, 0x44, 0x09]).is_empty(), "cut short");
    }

    #[test]
    fn the_reader_joins_split_packets_and_ignores_other_midi() {
        let mut r = MmcReader::default();
        let mut out = Vec::new();
        r.feed(&[0x90, 60, 100, 0xF0, 0x7F, 0x7F], &mut out);
        r.feed(&[0xF8, 0x06], &mut out); // a clock tick in the middle
        r.feed(&[0x02, 0xF7, 0x80, 60, 0], &mut out);
        assert_eq!(out, [Mmc::Play]);
        // A SysEx cut off by another status byte is dropped.
        out.clear();
        r.feed(&[0xF0, 0x7F, 0x7F, 0x06, 0x90, 0x01, 0xF7], &mut out);
        assert!(out.is_empty());
    }
}
