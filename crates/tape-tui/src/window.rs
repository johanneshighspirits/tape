//! A window of Tejp's own, for Macs without a good terminal (`Tejp.app`, built
//! with the `window` feature; the terminal `tejp` has none of this).
//!
//! The screens are the terminal's: ratatui draws cells, and this paints them
//! in one plain AppKit view. It is made to cost next to nothing on a 2008 iMac
//! running OS X 10.10:
//! - nothing runs by itself: no timer, no animation, no GPU. A frame that
//!   changes nothing never gets here (see `Quiet`);
//! - only the cells that changed are painted, blocks and lines as rectangles;
//! - a covered or minimized window isn't painted at all.
//!
//! AppKit owns the main thread; Tejp runs on another, as it would in a
//! terminal, and the two meet in `CELLS` and `EVENTS`. Bound by hand through
//! the Objective-C runtime, with calls that are there in 10.10.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_void};
use std::io;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Size};
use ratatui::style::{Color, Modifier};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Keys, from the window to Tejp

static EVENTS: Mutex<VecDeque<Event>> = Mutex::new(VecDeque::new());
static ARRIVED: Condvar = Condvar::new();

fn push(event: Event) {
    lock(&EVENTS).push_back(event);
    ARRIVED.notify_one();
}

/// As crossterm's `event::poll`: whether an event is there within `wait`.
pub fn poll(wait: Duration) -> io::Result<bool> {
    let until = Instant::now() + wait;
    let mut events = lock(&EVENTS);
    while events.is_empty() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        events = ARRIVED.wait_timeout(events, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    Ok(true)
}

/// As crossterm's `event::read`: the next event, waiting for it.
pub fn read() -> io::Result<Event> {
    let mut events = lock(&EVENTS);
    loop {
        if let Some(event) = events.pop_front() {
            return Ok(event);
        }
        events = ARRIVED.wait(events).unwrap_or_else(|e| e.into_inner());
    }
}

const SHIFT: usize = 1 << 17;
const CONTROL: usize = 1 << 18;
const OPTION: usize = 1 << 19;
const COMMAND: usize = 1 << 20;

/// A key press as a terminal would tell it. `chars` is what the key types
/// (⌥8 is "[" on a Swedish keyboard), `plain` the same without ⌃ and ⌥.
fn key_event(chars: &str, plain: &str, flags: usize) -> Option<KeyEvent> {
    if flags & COMMAND != 0 {
        return None;
    }
    let mut mods = KeyModifiers::empty();
    mods.set(KeyModifiers::SHIFT, flags & SHIFT != 0);
    mods.set(KeyModifiers::CONTROL, flags & CONTROL != 0);
    mods.set(KeyModifiers::ALT, flags & OPTION != 0);
    let code = match plain.chars().next().or_else(|| chars.chars().next())? {
        '\u{f700}' => KeyCode::Up,
        '\u{f701}' => KeyCode::Down,
        '\u{f702}' => KeyCode::Left,
        '\u{f703}' => KeyCode::Right,
        '\u{f728}' => KeyCode::Delete,
        '\u{f729}' => KeyCode::Home,
        '\u{f72b}' => KeyCode::End,
        '\u{f72c}' => KeyCode::PageUp,
        '\u{f72d}' => KeyCode::PageDown,
        '\r' | '\n' | '\u{3}' => KeyCode::Enter,
        '\u{1b}' => KeyCode::Esc,
        '\t' => KeyCode::Tab,
        '\u{19}' => KeyCode::BackTab,
        '\u{7f}' | '\u{8}' => KeyCode::Backspace,
        // The other function keys.
        '\u{f700}'..='\u{f8ff}' => return None,
        c if flags & CONTROL != 0 => KeyCode::Char(c.to_ascii_lowercase()),
        _ => {
            // ⌥ is used up in what was typed; ⌥space types a hard space.
            mods.remove(KeyModifiers::ALT);
            let c = chars.chars().next().filter(|c| !c.is_control())?;
            KeyCode::Char(if c == '\u{a0}' { ' ' } else { c })
        }
    };
    Some(KeyEvent::new(code, mods))
}

/// ⌘Q and the close button are ctrl-c: Tejp ends the take, saves and quits.
fn ask_to_quit() {
    push(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
}

// ---------------------------------------------------------------------------
// The screen, from Tejp to the window

type Rgb = [u8; 3];

// The theme "Analyzed Dark".
const BACKGROUND: Rgb = [0x0b, 0x12, 0x20];
const FOREGROUND: Rgb = [0xe7, 0xef, 0xf8];
/// The terminal's 16 colors. Black is the background's (the theme has a light
/// grey there): only QR codes use it, and phones want them dark on light.
const PALETTE: [Rgb; 16] = [
    [0x0b, 0x12, 0x20],
    [0xf0, 0x78, 0x8a],
    [0x65, 0xd5, 0xae],
    [0xf2, 0xc4, 0x77],
    [0x77, 0xb9, 0xf8],
    [0xc2, 0xa3, 0xfa],
    [0x5d, 0xd5, 0xd9],
    [0xe7, 0xef, 0xf8],
    [0x9a, 0xaf, 0xc5],
    [0xff, 0x9b, 0xab],
    [0x8a, 0xeb, 0xc5],
    [0xff, 0xe0, 0x9d],
    [0xa1, 0xce, 0xff],
    [0xd9, 0xbd, 0xff],
    [0x8a, 0xf0, 0xee],
    [0xff, 0xff, 0xff],
];

fn rgb(color: Color, reset: Rgb) -> Rgb {
    let i = match color {
        Color::Reset => return reset,
        Color::Rgb(r, g, b) => return [r, g, b],
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => 8,
        Color::LightRed => 9,
        Color::LightGreen => 10,
        Color::LightYellow => 11,
        Color::LightBlue => 12,
        Color::LightMagenta => 13,
        Color::LightCyan => 14,
        Color::White => 15,
        // Tejp only uses the 16 (a test in ui.rs sees to it).
        Color::Indexed(i) => usize::from(i).min(15),
    };
    PALETTE[i]
}

/// A cell as it is painted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Paint {
    ch: char,
    fg: Rgb,
    bg: Rgb,
    bold: bool,
    underlined: bool,
}

const BLANK: Paint = Paint { ch: ' ', fg: FOREGROUND, bg: BACKGROUND, bold: false, underlined: false };

impl Paint {
    fn of(cell: &Cell) -> Self {
        let on = |m| cell.modifier.contains(m);
        let (mut fg, mut bg) = (rgb(cell.fg, FOREGROUND), rgb(cell.bg, BACKGROUND));
        if on(Modifier::REVERSED) {
            (fg, bg) = (bg, fg);
        }
        if on(Modifier::DIM) {
            fg = std::array::from_fn(|i| ((u16::from(fg[i]) + u16::from(bg[i])) / 2) as u8);
        }
        let ch = one_char(cell.symbol());
        Paint { ch, fg, bg, bold: on(Modifier::BOLD), underlined: on(Modifier::UNDERLINED) }
    }
}

/// The character to paint for a cell. Finder's file names have å as a and a
/// ring: those are put together.
fn one_char(symbol: &str) -> char {
    let mut chars = symbol.chars();
    let first = chars.next().unwrap_or(' ');
    if chars.next().is_none() {
        return first;
    }
    const UTF8: u32 = 0x0800_0100;
    const FORM_C: isize = 2;
    let mut out = [0u16; 1];
    unsafe {
        let given = CFStringCreateWithBytes(null_mut(), symbol.as_ptr(), symbol.len() as isize, UTF8, 0);
        if given.is_null() {
            return first;
        }
        let text = CFStringCreateMutableCopy(null_mut(), 0, given);
        CFStringNormalize(text, FORM_C);
        CFStringGetCharacters(text, Range { start: 0, len: 1 }, out.as_mut_ptr());
        CFRelease(text);
        CFRelease(given);
    }
    // (Half of an emoji's surrogate pair is no char: the first one, then.)
    char::from_u32(out[0].into()).unwrap_or(first)
}

#[derive(Default)]
struct Cells {
    cols: u16,
    rows: u16,
    cells: Vec<Paint>,
    /// Cells changed since the window last heard: (row, from, to).
    dirty: Vec<(u16, u16, u16)>,
    all: bool,
}

impl Cells {
    /// All blank, at the window's size now.
    fn reset(&mut self) {
        let size = grid_size();
        (self.cols, self.rows) = (size.width, size.height);
        self.cells = vec![BLANK; size.width as usize * size.height as usize];
        self.dirty.clear();
        self.all = true;
    }

    fn set(&mut self, x: u16, y: u16, paint: Paint) {
        // The window may just have become smaller than the frame.
        if x >= self.cols || y >= self.rows {
            return;
        }
        let cell = &mut self.cells[y as usize * self.cols as usize + x as usize];
        if std::mem::replace(cell, paint) == paint || self.all {
            return;
        }
        match self.dirty.last_mut() {
            Some((row, _, to)) if *row == y && *to == x => *to = x + 1,
            _ => self.dirty.push((y, x, x + 1)),
        }
    }
}

static CELLS: Mutex<Cells> = Mutex::new(Cells { cols: 0, rows: 0, cells: Vec::new(), dirty: Vec::new(), all: false });
/// Columns (high half) and rows that fit in the window.
static GRID: AtomicU32 = AtomicU32::new(100 << 16 | 44);
/// The main thread is already asked to look at `CELLS`.
static ASKED: AtomicBool = AtomicBool::new(false);

fn grid_size() -> Size {
    let grid = GRID.load(Ordering::Relaxed);
    Size::new((grid >> 16) as u16, grid as u16)
}

/// The ratatui backend: puts the cells where the window finds them.
pub struct Window;

impl Window {
    pub fn new() -> Self {
        lock(&CELLS).reset();
        Window
    }
}

impl crate::screen::Frames for Window {
    fn begin_frame(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn end_frame(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Backend for Window {
    type Error = io::Error;

    fn draw<'a, I: Iterator<Item = (u16, u16, &'a Cell)>>(&mut self, content: I) -> io::Result<()> {
        let mut cells = lock(&CELLS);
        for (x, y, cell) in content {
            cells.set(x, y, Paint::of(cell));
        }
        Ok(())
    }

    // Tejp draws its own cursors, as cells.
    fn hide_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn show_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(Position::ORIGIN)
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> io::Result<()> {
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        lock(&CELLS).reset();
        Ok(())
    }
    fn clear_region(&mut self, _: ClearType) -> io::Result<()> {
        self.clear()
    }
    fn append_lines(&mut self, _: u16) -> io::Result<()> {
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        Ok(grid_size())
    }
    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize { columns_rows: grid_size(), pixels: Size::ZERO })
    }

    fn flush(&mut self) -> io::Result<()> {
        if !ASKED.swap(true, Ordering::AcqRel) {
            on_main(show_changes, null_mut());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The system, by hand

type Id = *mut c_void;
type Sel = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Extent {
    w: f64,
    h: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Rect {
    at: Point,
    size: Extent,
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { at: Point { x, y }, size: Extent { w, h } }
}

#[repr(C)]
struct Transform([f64; 6]);

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_msgSendSuper();
    fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(class: Id);
    fn class_addMethod(class: Id, sel: Sel, imp: *const c_void, types: *const c_char) -> i8;
}

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: Id);
    fn CFStringCreateWithBytes(alloc: Id, bytes: *const u8, len: isize, encoding: u32, external: u8) -> Id;
    fn CFStringCreateMutableCopy(alloc: Id, max: isize, text: Id) -> Id;
    fn CFStringNormalize(text: Id, form: isize);
    fn CFStringGetCharacters(text: Id, range: Range, out: *mut u16);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGContextSaveGState(c: Id);
    fn CGContextRestoreGState(c: Id);
    fn CGContextClipToRect(c: Id, r: Rect);
    fn CGContextSetRGBFillColor(c: Id, r: f64, g: f64, b: f64, a: f64);
    fn CGContextSetRGBStrokeColor(c: Id, r: f64, g: f64, b: f64, a: f64);
    fn CGContextFillRect(c: Id, r: Rect);
    fn CGContextSetTextMatrix(c: Id, t: Transform);
    fn CGContextSetLineWidth(c: Id, w: f64);
    fn CGContextMoveToPoint(c: Id, x: f64, y: f64);
    fn CGContextAddLineToPoint(c: Id, x: f64, y: f64);
    fn CGContextAddArcToPoint(c: Id, x1: f64, y1: f64, x2: f64, y2: f64, radius: f64);
    fn CGContextStrokePath(c: Id);
}

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontCreateWithName(name: Id, size: f64, matrix: *const c_void) -> Id;
    fn CTFontCreateForString(font: Id, text: Id, range: Range) -> Id;
    fn CTFontGetAscent(font: Id) -> f64;
    fn CTFontGetDescent(font: Id) -> f64;
    fn CTFontGetLeading(font: Id) -> f64;
    fn CTFontGetGlyphsForCharacters(font: Id, chars: *const u16, glyphs: *mut u16, count: isize) -> bool;
    fn CTFontGetAdvancesForGlyphs(font: Id, dir: u32, glyphs: *const u16, out: *mut Extent, count: isize) -> f64;
    fn CTFontDrawGlyphs(font: Id, glyphs: *const u16, at: *const Point, count: usize, c: Id);
}

#[repr(C)]
struct Range {
    start: isize,
    len: isize,
}

fn sel(name: &CStr) -> Sel {
    unsafe { sel_registerName(name.as_ptr()) }
}

fn class(name: &CStr) -> Id {
    unsafe { objc_getClass(name.as_ptr()) }
}

/// `[obj name: arg …]` with the types the method has. (No structs are ever
/// returned: Intel would need another call for those.)
macro_rules! send {
    ($obj:expr, $name:literal $(, $arg:expr => $ty:ty)* ; $ret:ty) => {{
        let f: unsafe extern "C" fn(Id, Sel $(, $ty)*) -> $ret =
            unsafe { std::mem::transmute(objc_msgSend as unsafe extern "C" fn()) };
        #[allow(unused_unsafe)]
        unsafe { f($obj, sel($name) $(, $arg)*) }
    }};
    ($obj:expr, $name:literal $(, $arg:expr => $ty:ty)*) => { send!($obj, $name $(, $arg => $ty)* ; ()) };
}

/// An NSString (autoreleased).
fn ns(text: &str) -> Id {
    let text = std::ffi::CString::new(text.replace('\0', "")).unwrap_or_default();
    send!(class(c"NSString"), c"stringWithUTF8String:", text.as_ptr() => *const c_char; Id)
}

fn from_ns(text: Id) -> String {
    if text.is_null() {
        return String::new();
    }
    let p = send!(text, c"UTF8String"; *const c_char);
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

fn on_main(work: extern "C" fn(*mut c_void), context: *mut c_void) {
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, context, work) };
}

