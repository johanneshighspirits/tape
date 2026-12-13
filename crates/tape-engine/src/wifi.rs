//! The Mac's own Wi-Fi network, for a studio without one: a computer-to-
//! computer (IBSS) network a phone joins, so it can reach the phone remote.
//! Both ends give themselves 169.254.x.x addresses; no router, no internet.
//!
//! CoreWLAN offers this from Mac OS X 10.7 to macOS 10.15; macOS 11 and later
//! dropped it, and this says so instead (the phone's hotspot works there: let
//! the Mac join it). The network is open (old Macs only offer WEP, which is no
//! better); the remote's secret is what keeps others out. Called through the
//! Objective-C runtime by hand, like the other system bindings here.

#![allow(non_upper_case_globals)]

use std::ffi::{CStr, c_char, c_void};

use core_foundation::base::TCFType;
use core_foundation::data::CFData;
use core_foundation::string::{CFString, CFStringRef};

type Id = *mut c_void;
type Sel = *const c_void;

#[link(name = "CoreWLAN", kind = "framework")]
unsafe extern "C" {}
#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

fn sel(name: &CStr) -> Sel {
    unsafe { sel_registerName(name.as_ptr()) }
}

/// `[obj name]` returning an object.
unsafe fn send_id(obj: Id, name: &CStr) -> Id {
    let f: unsafe extern "C" fn(Id, Sel) -> Id = unsafe { std::mem::transmute(objc_msgSend as unsafe extern "C" fn()) };
    unsafe { f(obj, sel(name)) }
}

/// Runs `f` inside an autorelease pool, so CoreWLAN's temporary objects are freed.
fn with_pool<T>(f: impl FnOnce() -> T) -> T {
    let pool = unsafe { objc_autoreleasePoolPush() };
    let out = f();
    unsafe { objc_autoreleasePoolPop(pool) };
    out
}

/// The Wi-Fi interface (`CWInterface`), if the Mac has one.
fn interface() -> Result<Id, String> {
    let class = unsafe { objc_getClass(c"CWWiFiClient".as_ptr()) };
    if class.is_null() {
        return Err("Wi-Fi control is not available on this Mac".into());
    }
    let client = unsafe { send_id(class, c"sharedWiFiClient") };
    let iface = if client.is_null() { client } else { unsafe { send_id(client, c"interface") } };
    if iface.is_null() { Err("this Mac has no Wi-Fi".into()) } else { Ok(iface) }
}

const START_IBSS: &CStr = c"startIBSSModeWithSSID:security:channel:password:error:";
/// `CWInterfaceMode`: 2 is IBSS (computer-to-computer).
const kCWInterfaceModeIBSS: isize = 2;

/// Whether this Mac can make its own network (macOS 10.15 and earlier).
pub fn can_make_network() -> bool {
    with_pool(|| {
        interface().is_ok_and(|iface| {
            let f: unsafe extern "C" fn(Id, Sel, Sel) -> i8 =
                unsafe { std::mem::transmute(objc_msgSend as unsafe extern "C" fn()) };
            unsafe { f(iface, sel(c"respondsToSelector:"), sel(START_IBSS)) != 0 }
        })
    })
}

/// Whether the Wi-Fi is running a computer-to-computer network now.
pub fn own_network_running() -> bool {
    with_pool(|| {
        interface().is_ok_and(|iface| {
            let f: unsafe extern "C" fn(Id, Sel) -> isize =
                unsafe { std::mem::transmute(objc_msgSend as unsafe extern "C" fn()) };
            unsafe { f(iface, sel(c"interfaceMode")) == kCWInterfaceModeIBSS }
        })
    })
}

/// A Wi-Fi network of the Mac's own, until dropped (then the Mac goes back to
/// joining its usual networks by itself).
pub struct OwnNetwork {
    pub name: String,
}

impl OwnNetwork {
    /// Make an open network called `name`. This leaves the Wi-Fi network the
    /// Mac is on, if any.
    pub fn start(name: &str) -> Result<Self, String> {
        if !can_make_network() {
            return Err("macOS 11 and later can't make a Wi-Fi network: turn on the phone's hotspot and \
                        join it from the Mac instead"
                .into());
        }
        with_pool(|| {
            let iface = interface()?;
            let ssid = CFData::from_buffer(name.as_bytes());
            let mut error: Id = std::ptr::null_mut();
            let f: unsafe extern "C" fn(Id, Sel, Id, isize, usize, Id, *mut Id) -> i8 =
                unsafe { std::mem::transmute(objc_msgSend as unsafe extern "C" fn()) };
            // Open security (0), channel 11 (2.4 GHz: every phone has it).
            let ok = unsafe {
                f(iface, sel(START_IBSS), ssid.as_concrete_TypeRef() as Id, 0, 11, std::ptr::null_mut(), &mut error)
            };
            if ok != 0 {
                return Ok(OwnNetwork { name: name.to_string() });
            }
            let why = if error.is_null() {
                "unknown error".to_string()
            } else {
                let text = unsafe { send_id(error, c"localizedDescription") } as CFStringRef;
                if text.is_null() {
                    "unknown error".into()
                } else {
                    unsafe { CFString::wrap_under_get_rule(text) }.to_string()
                }
            };
            Err(format!(
                "could not make a Wi-Fi network ({why}): turn on the phone's hotspot and join it from the Mac instead"
            ))
        })
    }
}

impl Drop for OwnNetwork {
    fn drop(&mut self) {
        with_pool(|| {
            if let Ok(iface) = interface() {
                let f: unsafe extern "C" fn(Id, Sel) =
                    unsafe { std::mem::transmute(objc_msgSend as unsafe extern "C" fn()) };
                unsafe { f(iface, sel(c"disassociate")) };
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only asks; never changes the Wi-Fi.
    #[test]
    fn asking_about_wifi_is_safe() {
        let _ = can_make_network();
        let _ = own_network_running();
    }
}
