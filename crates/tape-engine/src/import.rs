//! Importing a song from audio files, typically stems exported from another DAW.
//!
//! Each file becomes one track: decoded by Core Audio (WAV, AIFF, CAF, MP3, AAC,
//! Apple Lossless, and FLAC on macOS 10.13 and later), converted to the song's
//! rate, mixed to mono and written as a 24-bit take that starts at zero.
//! Track names are guessed from the file names (see [`track_names`]).

#![allow(non_upper_case_globals)]

use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;

use core_foundation::base::TCFType;
use core_foundation::url::{CFURL, CFURLRef};
use tape_core::{NUM_TRACKS, Segment, Session};

use crate::ca::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, OSStatus, fourcc, kAudioFormatFlagIsFloat,
    kAudioFormatFlagIsPacked, kAudioFormatLinearPCM,
};
use crate::disk::f32_to_24;
use crate::project::Project;

/// File name extensions offered and accepted.
pub const AUDIO_EXTENSIONS: &[&str] =
    &["wav", "wave", "bwf", "aif", "aiff", "aifc", "caf", "mp3", "m4a", "aac", "flac"];

pub fn is_audio_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

// ---------------------------------------------------------------------------
// Choosing files

/// Show the Mac's file window, where the user picks audio files or a folder.
/// Returns the chosen paths (empty if cancelled). A folder stands for the
/// audio files directly inside it.
pub fn choose_files() -> Result<Vec<PathBuf>, String> {
    let types = AUDIO_EXTENSIONS.iter().map(|e| format!("\"{e}\"")).collect::<Vec<_>>().join(",");
    let script = format!(
        r#"ObjC.import("AppKit");
var app = $.NSApplication.sharedApplication;
app.setActivationPolicy(1); // accessory: no Dock icon
app.activateIgnoringOtherApps(true);
var p = $.NSOpenPanel.openPanel;
p.canChooseFiles = true;
p.canChooseDirectories = true;
p.allowsMultipleSelection = true;
p.allowedFileTypes = $([{types}]);
p.title = "Import song";
p.message = "Choose up to {NUM_TRACKS} audio files, one per track, or a folder of stems";
p.prompt = "Import";
var out = [];
if (p.runModal == 1) {{ // OK
  var urls = p.URLs;
  for (var i = 0; i < urls.count; i++) out.push(urls.objectAtIndex(i).path.js);
}}
out.join("\n");"#
    );
    let output = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", &script])
        .output()
        .map_err(|e| format!("Couldn't open the file window: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Couldn't open the file window: {}", err.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect())
}

/// The audio files the user chose, in track order (see [`track_order`]):
/// folders are replaced by the audio files in them. Other files are left out.
pub fn audio_files(chosen: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for path in chosen {
        if path.is_dir() {
            let inside = fs::read_dir(path)
                .map(|d| d.flatten().map(|e| e.path()).filter(|p| is_audio_file(p) && !is_hidden(p)).collect())
                .unwrap_or_default();
            files.extend::<Vec<PathBuf>>(inside);
        } else if is_audio_file(path) {
            files.push(path.clone());
        }
    }
    files.sort_by_key(|p| track_order(p));
    files.dedup();
    files
}

/// Files in track order: by name with numbers counted ("2 Bass" before
/// "10 Keys", so a DAW's track numbers decide), then left before right
/// ("OH L" before "OH R").
fn track_order(path: &Path) -> (Vec<(u64, String)>, u8) {
    let words = words_of(&file_stem(path));
    let side = match words.last().map(|w| w.to_ascii_lowercase()).as_deref() {
        Some("l" | "left") => 0,
        Some("r" | "right") => 2,
        _ => 1,
    };
    let name = if side == 1 || words.len() < 2 { words.join(" ") } else { words[..words.len() - 1].join(" ") };
    (natural_key(&name), side)
}

fn is_hidden(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

/// Sort "2 Bass" before "10 Keys".
fn natural_key(name: &str) -> Vec<(u64, String)> {
    let mut key = Vec::new();
    let mut chars = name.chars().peekable();
    while chars.peek().is_some() {
        let mut digits = String::new();
        while let Some(c) = chars.peek().filter(|c| c.is_ascii_digit()) {
            digits.push(*c);
            chars.next();
        }
        let mut text = String::new();
        while let Some(c) = chars.peek().filter(|c| !c.is_ascii_digit()) {
            text.push(c.to_ascii_lowercase());
            chars.next();
        }
        key.push((digits.parse().unwrap_or(0), text));
    }
    key
}

// ---------------------------------------------------------------------------
// Track names

/// One file's guessed track: its name (at most `max` characters) and its pan,
/// when the name says left or right ("OH L", "Gtr_Right").
#[derive(Debug, Clone, PartialEq)]
pub struct TrackGuess {
    pub name: String,
    pub pan: f32,
}

/// Guess track names from file names. There is no formal standard for stem
/// names, but exports follow a few habits that this undoes:
///
/// - a track number first: "01 Kick", "1-Kick" (Ableton), "03_Bass";
/// - the song or artist name repeated in every file: "MySong_Kick",
///   "Artist - Song - Vocals" (Logic and Pro Tools put the project name first);
/// - technical words: "Stem", "Bounce", "Print", "120bpm", "48k", "24bit", "Mono";
/// - Logic's region numbers, "Bass#01".
///
/// What is left is kept as typed when it fits; longer names are shortened with
/// the usual studio abbreviations ("Lead Vocal" becomes "LdVox",
/// "Acoustic Guitar" "AcGtr", "Overheads" "OH").
pub fn track_names(files: &[PathBuf], max: usize) -> Vec<TrackGuess> {
    let words: Vec<Vec<String>> = files.iter().map(|f| words_of(&file_stem(f))).collect();
    let words = strip_shared(words);
    let mut guesses: Vec<TrackGuess> = words
        .into_iter()
        .enumerate()
        .map(|(i, w)| {
            let mut words: Vec<String> = w.into_iter().filter(|w| !is_noise(w)).collect();
            if words.is_empty() {
                // Nothing but noise: fall back to the whole file name.
                words = words_of(&file_stem(&files[i]));
            }
            let pan = match words.last().map(|w| w.to_ascii_lowercase()).as_deref() {
                Some("l" | "left") => -1.0,
                Some("r" | "right") => 1.0,
                _ => 0.0,
            };
            TrackGuess { name: shorten(&words, max), pan }
        })
        .collect();
    unique(&mut guesses, max);
    guesses
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Split a file name into words at spaces, underscores, dashes and brackets.
/// Dots split too unless they join letters ("El.Bass", Tejp's own exports).
fn words_of(name: &str) -> Vec<String> {
    let name = strip_region_number(name);
    let chars: Vec<char> = name.chars().collect();
    let mut words = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let joins_letters =
            c == '.' && i > 0 && chars[i - 1].is_alphabetic() && chars.get(i + 1).is_some_and(|n| n.is_alphabetic());
        if c.is_alphanumeric() || joins_letters || c == '&' || c == '+' || c == '\'' {
            word.push(c);
        } else if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// "Bass#01" → "Bass", "Bass.1" stays (only Logic's # marker is removed).
fn strip_region_number(name: &str) -> &str {
    match name.rfind('#') {
        Some(i) if name[i + 1..].chars().all(|c| c.is_ascii_digit()) => &name[..i],
        _ => name,
    }
}

/// Drop words every file starts or ends with (song, artist, date), and a
/// leading track number. Only with two or more files, and never all of a name.
fn strip_shared(mut words: Vec<Vec<String>>) -> Vec<Vec<String>> {
    for w in &mut words {
        if w.len() > 1 && is_number(&w[0]) {
            w.remove(0);
        }
    }
    if words.len() < 2 {
        return words;
    }
    let same = |a: &String, b: &String| a.eq_ignore_ascii_case(b);
    loop {
        let first = &words[0];
        let shared = !first.is_empty()
            && words.iter().all(|w| w.len() > 1 && same(&w[0], &first[0]))
            && !is_name_part(&first[0])
            && words.iter().all(|w| names_something(&w[1..]));
        if !shared {
            break;
        }
        for w in &mut words {
            w.remove(0);
        }
        // "Song - 01 Kick": a number may follow the song name.
        for w in &mut words {
            if w.len() > 1 && is_number(&w[0]) {
                w.remove(0);
            }
        }
    }
    loop {
        let first = &words[0];
        let shared = !first.is_empty()
            && words.iter().all(|w| w.len() > 1 && same(w.last().unwrap(), first.last().unwrap()))
            && !is_name_part(first.last().unwrap())
            && words.iter().all(|w| names_something(&w[..w.len() - 1]));
        if !shared {
            break;
        }
        for w in &mut words {
            w.pop();
        }
    }
    words
}

/// Whether words say more than a side or a number: "OH L" and "OH R" keep
/// their shared "OH".
fn names_something(words: &[String]) -> bool {
    words.iter().any(|w| !is_name_part(w) && !is_number(w) && !is_noise(w))
}

/// Words that tell tracks apart even when every file has them: an "L" shared
/// by two left channels is not the song's name.
fn is_name_part(word: &str) -> bool {
    matches!(word.to_ascii_lowercase().as_str(), "l" | "r" | "left" | "right")
}

fn is_number(word: &str) -> bool {
    word.chars().all(|c| c.is_ascii_digit())
}

/// Words about the file rather than the instrument.
fn is_noise(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    let unit = |suffix: &str| {
        w.strip_suffix(suffix).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '.'))
    };
    matches!(
        w.as_str(),
        "stem"
            | "stems"
            | "bounce"
            | "bounced"
            | "print"
            | "printed"
            | "export"
            | "exported"
            | "audio"
            | "track"
            | "mono"
            | "stereo"
            | "st"
            | "final"
            | "master"
            | "wav"
            | "aif"
            | "aiff"
    ) || unit("bpm")
        || unit("k")
        || unit("khz")
        || unit("hz")
        || unit("bit")
        || unit("b")
}

/// Studio abbreviations, used only when a name is too long.
fn abbreviation(word: &str) -> Option<&'static str> {
    Some(match word.to_ascii_lowercase().as_str() {
        "vocal" | "vocals" | "voice" | "voc" | "vox" => "Vox",
        "lead" | "main" => "Ld",
        "backing" | "background" | "backings" => "B",
        "harmony" | "harmonies" => "Harm",
        "choir" => "Choir",
        "guitar" | "guitars" | "gtrs" => "Gtr",
        "acoustic" => "Ac",
        "electric" => "El",
        "rhythm" => "Rhy",
        "keyboard" | "keyboards" => "Keys",
        "piano" => "Pno",
        "organ" => "Org",
        "synth" | "synths" | "synthesizer" => "Syn",
        "drums" | "drum" | "drumkit" => "Drums",
        "overhead" | "overheads" => "OH",
        "snare" => "Snr",
        "hihat" | "hihats" | "hats" => "HH",
        "cymbals" => "Cym",
        "percussion" => "Perc",
        "tambourine" => "Tamb",
        "shaker" => "Shkr",
        "room" | "rooms" => "Rm",
        "strings" => "Str",
        "brass" => "Brass",
        "horns" | "horn" => "Horn",
        "trumpet" => "Tpt",
        "trombone" => "Tbn",
        "saxophone" | "sax" => "Sax",
        "violin" => "Vln",
        "cello" => "Vc",
        "effects" | "effect" | "sfx" => "FX",
        "left" => "L",
        "right" => "R",
        "double" | "doubled" | "dbl" => "Dbl",
        "bass" => "Bass",
        "kick" => "Kick",
        _ => return None,
    })
}

/// A name that fits in `max` characters.
fn shorten(words: &[String], max: usize) -> String {
    let fits = |s: &str| s.chars().count() <= max;
    let plain = words.join(" ");
    if fits(&plain) {
        return plain;
    }
    let short: Vec<String> =
        words.iter().map(|w| abbreviation(w).map(str::to_string).unwrap_or_else(|| w.clone())).collect();
    // "Lead Vocal 2" → "LdVox 2": words run together, numbers and sides stay apart.
    let mut joined = String::new();
    for (i, w) in short.iter().enumerate() {
        let separate = i > 0 && (is_number(w) || w.len() == 1 && is_name_part(w));
        if separate {
            joined.push(' ');
        }
        let mut c = w.chars();
        if let Some(first) = c.next() {
            joined.extend(first.to_uppercase());
            joined.extend(c);
        }
    }
    if fits(&joined) {
        return joined;
    }
    // Keep a trailing number or side ("Strings 2" → "Strin 2").
    let tail = short.last().filter(|w| short.len() > 1 && (is_number(w) || is_name_part(w)));
    match tail {
        Some(t) if t.chars().count() + 2 < max => {
            let head: String = joined.chars().take(max - t.chars().count() - 1).collect();
            format!("{} {t}", head.trim_end())
        }
        _ => joined.chars().take(max).collect::<String>().trim_end().to_string(),
    }
}

/// Number repeated names: "Gtr", "Gtr" → "Gtr 1", "Gtr 2".
fn unique(guesses: &mut [TrackGuess], max: usize) {
    for i in 0..guesses.len() {
        let name = guesses[i].name.clone();
        let same: Vec<usize> = (0..guesses.len()).filter(|&j| guesses[j].name == name).collect();
        if same.len() < 2 {
            continue;
        }
        for (n, &j) in same.iter().enumerate() {
            let suffix = format!(" {}", n + 1);
            let room = max.saturating_sub(suffix.chars().count());
            let head: String = name.chars().take(room).collect();
            guesses[j].name = format!("{}{suffix}", head.trim_end());
        }
    }
}

// ---------------------------------------------------------------------------
// Decoding (Core Audio's ExtAudioFile: any format the system can read)

type ExtAudioFileRef = *mut c_void;

const kExtAudioFileProperty_FileDataFormat: u32 = fourcc(b"ffmt");
const kExtAudioFileProperty_ClientDataFormat: u32 = fourcc(b"cfmt");
const kExtAudioFileProperty_FileLengthFrames: u32 = fourcc(b"#frm");
const kExtAudioFileProperty_AudioConverter: u32 = fourcc(b"acnv");
const kExtAudioFileProperty_ConverterConfig: u32 = fourcc(b"accf");
const kAudioConverterSampleRateConverterQuality: u32 = fourcc(b"srcq");
const kAudioConverterQuality_Max: u32 = 0x7F;

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn ExtAudioFileOpenURL(url: CFURLRef, out: *mut ExtAudioFileRef) -> OSStatus;
    fn ExtAudioFileDispose(file: ExtAudioFileRef) -> OSStatus;
    fn ExtAudioFileGetProperty(file: ExtAudioFileRef, id: u32, size: *mut u32, data: *mut c_void) -> OSStatus;
    fn ExtAudioFileSetProperty(file: ExtAudioFileRef, id: u32, size: u32, data: *const c_void) -> OSStatus;
    fn ExtAudioFileRead(file: ExtAudioFileRef, frames: *mut u32, data: *mut AudioBufferList) -> OSStatus;
    fn AudioConverterSetProperty(conv: *mut c_void, id: u32, size: u32, data: *const c_void) -> OSStatus;
}