// ---------------------------------------------------------------------------
// Painting

/// Space around the cells, in points.
const PAD: f64 = 8.0;
const FONT_SIZE: f64 = 14.0;
const FONT_SIZES: std::ops::RangeInclusive<f64> = 8.0..=40.0;
const FONT_SIZE_KEY: &str = "FontSize";

/// Menlo at the size chosen, and the glyphs met so far.
struct Font {
    size: f64,
    regular: Id,
    bold: Id,
    /// A cell in whole points, so cells meet without seams.
    cell: Extent,
    baseline: f64,
    glyphs: HashMap<(char, bool), (Id, u16)>,
}

impl Font {
    fn new(size: f64) -> Self {
        let load = |name| unsafe { CTFontCreateWithName(ns(name), size, std::ptr::null()) };
        let (regular, bold) = (load("Menlo-Regular"), load("Menlo-Bold"));
        let (ascent, descent, leading) =
            unsafe { (CTFontGetAscent(regular), CTFontGetDescent(regular), CTFontGetLeading(regular)) };
        let (mut glyph, mut advance) = (0u16, Extent::default());
        unsafe {
            CTFontGetGlyphsForCharacters(regular, &(b'0' as u16), &mut glyph, 1);
            CTFontGetAdvancesForGlyphs(regular, 0, &glyph, &mut advance, 1);
        }
        let cell = Extent { w: advance.w.round().max(1.0), h: (ascent + descent + leading).ceil().max(1.0) };
        Font { size, regular, bold, cell, baseline: ascent.round(), glyphs: HashMap::new() }
    }

