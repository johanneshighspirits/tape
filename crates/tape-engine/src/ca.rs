//! Minimal hand-written Core Audio bindings and device helpers.
//!
//! Only the handful of calls Tape needs, declared directly against the system
//! frameworks. These APIs have been stable since macOS 10.6–10.9, so this works on
//! old and new systems alike.

#![allow(non_upper_case_globals, non_snake_case, dead_code)]

use std::ffi::c_void;
use std::ptr;

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};

pub type OSStatus = i32;
pub type AudioObjectID = u32;
pub type AudioComponent = *mut c_void;
pub type AudioUnit = *mut c_void;

pub const fn fourcc(s: &[u8; 4]) -> u32 {
    ((s[0] as u32) << 24) | ((s[1] as u32) << 16) | ((s[2] as u32) << 8) | (s[3] as u32)
}

// Audio objects.
pub const kAudioObjectSystemObject: AudioObjectID = 1;
pub const kAudioObjectPropertyScopeGlobal: u32 = fourcc(b"glob");
pub const kAudioObjectPropertyScopeInput: u32 = fourcc(b"inpt");
pub const kAudioObjectPropertyScopeOutput: u32 = fourcc(b"outp");
pub const kAudioObjectPropertyElementMain: u32 = 0;
pub const kAudioObjectPropertyName: u32 = fourcc(b"lnam");
pub const kAudioHardwarePropertyDevices: u32 = fourcc(b"dev#");
pub const kAudioHardwarePropertyDefaultInputDevice: u32 = fourcc(b"dIn ");
pub const kAudioHardwarePropertyDefaultOutputDevice: u32 = fourcc(b"dOut");
pub const kAudioDevicePropertyDeviceUID: u32 = fourcc(b"uid ");
pub const kAudioDevicePropertyStreamConfiguration: u32 = fourcc(b"slay");
pub const kAudioDevicePropertyNominalSampleRate: u32 = fourcc(b"nsrt");
pub const kAudioDevicePropertyAvailableNominalSampleRates: u32 = fourcc(b"nsr#");
pub const kAudioDevicePropertyBufferFrameSize: u32 = fourcc(b"fsiz");
pub const kAudioDevicePropertyBufferFrameSizeRange: u32 = fourcc(b"fsz#");
pub const kAudioDevicePropertyLatency: u32 = fourcc(b"ltnc");
pub const kAudioDevicePropertySafetyOffset: u32 = fourcc(b"saft");
pub const kAudioDevicePropertyStreams: u32 = fourcc(b"stm#");
pub const kAudioStreamPropertyLatency: u32 = fourcc(b"ltnc");
pub const kAudioDevicePropertyDeviceIsAlive: u32 = fourcc(b"livn");
pub const kAudioDevicePropertyTransportType: u32 = fourcc(b"tran");
pub const kAudioDevicePropertyVolumeDecibels: u32 = fourcc(b"vold");
pub const kAudioDevicePropertyVolumeRangeDecibels: u32 = fourcc(b"vdb#");
pub const kAudioDeviceTransportTypeBluetooth: u32 = fourcc(b"blue");
pub const kAudioDeviceTransportTypeBluetoothLE: u32 = fourcc(b"blea");
pub const kAudioDeviceTransportTypeBuiltIn: u32 = fourcc(b"bltn");
pub const kAudioDeviceTransportTypeVirtual: u32 = fourcc(b"virt");
pub const kAudioDeviceTransportTypeAggregate: u32 = fourcc(b"grup");
pub const kAudioHardwarePropertyTranslatePIDToProcessObject: u32 = fourcc(b"id2p");
pub const kAudioTapPropertyUID: u32 = fourcc(b"tuid");
const kAudioTapPropertyFormat: u32 = fourcc(b"tfmt");

// Audio units.
pub const kAudioUnitType_Output: u32 = fourcc(b"auou");
pub const kAudioUnitSubType_HALOutput: u32 = fourcc(b"ahal");
pub const kAudioUnitManufacturer_Apple: u32 = fourcc(b"appl");
pub const kAudioUnitScope_Global: u32 = 0;
pub const kAudioUnitScope_Input: u32 = 1;
pub const kAudioUnitScope_Output: u32 = 2;
pub const kAudioUnitProperty_StreamFormat: u32 = 8;
pub const kAudioUnitProperty_MaximumFramesPerSlice: u32 = 14;
pub const kAudioUnitProperty_SetRenderCallback: u32 = 23;
pub const kAudioOutputUnitProperty_CurrentDevice: u32 = 2000;
pub const kAudioOutputUnitProperty_ChannelMap: u32 = 2002;
pub const kAudioOutputUnitProperty_EnableIO: u32 = 2003;