/// An open audio file.
struct AudioFile(ExtAudioFileRef);

impl Drop for AudioFile {
    fn drop(&mut self) {
        unsafe { ExtAudioFileDispose(self.0) };
    }
}

impl AudioFile {
    fn open(path: &Path) -> Result<AudioFile, String> {
        let url = CFURL::from_path(path, false).ok_or("not a file path")?;
        let mut file: ExtAudioFileRef = ptr::null_mut();
        let status = unsafe { ExtAudioFileOpenURL(url.as_concrete_TypeRef(), &mut file) };
        if status != 0 || file.is_null() {
            return Err("not an audio file this Mac can read".into());
        }
        Ok(AudioFile(file))
    }

    fn get<T: Default>(&self, id: u32) -> Option<T> {
        let mut value = T::default();
        let mut size = size_of::<T>() as u32;
        let status = unsafe { ExtAudioFileGetProperty(self.0, id, &mut size, &mut value as *mut T as *mut c_void) };
        (status == 0).then_some(value)
    }

    fn set<T>(&self, id: u32, value: &T) -> Result<(), String> {
        let status =
            unsafe { ExtAudioFileSetProperty(self.0, id, size_of::<T>() as u32, value as *const T as *const c_void) };
        if status == 0 { Ok(()) } else { Err(format!("Core Audio error {status}")) }
    }
}