    /// The glyph for a character, from another font when Menlo has none (0: no
    /// font has it).
    fn glyph(&mut self, ch: char, bold: bool) -> (Id, u16) {
        let base = if bold { self.bold } else { self.regular };
        *self.glyphs.entry((ch, bold)).or_insert_with(|| {
            let mut units = [0u16; 2];
            let n = ch.encode_utf16(&mut units).len() as isize;
            let mut glyphs = [0u16; 2];
            if unsafe { CTFontGetGlyphsForCharacters(base, units.as_ptr(), glyphs.as_mut_ptr(), n) } {
                return (base, glyphs[0]);
            }
            // Kept for as long as this Font (a handful at most).
            let other = unsafe { CTFontCreateForString(base, ns(&ch.to_string()), Range { start: 0, len: n }) };
            unsafe { CTFontGetGlyphsForCharacters(other, units.as_ptr(), glyphs.as_mut_ptr(), n) };
            (other, glyphs[0])
        })
    }

    fn cell_rect(&self, x: u16, y: u16, cols: u16) -> Rect {
        let Extent { w, h } = self.cell;
        rect(PAD + f64::from(x) * w, PAD + f64::from(y) * h, f64::from(cols) * w, h)
    }

    /// How many columns and rows fit in a view.
    fn fit(&self, view: Extent) -> (u16, u16) {
        let n = |size: f64, cell: f64| ((size - 2.0 * PAD) / cell).floor().clamp(1.0, 1000.0) as u16;
        (n(view.w, self.cell.w), n(view.h, self.cell.h))
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        for (font, _) in self.glyphs.values() {
            if *font != self.regular && *font != self.bold {
                unsafe { CFRelease(*font) };
            }
        }
        unsafe {
            CFRelease(self.regular);
            CFRelease(self.bold);
        }
    }
}