pub const kAudioFormatLinearPCM: u32 = fourcc(b"lpcm");
pub const kAudioFormatFlagIsFloat: u32 = 1 << 0;
pub const kAudioFormatFlagIsPacked: u32 = 1 << 3;
pub const kAudioFormatFlagIsNonInterleaved: u32 = 1 << 5;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioObjectPropertyAddress {
    pub mSelector: u32,
    pub mScope: u32,
    pub mElement: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct AudioStreamBasicDescription {
    pub mSampleRate: f64,
    pub mFormatID: u32,
    pub mFormatFlags: u32,
    pub mBytesPerPacket: u32,
    pub mFramesPerPacket: u32,
    pub mBytesPerFrame: u32,
    pub mChannelsPerFrame: u32,
    pub mBitsPerChannel: u32,
    pub mReserved: u32,
}

#[repr(C)]
pub struct AudioComponentDescription {
    pub componentType: u32,
    pub componentSubType: u32,
    pub componentManufacturer: u32,
    pub componentFlags: u32,
    pub componentFlagsMask: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioBuffer {
    pub mNumberChannels: u32,
    pub mDataByteSize: u32,
    pub mData: *mut c_void,
}

#[repr(C)]
pub struct AudioBufferList {
    pub mNumberBuffers: u32,
    pub mBuffers: [AudioBuffer; 1],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AudioValueRange {
    mMinimum: f64,
    mMaximum: f64,
}

pub type AURenderCallback = unsafe extern "C" fn(
    in_ref_con: *mut c_void,
    io_action_flags: *mut u32,
    in_time_stamp: *const c_void,
    in_bus_number: u32,
    in_number_frames: u32,
    io_data: *mut AudioBufferList,
) -> OSStatus;

#[repr(C)]
pub struct AURenderCallbackStruct {
    pub inputProc: AURenderCallback,
    pub inputProcRefCon: *mut c_void,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        id: AudioObjectID,
        addr: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        out_size: *mut u32,
    ) -> OSStatus;
    fn AudioObjectGetPropertyData(
        id: AudioObjectID,
        addr: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        io_size: *mut u32,
        out_data: *mut c_void,
    ) -> OSStatus;
    fn AudioObjectSetPropertyData(
        id: AudioObjectID,
        addr: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> OSStatus;
    fn AudioObjectHasProperty(id: AudioObjectID, addr: *const AudioObjectPropertyAddress) -> u8;
    fn AudioObjectIsPropertySettable(
        id: AudioObjectID,
        addr: *const AudioObjectPropertyAddress,
        out_settable: *mut u8,
    ) -> OSStatus;
    fn AudioHardwareCreateAggregateDevice(description: *const c_void, out_device: *mut AudioObjectID) -> OSStatus;
    fn AudioHardwareDestroyAggregateDevice(device: AudioObjectID) -> OSStatus;
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioComponentFindNext(component: AudioComponent, desc: *const AudioComponentDescription) -> AudioComponent;
    fn AudioComponentInstanceNew(component: AudioComponent, out: *mut AudioUnit) -> OSStatus;
    fn AudioComponentInstanceDispose(unit: AudioUnit) -> OSStatus;
    fn AudioUnitSetProperty(
        unit: AudioUnit,
        id: u32,
        scope: u32,
        element: u32,
        data: *const c_void,
        size: u32,
    ) -> OSStatus;
    fn AudioUnitInitialize(unit: AudioUnit) -> OSStatus;
    fn AudioUnitUninitialize(unit: AudioUnit) -> OSStatus;
    fn AudioOutputUnitStart(unit: AudioUnit) -> OSStatus;
    fn AudioOutputUnitStop(unit: AudioUnit) -> OSStatus;
    pub fn AudioUnitRender(
        unit: AudioUnit,
        io_action_flags: *mut u32,
        in_time_stamp: *const c_void,
        in_bus: u32,
        in_frames: u32,
        io_data: *mut AudioBufferList,
    ) -> OSStatus;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const libc::c_char) -> *mut c_void;
    fn sel_registerName(name: *const libc::c_char) -> *const c_void;
    fn objc_msgSend();
}

#[derive(Debug)]
pub struct CaError {
    pub what: String,
    pub status: OSStatus,
}

impl std::fmt::Display for CaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = self.status as u32;
        let bytes = s.to_be_bytes();
        if bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
            write!(f, "{} (Core Audio error '{}')", self.what, String::from_utf8_lossy(&bytes))
        } else {
            write!(f, "{} (Core Audio error {})", self.what, self.status)
        }
    }
}