/// What a file holds, before importing it.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioInfo {
    pub sample_rate: u32,
    pub channels: u32,
    /// Length in frames at the file's own rate.
    pub frames: u64,
}

pub fn probe(path: &Path) -> Result<AudioInfo, String> {
    let file = AudioFile::open(path)?;
    let format: AudioStreamBasicDescription =
        file.get(kExtAudioFileProperty_FileDataFormat).ok_or("can't read its format")?;
    let frames: i64 = file.get(kExtAudioFileProperty_FileLengthFrames).unwrap_or(0);
    if format.mChannelsPerFrame == 0 || format.mSampleRate <= 0.0 {
        return Err("has no audio".into());
    }
    Ok(AudioInfo {
        sample_rate: format.mSampleRate.round() as u32,
        channels: format.mChannelsPerFrame,
        frames: frames.max(0) as u64,
    })
}

/// Decode `path` at `rate` into 24-bit mono WAVs: with one destination the
/// channels mixed to mono, with two the left and right channels (a mono file
/// goes to both). Returns the number of frames written.
fn convert(path: &Path, rate: u32, dests: &[PathBuf]) -> Result<u64, String> {
    let file = AudioFile::open(path)?;
    let source: AudioStreamBasicDescription =
        file.get(kExtAudioFileProperty_FileDataFormat).ok_or("can't read its format")?;
    let channels = source.mChannelsPerFrame.max(1);
    let client = AudioStreamBasicDescription {
        mSampleRate: rate as f64,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 4 * channels,
        mFramesPerPacket: 1,
        mBytesPerFrame: 4 * channels,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    file.set(kExtAudioFileProperty_ClientDataFormat, &client).map_err(|e| format!("can't be converted: {e}"))?;
    if source.mSampleRate.round() as u32 != rate {
        // Best quality rate conversion; worth it for a one-off import.
        if let Some(conv) = file.get::<usize>(kExtAudioFileProperty_AudioConverter).filter(|c| *c != 0) {
            let quality = kAudioConverterQuality_Max;
            let ok = unsafe {
                AudioConverterSetProperty(
                    conv as *mut c_void,
                    kAudioConverterSampleRateConverterQuality,
                    4,
                    &quality as *const u32 as *const c_void,
                )
            };
            if ok == 0 {
                let none: *const c_void = ptr::null();
                let _ = file.set(kExtAudioFileProperty_ConverterConfig, &none);
            }
        }
    }

    let spec =
        hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
    let mut outs = dests
        .iter()
        .map(|d| hound::WavWriter::create(d, spec).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    const CHUNK: usize = 16_384;
    let mut buf = vec![0f32; CHUNK * channels as usize];
    let gain = 1.0 / channels as f32;
    let mut total = 0u64;
    loop {
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: channels,
                mDataByteSize: (buf.len() * 4) as u32,
                mData: buf.as_mut_ptr() as *mut c_void,
            }],
        };
        let mut frames = CHUNK as u32;
        let status = unsafe { ExtAudioFileRead(file.0, &mut frames, &mut list) };
        if status != 0 {
            return Err(format!("stopped reading after {total} frames (Core Audio error {status})"));
        }
        if frames == 0 {
            break;
        }
        for frame in buf[..frames as usize * channels as usize].chunks_exact(channels as usize) {
            if let [left, right] = outs.as_mut_slice() {
                let r = frame.get(1).copied().unwrap_or(frame[0]);
                left.write_sample(f32_to_24(frame[0])).map_err(|e| e.to_string())?;
                right.write_sample(f32_to_24(r)).map_err(|e| e.to_string())?;
            } else {
                // Mono as the average of the channels: a centred sound keeps its level.
                let s: f32 = frame.iter().sum::<f32>() * gain;
                outs[0].write_sample(f32_to_24(s)).map_err(|e| e.to_string())?;
            }
        }
        total += frames as u64;
    }
    for out in outs {
        out.finalize().map_err(|e| e.to_string())?;
    }
    Ok(total)
}