/// A block character as a rectangle, in parts of its cell (x, y, w, h).
fn block(ch: char) -> Option<Rect> {
    let n = f64::from(ch as u32);
    Some(match ch {
        '▀' => rect(0.0, 0.0, 1.0, 0.5),
        '▁'..='█' => {
            let h = (n - f64::from(0x2580)) / 8.0;
            rect(0.0, 1.0 - h, 1.0, h)
        }
        '▉'..='▏' => rect(0.0, 0.0, (f64::from(0x2590) - n) / 8.0, 1.0),
        '▐' => rect(0.5, 0.0, 0.5, 1.0),
        '▕' => rect(0.875, 0.0, 0.125, 1.0),
        '▘' => rect(0.0, 0.0, 0.5, 0.5),
        '▝' => rect(0.5, 0.0, 0.5, 0.5),
        '▖' => rect(0.0, 0.5, 0.5, 0.5),
        '▗' => rect(0.5, 0.5, 0.5, 0.5),
        _ => return None,
    })
}

/// A line character as the sides it reaches from the middle: left, right, up,
/// down; and how thick it is.
fn line(ch: char) -> Option<([bool; 4], f64)> {
    let (sides, thick) = match ch {
        '─' => ("lr", 1.0),
        '│' => ("ud", 1.0),
        '┃' => ("ud", 2.0),
        '┌' => ("rd", 1.0),
        '┐' => ("ld", 1.0),
        '└' => ("ru", 1.0),
        '┘' => ("lu", 1.0),
        '├' => ("rud", 1.0),
        '┤' => ("lud", 1.0),
        '┬' => ("lrd", 1.0),
        '┴' => ("lru", 1.0),
        '┼' => ("lrud", 1.0),
        '╴' => ("l", 1.0),
        '╶' => ("r", 1.0),
        _ => return None,
    };
    Some((['l', 'r', 'u', 'd'].map(|s| sides.contains(s)), thick))
}

/// A rounded corner: which way its ends go (x, y).
fn corner(ch: char) -> Option<(f64, f64)> {
    Some(match ch {
        '╭' => (1.0, 1.0),
        '╮' => (-1.0, 1.0),
        '╰' => (1.0, -1.0),
        '╯' => (-1.0, -1.0),
        _ => return None,
    })
}

fn fill_color(c: Id, [r, g, b]: Rgb) {
    let part = |v: u8| f64::from(v) / 255.0;
    unsafe { CGContextSetRGBFillColor(c, part(r), part(g), part(b), 1.0) };
}

/// Paint a character that is a shape; false when it is text.
fn paint_shape(c: Id, cell: Rect, paint: &Paint) -> bool {
    let Rect { at: Point { x, y }, size: Extent { w, h } } = cell;
    let (mx, my) = (x + (w / 2.0).floor(), y + (h / 2.0).floor());
    if let Some(part) = block(paint.ch) {
        // Whole points only: nothing to smooth, and halves meet exactly.
        let (left, right) = ((part.at.x * w).round(), ((part.at.x + part.size.w) * w).round());
        let (top, bottom) = ((part.at.y * h).round(), ((part.at.y + part.size.h) * h).round());
        fill_color(c, paint.fg);
        unsafe { CGContextFillRect(c, rect(x + left, y + top, (right - left).max(1.0), (bottom - top).max(1.0))) };
    } else if let Some(([l, r, u, d], t)) = line(paint.ch) {
        fill_color(c, paint.fg);
        if l || r {
            let (from, to) = (if l { x } else { mx }, if r { x + w } else { mx + t });
            unsafe { CGContextFillRect(c, rect(from, my, to - from, t)) };
        }
        if u || d {
            let (from, to) = (if u { y } else { my }, if d { y + h } else { my + t });
            unsafe { CGContextFillRect(c, rect(mx, from, t, to - from)) };
        }
    } else if let Some((dx, dy)) = corner(paint.ch) {
        let part = |v: u8| f64::from(v) / 255.0;
        let [r, g, b] = paint.fg.map(part);
        let (mx, my) = (mx + 0.5, my + 0.5);
        unsafe {
            CGContextSetRGBStrokeColor(c, r, g, b, 1.0);
            CGContextSetLineWidth(c, 1.0);
            CGContextMoveToPoint(c, if dx > 0.0 { x + w } else { x }, my);
            CGContextAddArcToPoint(c, mx, my, mx, my + dy * h, (w / 2.0).floor() - 0.5);
            CGContextAddLineToPoint(c, mx, if dy > 0.0 { y + h } else { y });
            CGContextStrokePath(c);
        }
    } else {
        return false;
    }
    true
}