impl std::error::Error for CaError {}

fn check(status: OSStatus, what: impl Into<String>) -> Result<(), CaError> {
    if status == 0 { Ok(()) } else { Err(CaError { what: what.into(), status }) }
}

fn addr(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain }
}

fn get<T: Copy + Default>(id: AudioObjectID, selector: u32, scope: u32) -> Result<T, CaError> {
    let a = addr(selector, scope);
    let mut value = T::default();
    let mut size = std::mem::size_of::<T>() as u32;
    let status =
        unsafe { AudioObjectGetPropertyData(id, &a, 0, ptr::null(), &mut size, &mut value as *mut T as *mut c_void) };
    check(status, format!("reading property '{}'", fourcc_str(selector)))?;
    Ok(value)
}

fn set<T: Copy>(id: AudioObjectID, selector: u32, scope: u32, value: T) -> Result<(), CaError> {
    let a = addr(selector, scope);
    let status = unsafe {
        AudioObjectSetPropertyData(
            id,
            &a,
            0,
            ptr::null(),
            std::mem::size_of::<T>() as u32,
            &value as *const T as *const c_void,
        )
    };
    check(status, format!("setting property '{}'", fourcc_str(selector)))
}

fn get_vec<T: Copy + Default>(id: AudioObjectID, selector: u32, scope: u32) -> Result<Vec<T>, CaError> {
    let a = addr(selector, scope);
    let mut size = 0u32;
    check(
        unsafe { AudioObjectGetPropertyDataSize(id, &a, 0, ptr::null(), &mut size) },
        format!("sizing property '{}'", fourcc_str(selector)),
    )?;
    let count = size as usize / std::mem::size_of::<T>();
    let mut v = vec![T::default(); count];
    if count > 0 {
        check(
            unsafe { AudioObjectGetPropertyData(id, &a, 0, ptr::null(), &mut size, v.as_mut_ptr() as *mut c_void) },
            format!("reading property '{}'", fourcc_str(selector)),
        )?;
        v.truncate(size as usize / std::mem::size_of::<T>());
    }
    Ok(v)
}

fn get_string(id: AudioObjectID, selector: u32) -> Result<String, CaError> {
    let a = addr(selector, kAudioObjectPropertyScopeGlobal);
    let mut s: CFStringRef = ptr::null();
    let mut size = std::mem::size_of::<CFStringRef>() as u32;
    check(
        unsafe { AudioObjectGetPropertyData(id, &a, 0, ptr::null(), &mut size, &mut s as *mut _ as *mut c_void) },
        format!("reading property '{}'", fourcc_str(selector)),
    )?;
    if s.is_null() {
        return Ok(String::new());
    }
    Ok(unsafe { CFString::wrap_under_create_rule(s) }.to_string())
}

fn fourcc_str(v: u32) -> String {
    String::from_utf8_lossy(&v.to_be_bytes()).into_owned()
}

/// Total number of channels a device has in one direction.
fn channel_count(id: AudioObjectID, scope: u32) -> u32 {
    let a = addr(kAudioDevicePropertyStreamConfiguration, scope);
    let mut size = 0u32;
    if unsafe { AudioObjectGetPropertyDataSize(id, &a, 0, ptr::null(), &mut size) } != 0 || size == 0 {
        return 0;
    }
    // AudioBufferList is variable length; back it with u64s for alignment.
    let mut storage = vec![0u64; (size as usize).div_ceil(8)];
    let list = storage.as_mut_ptr() as *mut AudioBufferList;
    if unsafe { AudioObjectGetPropertyData(id, &a, 0, ptr::null(), &mut size, list as *mut c_void) } != 0 {
        return 0;
    }
    unsafe {
        let n = (*list).mNumberBuffers as usize;
        let first = ptr::addr_of!((*list).mBuffers) as *const AudioBuffer;
        (0..n).map(|i| (*first.add(i)).mNumberChannels).sum()
    }
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub id: AudioObjectID,
    pub uid: String,
    pub name: String,
    pub inputs: u32,
    pub outputs: u32,
    pub transport: u32,
}