// ---------------------------------------------------------------------------
// Making the song

/// One mixer strip to import: a mono file on one track, or a stereo track on
/// a pair (1–2, 3–4…) from a stereo file or from two mono files, left and right.
#[derive(Debug, Clone)]
pub struct ImportTrack {
    pub file: PathBuf,
    /// The right side, when two mono files ("OH L", "OH R") make one stereo track.
    pub right: Option<PathBuf>,
    pub name: String,
    pub pan: f32,
    pub info: AudioInfo,
}

impl ImportTrack {
    pub fn stereo(&self) -> bool {
        self.right.is_some() || self.info.channels == 2
    }

    /// How many of the 8 tracks it takes.
    pub fn width(&self) -> usize {
        if self.stereo() { 2 } else { 1 }
    }
}

/// The files to import as strips: names guessed from the file names (see
/// [`track_names`]), each file checked, and "… L" / "… R" files side by side
/// joined into one stereo track.
pub fn prepare(files: Vec<PathBuf>, max_name: usize) -> Result<Vec<ImportTrack>, String> {
    let guesses = track_names(&files, max_name);
    let mut tracks: Vec<ImportTrack> = Vec::new();
    for (file, guess) in files.into_iter().zip(guesses) {
        let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let info = probe(&file).map_err(|e| format!("{}: {e}", name_of(&file)))?;
        // A right side after its left side: the two become one stereo track.
        if let Some(left) = tracks.last_mut()
            && guess.pan > 0.0
            && left.pan < 0.0
            && left.right.is_none()
            && left.info.channels == 1
            && info.channels == 1
            && without_side(&left.name) == without_side(&guess.name)
        {
            left.name = without_side(&left.name).to_string();
            left.pan = 0.0;
            left.info.frames = left.info.frames.max(info.frames);
            left.right = Some(file);
            continue;
        }
        let pan = if info.channels == 2 { 0.0 } else { guess.pan };
        tracks.push(ImportTrack { file, right: None, name: guess.name, pan, info });
    }
    Ok(tracks)
}

