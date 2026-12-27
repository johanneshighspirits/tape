//! Is the audio still running? An interface can stop asking for sound (its
//! driver restarts, which takes seconds) or disappear (unplugged, or it reset
//! itself). Core Audio then just stops calling, without an error.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::ca::{self, DeviceInfo};
use crate::shared::Shared;

/// No callback for this long: the audio has stopped. The largest buffers
/// take under 0.1 s.
const STALL: Duration = Duration::from_millis(500);
/// Starting a device can take longer.
const START: Duration = Duration::from_secs(4);
/// A driver that restarts may run for a moment and stop again: only this long
/// without a pause counts as back.
const STEADY: Duration = Duration::from_secs(1);
/// Still nothing after this long: opening the device again may help.
const REOPEN: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The device is there, but no longer runs.
    Stalled,
    /// The device disappeared. The audio needs opening again.
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Stopped,
    Resumed,
}

pub struct Health {
    callbacks: u32,
    /// When a callback was last seen (or the audio was started).
    seen: Instant,
    /// Since when callbacks have come without a pause.
    running_since: Option<Instant>,
    trouble: Option<(Trouble, Instant)>,
}

impl Health {
    pub fn new(now: Instant) -> Self {
        Self { callbacks: 0, seen: now, running_since: None, trouble: None }
    }

    pub fn trouble(&self) -> Option<Trouble> {
        self.trouble.map(|(t, _)| t)
    }

    /// `callbacks` is the audio thread's running count.
    pub fn update(&mut self, now: Instant, callbacks: u32, gone: bool) -> Option<Event> {
        let started = self.callbacks != 0 || self.trouble.is_some();
        if callbacks != self.callbacks {
            self.callbacks = callbacks;
            self.seen = now;
            self.running_since.get_or_insert(now);
        } else if now.duration_since(self.seen) >= STALL {
            self.running_since = None;
        }
        if gone {
            let first = self.trouble.is_none();
            if self.trouble() != Some(Trouble::Gone) {
                self.trouble = Some((Trouble::Gone, now));
            }
            return first.then_some(Event::Stopped);
        }
        match self.trouble() {
            None if now.duration_since(self.seen) >= if started { STALL } else { START } => {
                self.trouble = Some((Trouble::Stalled, now));
                Some(Event::Stopped)
            }
            Some(Trouble::Stalled) if self.running_since.is_some_and(|t| now.duration_since(t) >= STEADY) => {
                self.trouble = None;
                Some(Event::Resumed)
            }
            _ => None,
        }
    }

    /// Whether to open the audio again: the lost device is back, or a stalled
    /// one doesn't recover by itself.
    pub fn wants_reopen(&self, now: Instant, returned: bool) -> bool {
        match self.trouble {
            Some((Trouble::Gone, _)) => returned,
            Some((Trouble::Stalled, at)) => self.running_since.is_none() && now.duration_since(at) >= REOPEN,
            None => false,
        }
    }
}

/// Watches whether the devices are there, on a thread of its own: Core Audio
/// may take seconds to answer while a driver is in trouble.
#[derive(Default)]
pub struct DeviceWatch {
    state: AtomicU8,
}

const INPUT_GONE: u8 = 1;
const OUTPUT_GONE: u8 = 2;
const RETURNED: u8 = 4;

impl DeviceWatch {
    /// Never joined: it ends by itself soon after `shared.quit`.
    pub fn start(input: &DeviceInfo, output: &DeviceInfo, shared: Arc<Shared>) -> std::io::Result<Arc<Self>> {
        let watch = Arc::new(Self::default());
        let (w, input, output) = (watch.clone(), input.clone(), output.clone());
        std::thread::Builder::new().name("tape-devices".into()).spawn(move || {
            let mut gone = 0;
            let mut present = 0;
            while !shared.quit.load(Ordering::Relaxed) {
                // A device that comes back has a new id, so gone stays gone.
                for (device, bit) in [(&input, INPUT_GONE), (&output, OUTPUT_GONE)] {
                    if gone & bit == 0 && !ca::is_alive(device.id) {
                        gone |= bit;
                    }
                }
                if gone != 0 {
                    let there = ca::list_devices()
                        .is_ok_and(|all| [&input, &output].iter().all(|d| all.iter().any(|a| a.uid == d.uid)));
                    present = if there { present + 1 } else { 0 };
                }
                // Seen a few times in a row: settled, not still resetting.
                w.state.store(gone | if present >= 3 { RETURNED } else { 0 }, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(500));
            }
        })?;
        Ok(watch)
    }

    pub fn input_gone(&self) -> bool {
        self.state.load(Ordering::Relaxed) & INPUT_GONE != 0
    }

    pub fn output_gone(&self) -> bool {
        self.state.load(Ordering::Relaxed) & OUTPUT_GONE != 0
    }

    pub fn returned(&self) -> bool {
        self.state.load(Ordering::Relaxed) & RETURNED != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_stall_is_noticed_and_only_steady_audio_ends_it() {
        let t = Instant::now();
        let mut h = Health::new(t);
        assert_eq!(h.update(t + ms(3000), 0, false), None, "slow to start");
        assert_eq!(h.update(t + ms(3100), 1, false), None);
        assert_eq!(h.update(t + ms(3500), 1, false), None);
        assert_eq!(h.update(t + ms(3600), 1, false), Some(Event::Stopped));
        assert_eq!(h.update(t + ms(3700), 1, false), None, "said once");
        // The driver restarts, runs for a moment and stops again.
        assert_eq!(h.update(t + ms(8000), 5, false), None);
        assert_eq!(h.update(t + ms(8600), 5, false), None);
        assert_eq!(h.update(t + ms(9500), 5, false), None);
        assert_eq!(h.trouble(), Some(Trouble::Stalled));
        // Then for good.
        for i in 0..10 {
            assert_eq!(h.update(t + ms(10_000 + i * 100), 6 + i as u32, false), None);
        }
        assert_eq!(h.update(t + ms(11_000), 20, false), Some(Event::Resumed));
        assert_eq!(h.trouble(), None);
    }

    #[test]
    fn a_device_that_never_starts_is_a_stall_and_is_reopened() {
        let t = Instant::now();
        let mut h = Health::new(t);
        assert_eq!(h.update(t + START, 0, false), Some(Event::Stopped));
        assert!(!h.wants_reopen(t + START + ms(1000), false));
        assert!(h.wants_reopen(t + START + REOPEN, false));
    }

    #[test]
    fn a_lost_device_is_reopened_only_once_it_is_back() {
        let t = Instant::now();
        let mut h = Health::new(t);
        h.update(t, 1, false);
        // Lost while the other device keeps the audio running.
        assert_eq!(h.update(t + ms(100), 2, true), Some(Event::Stopped));
        assert_eq!(h.update(t + ms(5000), 500, true), None);
        assert_eq!(h.trouble(), Some(Trouble::Gone));
        assert!(!h.wants_reopen(t + ms(60_000), false));
        assert!(h.wants_reopen(t + ms(60_000), true));
    }

    #[test]
    fn a_stall_that_turns_into_a_lost_device_is_one_stop() {
        let t = Instant::now();
        let mut h = Health::new(t);
        h.update(t, 1, false);
        assert_eq!(h.update(t + ms(600), 1, false), Some(Event::Stopped));
        assert_eq!(h.update(t + ms(5000), 1, true), None);
        assert_eq!(h.trouble(), Some(Trouble::Gone));
    }
}
