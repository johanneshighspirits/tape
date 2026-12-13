//! Running on older Intel Macs (the studio iMac runs OS X 10.10 Yosemite).
//!
//! Rust's standard library needs macOS 10.12, but the only newer system
//! function it calls is `clock_gettime` (for `Instant` and `SystemTime`).
//! Defining it here makes the linker use this one instead of importing it, so
//! the binary loads on 10.10. When the system has the real function (10.12 and
//! later) this hands every call to it; otherwise it answers from
//! `mach_absolute_time` and `gettimeofday`. The Makefile then lowers the
//! binary's minimum macOS version to 10.10.

use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};

#[repr(C)]
pub struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

#[repr(C)]
struct Timeval {
    tv_sec: i64,
    tv_usec: i32,
}

#[repr(C)]
#[derive(Default)]
struct TimebaseInfo {
    numer: u32,
    denom: u32,
}

const CLOCK_REALTIME: u32 = 0;
const EINVAL: c_int = 22;
/// dlsym: search the images loaded after this one, i.e. skip our own definition.
const RTLD_NEXT: *mut c_void = -1isize as *mut c_void;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut TimebaseInfo) -> c_int;
    fn gettimeofday(tv: *mut Timeval, tz: *mut c_void) -> c_int;
    fn __error() -> *mut c_int;
}

type ClockGettime = unsafe extern "C" fn(u32, *mut Timespec) -> c_int;

/// The system's clock_gettime: 0 not looked up yet, 1 missing, else its address.
static SYSTEM: AtomicUsize = AtomicUsize::new(0);

fn system_clock_gettime() -> Option<ClockGettime> {
    let mut f = SYSTEM.load(Ordering::Relaxed);
    if f == 0 {
        let p = unsafe { dlsym(RTLD_NEXT, c"clock_gettime".as_ptr()) };
        f = if p.is_null() { 1 } else { p as usize };
        SYSTEM.store(f, Ordering::Relaxed);
    }
    // SAFETY: a non-null result of dlsym for clock_gettime has this signature.
    (f > 1).then(|| unsafe { std::mem::transmute::<usize, ClockGettime>(f) })
}

/// # Safety
/// `tp` must point to a writable timespec, as for the system function.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn clock_gettime(clock: u32, tp: *mut Timespec) -> c_int {
    match system_clock_gettime() {
        Some(f) => unsafe { f(clock, tp) },
        None => unsafe { fallback(clock, tp) },
    }
}

/// clock_gettime for systems before 10.12.
unsafe fn fallback(clock: u32, tp: *mut Timespec) -> c_int {
    if tp.is_null() {
        unsafe { *__error() = EINVAL };
        return -1;
    }
    if clock == CLOCK_REALTIME {
        let mut tv = Timeval { tv_sec: 0, tv_usec: 0 };
        unsafe { gettimeofday(&mut tv, std::ptr::null_mut()) };
        unsafe { *tp = Timespec { tv_sec: tv.tv_sec, tv_nsec: tv.tv_usec as i64 * 1000 } };
        return 0;
    }
    // Every other clock std asks for (uptime, monotonic) counts from boot.
    let mut tb = TimebaseInfo::default();
    unsafe { mach_timebase_info(&mut tb) };
    let ns = (unsafe { mach_absolute_time() } as u128 * tb.numer.max(1) as u128 / tb.denom.max(1) as u128) as i64;
    unsafe { *tp = Timespec { tv_sec: ns / 1_000_000_000, tv_nsec: ns % 1_000_000_000 } };
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(f: unsafe fn(u32, *mut Timespec) -> c_int, clock: u32) -> f64 {
        let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
        assert_eq!(unsafe { f(clock, &mut ts) }, 0);
        ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9
    }

    #[test]
    fn fallback_agrees_with_the_system() {
        let system: unsafe fn(u32, *mut Timespec) -> c_int = |c, t| unsafe { system_clock_gettime().unwrap()(c, t) };
        const CLOCK_UPTIME_RAW: u32 = 8;
        assert!((read(fallback, CLOCK_REALTIME) - read(system, CLOCK_REALTIME)).abs() < 0.01);
        assert!((read(fallback, CLOCK_UPTIME_RAW) - read(system, CLOCK_UPTIME_RAW)).abs() < 0.01);
    }

    #[test]
    fn clocks_still_work() {
        let a = std::time::Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(a.elapsed().as_millis() >= 5);
        assert!(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() > 1_700_000_000);
    }
}