/// "OH L" → "OH", "Gtr Right" → "Gtr".
fn without_side(name: &str) -> &str {
    match name.rsplit_once(' ') {
        Some((base, side)) if is_name_part(side) && !base.trim().is_empty() => base.trim_end(),
        _ => name,
    }
}

/// Which track each strip starts on: stereo strips on a pair (1–2, 3–4…),
/// in the order given. When that leaves too many gaps, mono strips fill the
/// gaps left before them. Err when they don't fit on the 8 tracks.
pub fn placement(tracks: &[ImportTrack]) -> Result<Vec<usize>, String> {
    place(tracks, false).or_else(|| place(tracks, true)).ok_or_else(|| {
        let needed: usize = tracks.iter().map(ImportTrack::width).sum();
        format!(
            "That needs {needed} tracks (a stereo file takes two), and a song has {NUM_TRACKS}: \
             choose fewer files, or combine some stems first"
        )
    })
}

fn place(tracks: &[ImportTrack], fill_gaps: bool) -> Option<Vec<usize>> {
    let mut used = [false; NUM_TRACKS];
    let mut next: usize = 0;
    let mut out = Vec::new();
    for t in tracks {
        let from = if fill_gaps { 0 } else { next };
        let at = if t.stereo() {
            (from.next_multiple_of(2)..NUM_TRACKS).step_by(2).find(|&p| !used[p] && !used[p + 1])
        } else {
            (from..NUM_TRACKS).find(|&p| !used[p])
        }?;
        used[at..at + t.width()].fill(true);
        next = next.max(at + t.width());
        out.push(at);
    }
    Some(out)
}