impl DeviceInfo {
    pub fn is_bluetooth(&self) -> bool {
        matches!(self.transport, kAudioDeviceTransportTypeBluetooth | kAudioDeviceTransportTypeBluetoothLE)
    }

    pub fn is_built_in(&self) -> bool {
        self.transport == kAudioDeviceTransportTypeBuiltIn
    }

    /// Hardware a song can record from: not Bluetooth, and not a virtual
    /// device (a call app's or a recorder's) or someone's aggregate.
    pub fn is_real_input(&self) -> bool {
        self.inputs > 0
            && !self.is_bluetooth()
            && !matches!(self.transport, kAudioDeviceTransportTypeVirtual | kAudioDeviceTransportTypeAggregate)
    }
}

pub fn device_info(id: AudioObjectID) -> Result<DeviceInfo, CaError> {
    Ok(DeviceInfo {
        id,
        uid: get_string(id, kAudioDevicePropertyDeviceUID)?,
        name: get_string(id, kAudioObjectPropertyName).unwrap_or_default(),
        inputs: channel_count(id, kAudioObjectPropertyScopeInput),
        outputs: channel_count(id, kAudioObjectPropertyScopeOutput),
        transport: get(id, kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal).unwrap_or(0),
    })
}

pub fn list_devices() -> Result<Vec<DeviceInfo>, CaError> {
    let ids: Vec<AudioObjectID> =
        get_vec(kAudioObjectSystemObject, kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal)?;
    Ok(ids.into_iter().filter_map(|id| device_info(id).ok()).collect())
}

pub fn default_input() -> Result<AudioObjectID, CaError> {
    get(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultInputDevice, kAudioObjectPropertyScopeGlobal)
}

pub fn default_output() -> Result<AudioObjectID, CaError> {
    get(kAudioObjectSystemObject, kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal)
}

/// Whether a device is still there. Errors other than "no such device" don't
/// count as gone.
pub fn is_alive(id: AudioObjectID) -> bool {
    const BAD_OBJECT: u32 = fourcc(b"!obj");
    const BAD_DEVICE: u32 = fourcc(b"!dev");
    match get::<u32>(id, kAudioDevicePropertyDeviceIsAlive, kAudioObjectPropertyScopeGlobal) {
        Ok(alive) => alive != 0,
        Err(e) => !matches!(e.status as u32, BAD_OBJECT | BAD_DEVICE),
    }
}

pub fn sample_rate(id: AudioObjectID) -> Result<f64, CaError> {
    get(id, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal)
}

/// Sample rates a device supports (discrete values and range ends).
pub fn available_rates(id: AudioObjectID) -> Vec<f64> {
    let ranges: Vec<AudioValueRange> =
        get_vec(id, kAudioDevicePropertyAvailableNominalSampleRates, kAudioObjectPropertyScopeGlobal)
            .unwrap_or_default();
    let mut rates = Vec::new();
    for r in ranges {
        for common in [44_100.0, 48_000.0, 88_200.0, 96_000.0] {
            if common >= r.mMinimum && common <= r.mMaximum && !rates.contains(&common) {
                rates.push(common);
            }
        }
    }
    rates
}