/// Paint the cells that touch `area`.
fn paint(c: Id, area: Rect, font: &mut Font, cells: &Cells) {
    unsafe {
        CGContextSaveGState(c);
        CGContextClipToRect(c, area);
        fill_color(c, BACKGROUND);
        CGContextFillRect(c, area);
        // The view counts from the top, letters stand up all the same.
        CGContextSetTextMatrix(c, Transform([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
    }
    let span = |from: f64, size: f64, cell: f64, count: u16| {
        let first = ((from - PAD) / cell).floor().max(0.0);
        let last = ((from + size - PAD) / cell).ceil().clamp(0.0, f64::from(count));
        (first as u16)..(last as u16)
    };
    let rows = span(area.at.y, area.size.h, font.cell.h, cells.rows);
    let cols = span(area.at.x, area.size.w, font.cell.w, cells.cols);
    let mut glyphs: Vec<u16> = Vec::new();
    let mut places: Vec<Point> = Vec::new();
    for y in rows {
        let row = &cells.cells[y as usize * cells.cols as usize..][..cells.cols as usize];
        // Backgrounds, a run of one color at a time.
        let mut x = cols.start;
        while x < cols.end {
            let bg = row[x as usize].bg;
            let from = x;
            while x < cols.end && row[x as usize].bg == bg {
                x += 1;
            }
            if bg != BACKGROUND {
                fill_color(c, bg);
                unsafe { CGContextFillRect(c, font.cell_rect(from, y, x - from)) };
            }
        }
        // Then what is on them: shapes, and text a run of one look at a time.
        // From one cell before, as a wide character reaches into the next.
        let mut run: Option<(Id, Rgb)> = None;
        let finish = |run: Option<(Id, Rgb)>, glyphs: &mut Vec<u16>, places: &mut Vec<Point>| {
            if let Some((face, fg)) = run {
                fill_color(c, fg);
                unsafe { CTFontDrawGlyphs(face, glyphs.as_ptr(), places.as_ptr(), glyphs.len(), c) };
            }
            glyphs.clear();
            places.clear();
        };
        for x in cols.start.saturating_sub(1)..(cols.end + 1).min(cells.cols) {
            let paint = &row[x as usize];
            let cell = font.cell_rect(x, y, 1);
            if paint.underlined {
                fill_color(c, paint.fg);
                let under = cell.at.y + (font.baseline + 2.0).min(font.cell.h - 1.0);
                unsafe { CGContextFillRect(c, rect(cell.at.x, under, cell.size.w, 1.0)) };
            }
            if paint.ch == ' ' || paint_shape(c, cell, paint) {
                continue;
            }
            let (face, glyph) = font.glyph(paint.ch, paint.bold);
            if glyph == 0 {
                continue;
            }
            if run != Some((face, paint.fg)) {
                finish(run, &mut glyphs, &mut places);
                run = Some((face, paint.fg));
            }
            glyphs.push(glyph);
            // Through the text matrix, so y is upside down.
            places.push(Point { x: cell.at.x, y: -(cell.at.y + font.baseline) });
        }
        finish(run, &mut glyphs, &mut places);
    }
    unsafe { CGContextRestoreGState(c) };
}

// ---------------------------------------------------------------------------
// The window (main thread only)

struct Ui {
    window: Id,
    view: Id,
    font: Font,
    size: Extent,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// What the window looks at `NSWindowOcclusionState` for.
const VISIBLE: usize = 1 << 1;

/// Changed cells right below each other (a meter, a digit of the counter) as
/// one area: (row, rows, from, to). Fewer areas are less work to paint.
fn stack(dirty: Vec<(u16, u16, u16)>) -> Vec<(u16, u16, u16, u16)> {
    let mut areas: Vec<(u16, u16, u16, u16)> = Vec::new();
    for (row, from, to) in dirty {
        match areas.iter_mut().find(|a| a.0 + a.1 == row && a.2 == from && a.3 == to) {
            Some(area) => area.1 += 1,
            None => areas.push((row, 1, from, to)),
        }
    }
    areas
}

/// Tejp has drawn: mark the changed cells to be painted.
extern "C" fn show_changes(_: *mut c_void) {
    ASKED.store(false, Ordering::Release);
    let (all, dirty) = {
        let mut cells = lock(&CELLS);
        (std::mem::take(&mut cells.all), std::mem::take(&mut cells.dirty))
    };
    UI.with_borrow(|ui| {
        let Some(ui) = ui else { return };
        // Covered: all of it is painted when it can be seen again.
        if send!(ui.window, c"occlusionState"; usize) & VISIBLE == 0 {
            return;
        }
        if all {
            send!(ui.view, c"setNeedsDisplay:", 1 => i8);
            return;
        }
        for (row, rows, from, to) in stack(dirty) {
            let mut area = ui.font.cell_rect(from, row, to - from);
            area.size.h *= f64::from(rows);
            send!(ui.view, c"setNeedsDisplayInRect:", area => Rect);
        }
    });
}

/// The window or the font has another size: tell Tejp what fits now.
fn refit() {
    let changed = UI.with_borrow(|ui| {
        let Some(ui) = ui else { return None };
        let (cols, rows) = ui.font.fit(ui.size);
        send!(ui.view, c"setNeedsDisplay:", 1 => i8);
        let grid = u32::from(cols) << 16 | u32::from(rows);
        (GRID.swap(grid, Ordering::Relaxed) != grid).then_some((cols, rows))
    });
    if let Some((cols, rows)) = changed {
        push(Event::Resize(cols, rows));
    }
}

extern "C" fn yes(_: Id, _: Sel) -> i8 {
    1
}

extern "C" fn draw_rect(view: Id, _: Sel, area: Rect) {
    let context = send!(class(c"NSGraphicsContext"), c"currentContext"; Id);
    let c = send!(context, c"graphicsPort"; Id);
    // The changed parts rather than the one rectangle around them all.
    let (mut rects, mut count) = (std::ptr::null::<Rect>(), 0isize);
    send!(view, c"getRectsBeingDrawn:count:", &mut rects => *mut *const Rect, &mut count => *mut isize);
    let one = [area];
    let rects: &[Rect] =
        if rects.is_null() || count <= 0 { &one } else { unsafe { std::slice::from_raw_parts(rects, count as usize) } };
    UI.with_borrow_mut(|ui| {
        let Some(ui) = ui else { return };
        let cells = lock(&CELLS);
        for r in rects {
            paint(c, *r, &mut ui.font, &cells);
        }
    });
}

extern "C" fn set_frame_size(view: Id, _: Sel, size: Extent) {
    #[repr(C)]
    struct Super {
        receiver: Id,
        class: Id,
    }
    let to = Super { receiver: view, class: class(c"NSView") };
    let f: unsafe extern "C" fn(*const Super, Sel, Extent) =
        unsafe { std::mem::transmute(objc_msgSendSuper as unsafe extern "C" fn()) };
    unsafe { f(&to, sel(c"setFrameSize:"), size) };
    UI.with_borrow_mut(|ui| {
        if let Some(ui) = ui {
            ui.size = size;
        }
    });
    refit();
}

extern "C" fn key_down(_: Id, _: Sel, event: Id) {
    let chars = from_ns(send!(event, c"characters"; Id));
    let plain = from_ns(send!(event, c"charactersIgnoringModifiers"; Id));
    if let Some(key) = key_event(&chars, &plain, send!(event, c"modifierFlags"; usize)) {
        push(Event::Key(key));
    }
}

/// ⌘V: typed in, as a terminal does.
extern "C" fn paste(_: Id, _: Sel, _: Id) {
    let board = send!(class(c"NSPasteboard"), c"generalPasteboard"; Id);
    let text = from_ns(send!(board, c"stringForType:", ns("public.utf8-plain-text") => Id; Id));
    for c in text.trim_end().chars().filter(|c| !c.is_control()) {
        push(Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty())));
    }
}

fn set_font_size(size: f64) {
    let size = size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
    UI.with_borrow_mut(|ui| {
        if let Some(ui) = ui {
            ui.font = Font::new(size);
        }
    });
    let defaults = send!(class(c"NSUserDefaults"), c"standardUserDefaults"; Id);
    send!(defaults, c"setDouble:forKey:", size => f64, ns(FONT_SIZE_KEY) => Id);
    refit();
}

fn font_size() -> f64 {
    UI.with_borrow(|ui| ui.as_ref().map_or(FONT_SIZE, |ui| ui.font.size))
}

extern "C" fn bigger(_: Id, _: Sel, _: Id) {
    set_font_size(font_size() + 1.0);
}
extern "C" fn smaller(_: Id, _: Sel, _: Id) {
    set_font_size(font_size() - 1.0);
}
extern "C" fn usual_size(_: Id, _: Sel, _: Id) {
    set_font_size(FONT_SIZE);
}

extern "C" fn should_close(_: Id, _: Sel, _: Id) -> i8 {
    ask_to_quit();
    0
}

extern "C" fn should_terminate(_: Id, _: Sel, _: Id) -> usize {
    ask_to_quit();
    0 // NSTerminateCancel: Tejp leaves by itself, with the song saved.
}

extern "C" fn visibility_changed(_: Id, _: Sel, _: Id) {
    UI.with_borrow(|ui| {
        if let Some(ui) = ui {
            send!(ui.view, c"setNeedsDisplay:", 1 => i8);
        }
    });
}

/// A class of ours: its name, what it builds on, and its methods with their
/// Objective-C types.
fn make_class(name: &CStr, base: &CStr, methods: &[(&CStr, *const c_void, &CStr)]) -> Id {
    unsafe {
        let new = objc_allocateClassPair(class(base), name.as_ptr(), 0);
        for (method, imp, types) in methods {
            class_addMethod(new, sel(method), *imp, types.as_ptr());
        }
        objc_registerClassPair(new);
        new
    }
}

/// Add a menu with these items (title, action, key, modifiers) to the bar.
fn add_menu(bar: Id, title: &str, items: &[(&str, &CStr, &str, usize)]) {
    let new_menu = |title: &str| {
        let menu = send!(class(c"NSMenu"), c"alloc"; Id);
        send!(menu, c"initWithTitle:", ns(title) => Id; Id)
    };
    let menu = new_menu(title);
    for (title, action, key, modifiers) in items {
        let item = send!(menu, c"addItemWithTitle:action:keyEquivalent:",
            ns(title) => Id, sel(action) => Sel, ns(key) => Id; Id);
        send!(item, c"setKeyEquivalentModifierMask:", *modifiers => usize);
    }
    let holder = send!(bar, c"addItemWithTitle:action:keyEquivalent:",
        ns(title) => Id, std::ptr::null() => Sel, ns("") => Id; Id);
    send!(holder, c"setSubmenu:", menu => Id);
}

fn open_window(app: Id) {
    let view_class = make_class(
        c"TejpView",
        c"NSView",
        &[
            (c"isFlipped", yes as *const c_void, c"c@:"),
            (c"isOpaque", yes as *const c_void, c"c@:"),
            (c"acceptsFirstResponder", yes as *const c_void, c"c@:"),
            (c"drawRect:", draw_rect as *const c_void, c"v@:{CGRect={CGPoint=dd}{CGSize=dd}}"),
            (c"setFrameSize:", set_frame_size as *const c_void, c"v@:{CGSize=dd}"),
            (c"keyDown:", key_down as *const c_void, c"v@:@"),
            (c"paste:", paste as *const c_void, c"v@:@"),
        ],
    );
    let delegate_class = make_class(
        c"TejpDelegate",
        c"NSObject",
        &[
            (c"windowShouldClose:", should_close as *const c_void, c"c@:@"),
            (c"windowDidChangeOcclusionState:", visibility_changed as *const c_void, c"v@:@"),
            (c"applicationShouldTerminate:", should_terminate as *const c_void, c"Q@:@"),
            (c"bigger:", bigger as *const c_void, c"v@:@"),
            (c"smaller:", smaller as *const c_void, c"v@:@"),
            (c"usualSize:", usual_size as *const c_void, c"v@:@"),
        ],
    );
    let delegate = send!(delegate_class, c"new"; Id);
    send!(app, c"setDelegate:", delegate => Id);

    let bar = send!(class(c"NSMenu"), c"new"; Id);
    add_menu(
        bar,
        "Tejp",
        &[
            ("Hide Tejp", c"hide:", "h", COMMAND),
            ("Hide Others", c"hideOtherApplications:", "h", COMMAND | OPTION),
            ("Quit Tejp", c"terminate:", "q", COMMAND),
        ],
    );
    add_menu(bar, "Edit", &[("Paste", c"paste:", "v", COMMAND)]);
    add_menu(
        bar,
        "View",
        &[
            ("Bigger", c"bigger:", "+", COMMAND),
            ("Smaller", c"smaller:", "-", COMMAND),
            ("Usual Size", c"usualSize:", "0", COMMAND),
            ("Full Screen", c"toggleFullScreen:", "f", COMMAND | CONTROL),
        ],
    );
    add_menu(
        bar,
        "Window",
        &[("Minimize", c"performMiniaturize:", "m", COMMAND), ("Close", c"performClose:", "w", COMMAND)],
    );
    send!(app, c"setMainMenu:", bar => Id);

    let defaults = send!(class(c"NSUserDefaults"), c"standardUserDefaults"; Id);
    let kept = send!(defaults, c"doubleForKey:", ns(FONT_SIZE_KEY) => Id; f64);
    let font = Font::new(if FONT_SIZES.contains(&kept) { kept } else { FONT_SIZE });

    let (cols, rows) = (100.0, 46.0);
    let size = Extent { w: cols * font.cell.w + 2.0 * PAD, h: rows * font.cell.h + 2.0 * PAD };
    let frame = rect(0.0, 0.0, size.w, size.h);
    // Titled, closable, can be minimized and resized; drawn in memory first.
    let window = send!(class(c"NSWindow"), c"alloc"; Id);
    let window = send!(window, c"initWithContentRect:styleMask:backing:defer:",
        frame => Rect, 0b1111 => usize, 2 => usize, 0 => i8; Id);
    send!(window, c"setReleasedWhenClosed:", 0 => i8);
    send!(window, c"setTitle:", ns("Tejp") => Id);
    send!(window, c"setCollectionBehavior:", 1 << 7 => usize); // full screen
    let part = |v: u8| f64::from(v) / 255.0;
    let [r, g, b] = BACKGROUND.map(part);
    let background = send!(class(c"NSColor"), c"colorWithDeviceRed:green:blue:alpha:",
        r => f64, g => f64, b => f64, 1.0 => f64; Id);
    send!(window, c"setBackgroundColor:", background => Id);
    // A dark title bar in the same color.
    let dark = send!(class(c"NSAppearance"), c"appearanceNamed:", ns("NSAppearanceNameVibrantDark") => Id; Id);
    send!(window, c"setAppearance:", dark => Id);
    send!(window, c"setTitlebarAppearsTransparent:", 1 => i8);
    send!(window, c"setDelegate:", delegate => Id);
    let view = send!(view_class, c"alloc"; Id);
    let view = send!(view, c"initWithFrame:", frame => Rect; Id);
    UI.set(Some(Ui { window, view, font, size }));
    send!(window, c"setContentView:", view => Id);
    send!(window, c"makeFirstResponder:", view => Id; i8);
    send!(window, c"center");
    // Where it was last time, if it was moved.
    send!(window, c"setFrameAutosaveName:", ns("Tejp") => Id; i8);
    send!(window, c"makeKeyAndOrderFront:", null_mut() => Id);
    refit();
}

/// Tejp is done: say what went wrong, if anything, and leave.
extern "C" fn finished(context: *mut c_void) {
    let result = *unsafe { Box::from_raw(context.cast::<Result<i32, String>>()) };
    let code = result.unwrap_or_else(|error| {
        eprintln!("tejp: {error}");
        let alert = send!(class(c"NSAlert"), c"new"; Id);
        send!(alert, c"setMessageText:", ns("Tejp had to stop") => Id);
        send!(alert, c"setInformativeText:", ns(&error) => Id);
        send!(alert, c"runModal"; isize);
        1
    });
    std::process::exit(code);
}

/// Open the window and run Tejp (`run`, giving its exit code) in it.
pub fn main(run: fn() -> Result<i32, String>) -> ! {
    let pool = send!(class(c"NSAutoreleasePool"), c"new"; Id);
    let app = send!(class(c"NSApplication"), c"sharedApplication"; Id);
    send!(app, c"setActivationPolicy:", 0 => isize; i8);
    open_window(app);
    send!(app, c"activateIgnoringOtherApps:", 1 => i8);
    // macOS slows down apps whose window is covered ("App Nap"): not one that
    // is writing a take to disk. The Mac may still go to sleep when idle.
    const USER_INITIATED_ALLOWING_SLEEP: u64 = 0x00ff_ffff & !(1 << 20);
    let info = send!(class(c"NSProcessInfo"), c"processInfo"; Id);
    let activity = send!(info, c"beginActivityWithOptions:reason:",
        USER_INITIATED_ALLOWING_SLEEP => u64, ns("Recording and playing audio") => Id; Id);
    send!(activity, c"retain"; Id);
    send!(pool, c"drain");

    std::thread::Builder::new()
        .name("tejp".into())
        .stack_size(8 << 20) // as a main thread has
        .spawn(move || {
            let result = std::panic::catch_unwind(run)
                .unwrap_or_else(|_| Err("Something unexpected went wrong. The song was saved as it was.".into()));
            on_main(finished, Box::into_raw(Box::new(result)).cast());
        })
        .expect("a thread for Tejp");
    send!(app, c"run");
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(chars: &str, plain: &str, flags: usize) -> Option<(KeyCode, KeyModifiers)> {
        key_event(chars, plain, flags).map(|k| (k.code, k.modifiers))
    }

    #[test]
    fn keys_are_as_in_a_terminal() {
        let none = KeyModifiers::empty();
        assert_eq!(key("r", "r", 0), Some((KeyCode::Char('r'), none)));
        assert_eq!(key("A", "A", SHIFT), Some((KeyCode::Char('A'), KeyModifiers::SHIFT)));
        assert_eq!(key("[", "8", OPTION), Some((KeyCode::Char('['), none)), "⌥8 on a Swedish keyboard");
        assert_eq!(key("å", "å", 0), Some((KeyCode::Char('å'), none)));
        assert_eq!(key("\u{3}", "c", CONTROL), Some((KeyCode::Char('c'), KeyModifiers::CONTROL)));
        assert_eq!(key("\u{3}", "\u{3}", 0), Some((KeyCode::Enter, none)), "enter on the keypad");
        let up = "\u{f700}";
        assert_eq!(key(up, up, SHIFT | OPTION), Some((KeyCode::Up, KeyModifiers::SHIFT | KeyModifiers::ALT)));
        assert_eq!(key("\u{f704}", "\u{f704}", 0), None, "F1");
        assert_eq!(key("h", "h", COMMAND), None);
        assert_eq!(key("", "", 0), None, "a dead key");
    }

    #[test]
    fn only_changed_cells_are_painted() {
        let mut cells = Cells { cols: 10, rows: 2, cells: vec![BLANK; 20], ..Default::default() };
        let a = Paint { ch: 'a', ..BLANK };
        for x in [2, 3, 4, 7] {
            cells.set(x, 1, a);
        }
        cells.set(5, 0, BLANK);
        cells.set(10, 0, a);
        cells.set(0, 2, a);
        assert_eq!(cells.dirty, [(1, 2, 5), (1, 7, 8)]);
        assert_eq!(stack(vec![(1, 2, 5), (1, 7, 8), (2, 7, 8), (3, 2, 5)]), [(1, 1, 2, 5), (1, 2, 7, 8), (3, 1, 2, 5)]);
    }

    #[test]
    fn letters_in_two_parts_are_put_together() {
        assert_eq!(one_char("a\u{30a}"), 'å');
        assert_eq!(one_char("x"), 'x');
        assert_eq!(one_char("👩\u{200d}🎤"), '👩');
    }

    /// Real AppKit key events, through the view's own handler.
    #[test]
    fn a_pressed_key_reaches_tejp() {
        let pool = send!(class(c"NSAutoreleasePool"), c"new"; Id);
        let press = |chars: &str, plain: &str, flags: usize| {
            let event = send!(class(c"NSEvent"),
                c"keyEventWithType:location:modifierFlags:timestamp:windowNumber:context:characters:charactersIgnoringModifiers:isARepeat:keyCode:",
                10 => usize, Point::default() => Point, flags => usize, 0.0 => f64, 0 => isize, null_mut() => Id,
                ns(chars) => Id, ns(plain) => Id, 0 => i8, 0 => u16; Id);
            assert!(!event.is_null());
            key_down(null_mut(), sel(c"keyDown:"), event);
        };
        press("å", "å", 0);
        press("\u{f700}", "\u{f700}", SHIFT | OPTION);
        ask_to_quit();
        send!(pool, c"drain");
        let mut keys = Vec::new();
        while poll(Duration::ZERO).unwrap() {
            if let Event::Key(k) = read().unwrap() {
                keys.push((k.code, k.modifiers));
            }
        }
        assert_eq!(
            keys,
            [
                (KeyCode::Char('å'), KeyModifiers::empty()),
                (KeyCode::Up, KeyModifiers::SHIFT | KeyModifiers::ALT),
                (KeyCode::Char('c'), KeyModifiers::CONTROL),
            ]
        );
        assert!(!poll(Duration::from_millis(5)).unwrap(), "nothing more");
    }
}