/// The rate for a song made from these files: their own rate when they share
/// 44.1 or 48 kHz (no conversion), otherwise `fallback`.
pub fn song_rate(tracks: &[ImportTrack], fallback: u32) -> u32 {
    let first = tracks.first().map(|t| t.info.sample_rate);
    match first {
        Some(r @ (44_100 | 48_000)) if tracks.iter().all(|t| t.info.sample_rate == r) => r,
        _ => fallback,
    }
}

/// Create the song folder `dir` with one track per file. `progress` is called
/// before each file with its index. On failure the folder is removed again.
pub fn import_song(
    dir: &Path,
    tracks: &[ImportTrack],
    rate: u32,
    mut progress: impl FnMut(usize),
) -> Result<(), String> {
    if tracks.is_empty() {
        return Err("Choose at least one file".into());
    }
    placement(tracks)?;
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    let result = write_song(dir, tracks, rate, &mut progress);
    if result.is_err() {
        let _ = fs::remove_dir_all(dir);
    }
    result
}

fn write_song(dir: &Path, tracks: &[ImportTrack], rate: u32, progress: &mut dyn FnMut(usize)) -> Result<(), String> {
    let audio = dir.join("audio");
    fs::create_dir_all(&audio).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("mixdown")).map_err(|e| e.to_string())?;
    let mut session = Session::new(rate);
    let mut take = 0;
    for (i, (t, at)) in tracks.iter().zip(placement(tracks)?).enumerate() {
        progress(i);
        // One mono take per track; the file names count tracks from 1.
        let files: Vec<String> = (at..at + t.width())
            .map(|track| {
                take += 1;
                format!("take-{take:04}-t{}.wav", track + 1)
            })
            .collect();
        let paths: Vec<PathBuf> = files.iter().map(|f| audio.join(f)).collect();
        let label = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let frames: Vec<u64> = match &t.right {
            Some(right) => vec![
                convert(&t.file, rate, &paths[..1]).map_err(|e| format!("{}: {e}", label(&t.file)))?,
                convert(right, rate, &paths[1..]).map_err(|e| format!("{}: {e}", label(right)))?,
            ],
            None => {
                let n = convert(&t.file, rate, &paths).map_err(|e| format!("{}: {e}", label(&t.file)))?;
                vec![n; paths.len()]
            }
        };
        session.tracks[at].name = t.name.clone();
        session.tracks[at].pan = t.pan;
        if t.stereo() {
            session.tracks[at].linked = true;
            session.tracks[at + 1].pan = t.pan;
        }
        for (k, (file, frames)) in files.into_iter().zip(frames).enumerate() {
            if frames > 0 {
                let first_take = take + 1 - t.width() as u32 + k as u32;
                // One pass: undo removes the whole import.
                session.tracks[at + k].segments.push(Segment {
                    take: first_take,
                    file,
                    start: 0,
                    offset: 0,
                    length: frames,
                    pass: 1,
                });
            }
        }
    }
    session.next_take = take + 1;
    Project { dir: dir.to_path_buf(), session }.save().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {

    fn strip(name: &str, channels: u32) -> ImportTrack {
        ImportTrack {
            file: PathBuf::from(format!("{name}.wav")),
            right: None,
            name: name.into(),
            pan: 0.0,
            info: AudioInfo { sample_rate: 48_000, channels, frames: 10 },
        }
    }

    #[test]
    fn stereo_files_go_on_pairs_in_order() {
        let t = [strip("Kick", 1), strip("Keys", 2), strip("Bass", 1), strip("Vox", 1)];
        assert_eq!(placement(&t).unwrap(), [0, 2, 4, 5], "track 2 is left free to keep the order");
        // Too many for in order: a mono strip fills the gap instead.
        let t = [strip("Kick", 1), strip("Keys", 2), strip("Pad", 2), strip("Gtr", 2), strip("Vox", 1)];
        assert_eq!(placement(&t).unwrap(), [0, 2, 4, 6, 1]);
        let t = [strip("A", 2), strip("B", 2), strip("C", 2), strip("D", 2), strip("E", 1)];
        assert!(placement(&t).unwrap_err().contains("needs 9 tracks"));
    }

    #[test]
    fn left_and_right_files_are_joined_when_read() {
        let dir = std::env::temp_dir().join(format!("tejp-lr-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let files: Vec<PathBuf> = ["01 Kick.wav", "02 OH L.wav", "03 OH R.wav"].iter().map(|n| dir.join(n)).collect();
        for f in &files {
            let mut w = hound::WavWriter::create(f, spec).unwrap();
            for _ in 0..100 {
                w.write_sample(1i16).unwrap();
            }
            w.finalize().unwrap();
        }
        let t = prepare(files.clone(), 7).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!((t[1].name.as_str(), t[1].pan, t[1].right.as_ref()), ("OH", 0.0, Some(&files[2])));
        assert_eq!(placement(&t).unwrap(), [0, 2]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn left_and_right_files_become_one_stereo_track() {
        assert_eq!(without_side("OH L"), "OH");
        assert_eq!(without_side("Gtr Right"), "Gtr");
        assert_eq!(without_side("L"), "L");
        assert_eq!(without_side("Bass"), "Bass");
    }

    use super::*;

    fn names(files: &[&str]) -> Vec<String> {
        let paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        track_names(&paths, 7).into_iter().map(|g| g.name).collect()
    }

    #[test]
    fn track_numbers_and_song_names_are_dropped() {
        assert_eq!(
            names(&["My Song_01_Kick.wav", "My Song_02_Snare.wav", "My Song_03_Bass.wav"]),
            ["Kick", "Snare", "Bass"]
        );
        assert_eq!(names(&["1-Kick.wav", "2-Bass.wav", "10-Keys.wav"]), ["Kick", "Bass", "Keys"]);
        assert_eq!(names(&["Artist - Song - Drums.aif", "Artist - Song - Vocals.aif"]), ["Drums", "Vocals"]);
    }

    #[test]
    fn technical_words_and_region_numbers_are_dropped() {
        assert_eq!(names(&["Bass#01.wav", "Keys#02.wav"]), ["Bass", "Keys"]);
        assert_eq!(names(&["Kick_120bpm_48k_24bit.wav", "Snare Stem 120BPM.wav"]), ["Kick", "Snare"]);
    }

    #[test]
    fn long_names_use_studio_abbreviations() {
        assert_eq!(
            names(&["Lead Vocal.wav", "Backing Vocals.wav", "Acoustic Guitar.wav", "Overheads.wav"]),
            ["LdVox", "BVox", "AcGtr", "OH"]
        );
        assert_eq!(names(&["Electric Guitar 2.wav"]), ["ElGtr 2"]);
        assert!(names(&["Glockenspiel.wav"])[0].chars().count() <= 7);
    }

    #[test]
    fn short_names_and_tejp_exports_are_kept() {
        assert_eq!(names(&["01 El.Bass.wav", "02 Kick In.wav", "03 Gtr.wav"]), ["El.Bass", "Kick In", "Gtr"]);
    }

    #[test]
    fn sides_pan_and_repeats_are_numbered() {
        let paths: Vec<PathBuf> = ["OH L.wav", "OH R.wav", "Gtr.wav", "Gtr.aif"].iter().map(PathBuf::from).collect();
        let g = track_names(&paths, 7);
        assert_eq!((g[0].name.as_str(), g[0].pan), ("OH L", -1.0));
        assert_eq!((g[1].name.as_str(), g[1].pan), ("OH R", 1.0));
        assert_eq!((g[2].name.as_str(), g[3].name.as_str()), ("Gtr 1", "Gtr 2"));
    }

    #[test]
    fn files_are_in_track_order_left_before_right() {
        let dir = std::env::temp_dir().join(format!("tape-test-order-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let names = [
            "Song_06_OH R.wav",
            "Song_01_Kick.wav",
            "Song_05_OH L.wav",
            "Gtr Right.wav",
            "Gtr Left.wav",
            "Song_10_Keys.wav",
        ];
        for n in names {
            fs::write(dir.join(n), b"").unwrap();
        }
        // Chosen one by one, in any order.
        let chosen: Vec<PathBuf> = names.iter().map(|n| dir.join(n)).collect();
        let order: Vec<String> =
            audio_files(&chosen).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(
            order,
            [
                "Gtr Left.wav",
                "Gtr Right.wav",
                "Song_01_Kick.wav",
                "Song_05_OH L.wav",
                "Song_06_OH R.wav",
                "Song_10_Keys.wav"
            ]
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn folders_sort_naturally() {
        let mut v = vec!["10 Keys", "2 Bass", "1 Kick"];
        v.sort_by_key(|n| natural_key(n));
        assert_eq!(v, ["1 Kick", "2 Bass", "10 Keys"]);
    }

    #[test]
    fn stereo_files_become_mono_tracks_at_the_song_rate() {
        let dir = std::env::temp_dir().join(format!("tape-test-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("02 Bass.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&src, spec).unwrap();
        for _ in 0..44_100 {
            w.write_sample(8000i16).unwrap();
            w.write_sample(-4000i16).unwrap();
        }
        w.finalize().unwrap();

        let info = probe(&src).unwrap();
        assert_eq!(info, AudioInfo { sample_rate: 44_100, channels: 2, frames: 44_100 });
        let track = ImportTrack { file: src, right: None, name: "Bass".into(), pan: 0.0, info };
        assert_eq!(song_rate(std::slice::from_ref(&track), 48_000), 44_100);

        let song = dir.join("Imported");
        import_song(&song, &[track], 48_000, |_| {}).unwrap();
        let text = fs::read_to_string(song.join("session.json")).unwrap();
        let session: Session = serde_json::from_str(&text).unwrap();
        assert_eq!(session.sample_rate, 48_000);
        assert_eq!(session.tracks[0].name, "Bass");
        // Stereo: a linked pair, each side its own mono take.
        assert!(session.tracks[0].linked && !session.tracks[1].linked);
        assert_eq!(session.next_take, 3);
        for (track, want) in [(0, 8000), (1, -4000)] {
            let seg = &session.tracks[track].segments[0];
            assert_eq!(seg.file, format!("take-000{}-t{}.wav", track + 1, track + 1));
            assert!((47_900..=48_100).contains(&seg.length), "{}", seg.length);
            let mut r = hound::WavReader::open(song.join("audio").join(&seg.file)).unwrap();
            assert_eq!(r.spec().channels, 1);
            let mid = r.samples::<i32>().nth(24_000).unwrap().unwrap();
            // want/32768 of full scale, as 24-bit.
            assert!((mid - want * 256).abs() < 2000, "track {track}: {mid}");
        }
        let _ = fs::remove_dir_all(dir);
    }
}