/// Set a device's sample rate and wait until it reports the new rate.
pub fn set_sample_rate(id: AudioObjectID, rate: f64) -> Result<(), CaError> {
    if (sample_rate(id)? - rate).abs() < 0.5 {
        return Ok(());
    }
    set(id, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, rate)?;
    for _ in 0..100 {
        if (sample_rate(id)? - rate).abs() < 0.5 {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Err(CaError { what: format!("device did not switch to {rate} Hz"), status: 0 })
}

/// Set the device's I/O buffer size (clamped to what it supports). Returns the
/// size in effect afterwards.
pub fn set_buffer_size(id: AudioObjectID, frames: u32) -> u32 {
    let range: AudioValueRange =
        get(id, kAudioDevicePropertyBufferFrameSizeRange, kAudioObjectPropertyScopeGlobal).unwrap_or_default();
    let mut want = frames;
    if range.mMaximum > 0.0 {
        want = (frames as f64).clamp(range.mMinimum, range.mMaximum) as u32;
    }
    let _ = set(id, kAudioDevicePropertyBufferFrameSize, kAudioObjectPropertyScopeGlobal, want);
    get(id, kAudioDevicePropertyBufferFrameSize, kAudioObjectPropertyScopeGlobal).unwrap_or(want)
}

/// Latency of one direction in frames, excluding the I/O buffer:
/// device latency + safety offset + stream latency.
pub fn direction_latency(id: AudioObjectID, scope: u32) -> u32 {
    let device: u32 = get(id, kAudioDevicePropertyLatency, scope).unwrap_or(0);
    let safety: u32 = get(id, kAudioDevicePropertySafetyOffset, scope).unwrap_or(0);
    let streams: Vec<AudioObjectID> = get_vec(id, kAudioDevicePropertyStreams, scope).unwrap_or_default();
    let stream = streams
        .first()
        .and_then(|&s| get::<u32>(s, kAudioStreamPropertyLatency, kAudioObjectPropertyScopeGlobal).ok())
        .unwrap_or(0);
    device + safety + stream
}

/// Create a private aggregate device combining an input and an output device
/// (or one device, when they are the same), with drift correction on the
/// side that doesn't keep the time, and optionally a tap of the computer's
/// sound (see [`SystemTap`]).
///
/// Sub-device order is input first, then output, so the aggregate's input channels
/// start with the input device's; the tap's two channels come after every
/// device's inputs. `master` keeps the time (the output, or
/// the input when the output can't run at the song's rate); the other is
/// drift-corrected, and converted by macOS if its rate differs.
pub fn create_aggregate(
    input: &DeviceInfo,
    output: &DeviceInfo,
    master: Master,
    tap: Option<&SystemTap>,
) -> Result<AudioObjectID, CaError> {
    let key = |s: &str| CFString::new(s).as_CFType();
    let sub = |uid: &str, drift: bool| -> CFDictionary<CFType, CFType> {
        let mut pairs = vec![(key("uid"), CFString::new(uid).as_CFType())];
        if drift {
            pairs.push((key("drift"), CFNumber::from(1).as_CFType()));
        }
        CFDictionary::from_CFType_pairs(&pairs)
    };
    let mut devices = vec![sub(&input.uid, input.id != output.id && master == Master::Output)];
    if input.id != output.id {
        devices.push(sub(&output.uid, master == Master::Input));
    }
    let master_uid = if master == Master::Output { &output.uid } else { &input.uid };
    let uid = format!("tape.aggregate.{}", std::process::id());
    let mut pairs = vec![
        (key("uid"), CFString::new(&uid).as_CFType()),
        (key("name"), CFString::new("Tejp").as_CFType()),
        (key("private"), CFNumber::from(1).as_CFType()),
        (key("stacked"), CFNumber::from(0).as_CFType()),
        (key("master"), CFString::new(master_uid).as_CFType()),
        (key("subdevices"), CFArray::from_CFTypes(&devices).as_CFType()),
    ];
    if let Some(tap) = tap {
        pairs.push((key("taps"), CFArray::from_CFTypes(&[sub(&tap.uid, true)]).as_CFType()));
    }
    let desc: CFDictionary<CFType, CFType> = CFDictionary::from_CFType_pairs(&pairs);
    let mut id: AudioObjectID = 0;
    check(
        unsafe { AudioHardwareCreateAggregateDevice(desc.as_concrete_TypeRef() as *const c_void, &mut id) },
        "creating aggregate device",
    )?;
    // The aggregate needs a moment before its streams are published.
    let want_inputs = input.inputs + if input.id != output.id { output.inputs } else { 0 } + tap.map_or(0, |_| 2);
    for _ in 0..100 {
        if channel_count(id, kAudioObjectPropertyScopeInput) >= want_inputs.max(1)
            && channel_count(id, kAudioObjectPropertyScopeOutput) > 0
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Ok(id)
}

/// A tap of everything the computer plays (music apps, the browser), except
/// Tejp itself, as a stereo input: a Core Audio process tap, macOS 14.2 and
/// later. macOS asks once for permission to record the computer's sound.
pub struct SystemTap {
    pub id: AudioObjectID,
    pub uid: String,
}

type CreateTap = unsafe extern "C" fn(*mut c_void, *mut AudioObjectID) -> OSStatus;
type DestroyTap = unsafe extern "C" fn(AudioObjectID) -> OSStatus;

/// Looked up at run time: the build runs on systems from before taps.
fn tap_fn(name: &std::ffi::CStr) -> *mut c_void {
    unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) }
}

impl SystemTap {
    /// Whether this Mac can tap the computer's sound (macOS 14.2 and later).
    pub fn available() -> bool {
        !tap_fn(c"AudioHardwareCreateProcessTap").is_null()
            && !unsafe { objc_getClass(c"CATapDescription".as_ptr()) }.is_null()
    }

    pub fn create() -> Result<SystemTap, CaError> {
        let unavailable =
            || CaError { what: "tapping the computer's sound needs macOS 14.2 or later".into(), status: 0 };
        let create = tap_fn(c"AudioHardwareCreateProcessTap");
        let class = unsafe { objc_getClass(c"CATapDescription".as_ptr()) };
        if create.is_null() || class.is_null() {
            return Err(unavailable());
        }
        // Leave Tejp's own playback out, so a take of the computer's sound
        // doesn't also hold the tracks playing along.
        let own = own_process_object();
        let exclude: Vec<CFNumber> = own.into_iter().map(|id| CFNumber::from(id as i64)).collect();
        let exclude = CFArray::from_CFTypes(&exclude);
        unsafe {
            let sel = |name: &std::ffi::CStr| sel_registerName(name.as_ptr());
            let send0: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let send_ptr: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let send_bool: unsafe extern "C" fn(*mut c_void, *const c_void, bool) =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let desc = send0(class, sel(c"alloc"));
            let desc = send_ptr(
                desc,
                sel(c"initStereoGlobalTapButExcludeProcesses:"),
                exclude.as_concrete_TypeRef() as *const c_void,
            );
            if desc.is_null() {
                return Err(unavailable());
            }
            // Private: only Tejp sees it, and it goes when Tejp does.
            send_bool(desc, sel(c"setPrivate:"), true);
            send_ptr(desc, sel(c"setName:"), CFString::new("Tejp").as_concrete_TypeRef() as *const c_void);
            let create: CreateTap = std::mem::transmute(create);
            let mut id: AudioObjectID = 0;
            let status = create(desc, &mut id);
            send0(desc, sel(c"release"));
            check(status, "tapping the computer's sound")?;
            let uid = match get_string(id, kAudioTapPropertyUID) {
                Ok(uid) => uid,
                Err(e) => {
                    SystemTap { id, uid: String::new() }.destroy();
                    return Err(e);
                }
            };
            Ok(SystemTap { id, uid })
        }
    }

    /// The rate the tap runs at: 48 kHz as seen on macOS 26, whatever the
    /// Mac's output runs at. It can't be changed, and an aggregate doesn't
    /// convert it: with a tap at another rate, reading any of the aggregate's
    /// inputs fails.
    pub fn sample_rate(&self) -> Result<f64, CaError> {
        get::<AudioStreamBasicDescription>(self.id, kAudioTapPropertyFormat, kAudioObjectPropertyScopeGlobal)
            .map(|f| f.mSampleRate)
    }

    fn destroy(&self) {
        let destroy = tap_fn(c"AudioHardwareDestroyProcessTap");
        if !destroy.is_null() {
            unsafe { (std::mem::transmute::<*mut c_void, DestroyTap>(destroy))(self.id) };
        }
    }
}

impl Drop for SystemTap {
    fn drop(&mut self) {
        self.destroy();
    }
}

/// Whether macOS lets this process (in fact the terminal it runs in) record
/// the computer's sound: Some(false) when it was denied, and a tap only hears
/// silence. A terminal without an audio-capture usage text in its Info.plist
/// (iTerm2) is never asked; it has to be added in System Settings by hand.
/// None when macOS won't say (TCC's preflight is private API, and it answers
/// "not asked yet" even for a terminal that is allowed).
pub fn audio_capture_allowed() -> Option<bool> {
    type Preflight = unsafe extern "C" fn(CFStringRef, *const c_void) -> i32;
    unsafe {
        let lib = libc::dlopen(c"/System/Library/PrivateFrameworks/TCC.framework/TCC".as_ptr(), libc::RTLD_LAZY);
        if lib.is_null() {
            return None;
        }
        let f = libc::dlsym(lib, c"TCCAccessPreflight".as_ptr());
        if f.is_null() {
            return None;
        }
        let service = CFString::new("kTCCServiceAudioCapture");
        // 0 granted, 1 denied, 2 not asked yet. "Not asked yet" says nothing:
        // a terminal allowed under System Audio Recording Only still gets 2,
        // and its tap records fine.
        match std::mem::transmute::<*mut c_void, Preflight>(f)(service.as_concrete_TypeRef(), ptr::null()) {
            0 => Some(true),
            1 => Some(false),
            _ => None,
        }
    }
}

/// This process as Core Audio knows it, if it does yet.
pub fn own_process_object() -> Option<AudioObjectID> {
    let a = addr(kAudioHardwarePropertyTranslatePIDToProcessObject, kAudioObjectPropertyScopeGlobal);
    let pid: libc::pid_t = std::process::id() as libc::pid_t;
    let mut id: AudioObjectID = 0;
    let mut size = 4u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject,
            &a,
            std::mem::size_of::<libc::pid_t>() as u32,
            &pid as *const libc::pid_t as *const c_void,
            &mut size,
            &mut id as *mut AudioObjectID as *mut c_void,
        )
    };
    (status == 0 && id != 0).then_some(id)
}

/// Which side of an aggregate device keeps the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Master {
    Input,
    Output,
}

/// A device's input gain that macOS lets us change, in dB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GainControl {
    pub device: AudioObjectID,
    /// 0 is the device's main control, n is channel n (1-based).
    pub element: u32,
    pub min_db: f32,
    pub max_db: f32,
}

fn input_addr(selector: u32, element: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: kAudioObjectPropertyScopeInput, mElement: element }
}

fn read_el<T: Copy + Default>(id: AudioObjectID, a: &AudioObjectPropertyAddress) -> Option<T> {
    let mut value = T::default();
    let mut size = std::mem::size_of::<T>() as u32;
    let status =
        unsafe { AudioObjectGetPropertyData(id, a, 0, ptr::null(), &mut size, &mut value as *mut T as *mut c_void) };
    (status == 0).then_some(value)
}

/// The gain control for input `channel` (0-based) of `device`: the channel's
/// own control if it has one, else the device's main input gain. None when the
/// gain is only on the hardware (most audio interfaces have knobs instead).
pub fn input_gain_control(device: AudioObjectID, channel: u32) -> Option<GainControl> {
    [channel + 1, kAudioObjectPropertyElementMain].into_iter().find_map(|element| {
        let a = input_addr(kAudioDevicePropertyVolumeDecibels, element);
        let mut settable = 0u8;
        let usable = unsafe {
            AudioObjectHasProperty(device, &a) != 0
                && AudioObjectIsPropertySettable(device, &a, &mut settable) == 0
                && settable != 0
        };
        if !usable {
            return None;
        }
        let range: AudioValueRange = read_el(device, &input_addr(kAudioDevicePropertyVolumeRangeDecibels, element))?;
        (range.mMaximum > range.mMinimum).then_some(GainControl {
            device,
            element,
            min_db: range.mMinimum as f32,
            max_db: range.mMaximum as f32,
        })
    })
}

pub fn gain_db(c: &GainControl) -> Option<f32> {
    read_el(c.device, &input_addr(kAudioDevicePropertyVolumeDecibels, c.element))
}

/// Set the gain (clamped to its range). Returns the gain the device reports after.
pub fn set_gain_db(c: &GainControl, db: f32) -> Result<f32, CaError> {
    let a = input_addr(kAudioDevicePropertyVolumeDecibels, c.element);
    let value = db.clamp(c.min_db, c.max_db);
    let status =
        unsafe { AudioObjectSetPropertyData(c.device, &a, 0, ptr::null(), 4, &value as *const f32 as *const c_void) };
    check(status, "setting the input gain")?;
    Ok(gain_db(c).unwrap_or(value))
}

pub fn destroy_aggregate(id: AudioObjectID) {
    unsafe {
        AudioHardwareDestroyAggregateDevice(id);
    }
}

/// A HAL output unit running one device in duplex (input and output together).
pub struct HalUnit {
    pub unit: AudioUnit,
    initialized: bool,
    started: bool,
}

// The unit handle is only used from the thread that owns `HalUnit`, plus Core
// Audio's own render thread through `AudioUnitRender`, which is allowed.
unsafe impl Send for HalUnit {}

impl HalUnit {
    /// Create and configure a duplex HAL unit: `in_channels` non-interleaved float
    /// inputs, stereo non-interleaved float output, at `rate`. `out_offset` is the
    /// first device output channel to use for the stereo pair.
    pub fn new(
        device: AudioObjectID,
        rate: f64,
        in_channels: u32,
        device_outputs: u32,
        out_offset: u32,
    ) -> Result<Self, CaError> {
        let desc = AudioComponentDescription {
            componentType: kAudioUnitType_Output,
            componentSubType: kAudioUnitSubType_HALOutput,
            componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        let comp = unsafe { AudioComponentFindNext(ptr::null_mut(), &desc) };
        if comp.is_null() {
            return Err(CaError { what: "HAL output unit not found".into(), status: -1 });
        }
        let mut unit: AudioUnit = ptr::null_mut();
        check(unsafe { AudioComponentInstanceNew(comp, &mut unit) }, "creating audio unit")?;
        let hal = HalUnit { unit, initialized: false, started: false };

        let on: u32 = 1;
        hal.set_prop(kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1, &on, "enabling input")?;
        hal.set_prop(kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, 0, &on, "enabling output")?;
        hal.set_prop(kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &device, "selecting device")?;

        let format = |channels: u32| AudioStreamBasicDescription {
            mSampleRate: rate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked | kAudioFormatFlagIsNonInterleaved,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: channels,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        // Client side of the input bus is its output scope, and vice versa.
        hal.set_prop(kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 1, &format(in_channels), "input format")?;
        hal.set_prop(kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &format(2), "output format")?;

        if out_offset > 0 && device_outputs >= out_offset + 2 {
            let mut map = vec![-1i32; device_outputs as usize];
            map[out_offset as usize] = 0;
            map[out_offset as usize + 1] = 1;
            let status = unsafe {
                AudioUnitSetProperty(
                    unit,
                    kAudioOutputUnitProperty_ChannelMap,
                    kAudioUnitScope_Output,
                    0,
                    map.as_ptr() as *const c_void,
                    (map.len() * 4) as u32,
                )
            };
            check(status, "setting output channel map")?;
        }

        let max_frames: u32 = crate::rt::MAX_FRAMES as u32;
        hal.set_prop(kAudioUnitProperty_MaximumFramesPerSlice, kAudioUnitScope_Global, 0, &max_frames, "max frames")?;
        Ok(hal)
    }

    fn set_prop<T>(&self, id: u32, scope: u32, element: u32, value: &T, what: &str) -> Result<(), CaError> {
        let status = unsafe {
            AudioUnitSetProperty(
                self.unit,
                id,
                scope,
                element,
                value as *const T as *const c_void,
                std::mem::size_of::<T>() as u32,
            )
        };
        check(status, what)
    }

    pub fn set_render_callback(&self, proc_: AURenderCallback, ref_con: *mut c_void) -> Result<(), CaError> {
        let cb = AURenderCallbackStruct { inputProc: proc_, inputProcRefCon: ref_con };
        self.set_prop(kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &cb, "render callback")
    }

    pub fn start(&mut self) -> Result<(), CaError> {
        check(unsafe { AudioUnitInitialize(self.unit) }, "initializing audio unit")?;
        self.initialized = true;
        check(unsafe { AudioOutputUnitStart(self.unit) }, "starting audio")?;
        self.started = true;
        Ok(())
    }

    /// Stop or start the device, leaving everything else as it is.
    pub fn pause(&self, paused: bool) {
        unsafe {
            if paused {
                AudioOutputUnitStop(self.unit);
            } else {
                AudioOutputUnitStart(self.unit);
            }
        }
    }

    pub fn stop(&mut self) {
        unsafe {
            if self.started {
                AudioOutputUnitStop(self.unit);
                self.started = false;
            }
            if self.initialized {
                AudioUnitUninitialize(self.unit);
                self.initialized = false;
            }
        }
    }
}

impl Drop for HalUnit {
    fn drop(&mut self) {
        self.stop();
        unsafe {
            AudioComponentInstanceDispose(self.unit);
        }
    }
}
