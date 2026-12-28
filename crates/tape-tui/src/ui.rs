//! Drawing. Title and info lines, then three zones: counter on top, mixer in the
//! middle, transport at the bottom.

// Columns are tracks 1–8 plus the master strip, so index loops read clearest.
#![allow(clippy::needless_range_loop)]

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use tape_core::mixer::gain_to_db;
use tape_core::time::format_counter;
use tape_core::{MonitorMode, NUM_LOCATES, NUM_TRACKS, Snapshot, TransportState, VOL_MAX_DB, VOL_MIN_DB};
use tape_engine::{EngineInfo, Notice};

use crate::app::{App, Copied, Focus, MASTER, NAME_MAX, Prefix, SettingsRow, ShareView, Shared, StopReturn};
use crate::font;
use crate::hints::{Group, columns, widest};
use crate::prefs::{Pref, Prefs, ThemeColor};
use std::sync::atomic::{AtomicU8, Ordering};

// Colors come from the terminal's own theme: only the 16 ANSI colors (which
// every theme defines), the theme's default text and background, and
// attributes. Lit things (selection, latched keys, REC) are drawn in reverse
// video, so their text is the theme's background on the theme's color. Red,
// yellow and green keep their meaning: recording, warnings and levels.
/// The two colors the user picks (settings): highlight for focus and
/// selection, accent for the counter and titles. Set once at start and on
/// change; read on every draw.
static HIGHLIGHT: AtomicU8 = AtomicU8::new(0);
static ACCENT: AtomicU8 = AtomicU8::new(1);

pub(crate) fn set_theme(prefs: &Prefs) {
    HIGHLIGHT.store(prefs.highlight.index(), Ordering::Relaxed);
    ACCENT.store(prefs.accent.index(), Ordering::Relaxed);
}

pub(crate) fn highlight() -> Color {
    ThemeColor::from_index(HIGHLIGHT.load(Ordering::Relaxed)).color()
}

pub(crate) fn accent() -> Color {
    ThemeColor::from_index(ACCENT.load(Ordering::Relaxed)).color()
}
pub(crate) const RED: Color = Color::Red;
pub(crate) const GREEN: Color = Color::Green;
pub(crate) const YELLOW: Color = Color::Yellow;

/// Secondary text: the theme's text color, dimmed.
pub(crate) fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

/// Hint text with its keys marked `like this`: the keys bold (and not dimmed,
/// so they stand out of a dim hint), the rest in `style`.
pub(crate) fn keyed(text: &str, style: Style) -> Vec<Span<'static>> {
    let key = style.remove_modifier(Modifier::DIM).add_modifier(Modifier::BOLD);
    text.split('`')
        .enumerate()
        .filter(|(_, part)| !part.is_empty())
        .map(|(i, part)| Span::styled(part.to_string(), if i % 2 == 1 { key } else { style }))
        .collect()
}

/// A line of [`keyed`] text.
pub(crate) fn keyed_line(text: &str, style: Style) -> Line<'static> {
    Line::from(keyed(text, style))
}

/// How wide [`keyed`] text is on screen (the marks take no room).
pub(crate) fn keyed_width(text: &str) -> usize {
    text.chars().filter(|&c| c != '`').count()
}

/// Lit: a solid block of `color` with the theme's background as text.
/// `Color::Reset` lights it in the theme's text color.
pub(crate) fn lit(color: Color) -> Style {
    Style::new().fg(color).add_modifier(Modifier::REVERSED | Modifier::BOLD)
}

const LABEL_W: usize = 5;
const COL_W: usize = 8;
/// Master strip: one column of left padding, fader slot, L and R meters, one of right padding.
const MASTER_W: usize = 9;
/// Mixer width inside its border, which the transport buttons also span. Fits
/// an 80-column terminal with the border.
const MIXER_W: usize = LABEL_W + 8 * COL_W + MASTER_W;

/// Widest the app gets; in wider terminals it is centered.
const APP_MAX_W: u16 = 100;

/// The part of the terminal the app uses: at most `APP_MAX_W` wide, centered.
pub fn app_area(area: Rect) -> Rect {
    center_width(area, APP_MAX_W)
}

/// `area` narrowed to `width` (if wider), centered.
fn center_width(area: Rect, width: u16) -> Rect {
    let w = width.min(area.width);
    Rect { x: area.x + (area.width - w) / 2, width: w, ..area }
}

/// Song length to show: where the last take ends, or the take being recorded if
/// it already runs past that.
pub fn song_length(snap: &Snapshot, recorded: u64) -> u64 {
    if snap.tracks.iter().any(|t| t.recording) { recorded.max(snap.position) } else { recorded }
}

pub fn draw(f: &mut Frame, app: &App, snap: &Snapshot, info: &EngineInfo, export: Option<f32>) {
    let area = app_area(f.area());
    // In short terminals the counter shrinks to one line so the faders keep room.
    let compact = area.height < FULL_LAYOUT_ROWS;
    // The counter box holds the LOC line too, once a locate point is stored.
    let loc_row = u16::from(snap.locates.iter().any(Option::is_some));
    let counter_rows = if compact { 3 } else { font::HEIGHT as u16 + 4 } + loc_row;
    // A blank line above the counter box, unless space is short.
    let gap = u16::from(!compact);
    let [title, header, _, counter, middle, transport] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(gap),
        Constraint::Length(counter_rows),
        Constraint::Fill(1),
        Constraint::Length(TRANSPORT_ROWS),
    ])
    .areas(area);
    // The mixer takes what it needs, the keys legend sits in the space below it.
    // Faders give up rows (down to 3) so the legend fits.
    let legend = legend_lines(app, snap);
    let fixed = mixer_fixed_rows(snap);
    let faders = middle.height.saturating_sub(fixed + legend.len() as u16).clamp(3, FADER_MAX_ROWS);
    let [mixer, legend_area] =
        Layout::vertical([Constraint::Length((fixed + faders).min(middle.height)), Constraint::Fill(1)]).areas(middle);

    draw_title(f, title, app, info);
    draw_info(f, header, app, snap, info);
    draw_counter(f, counter, app, snap);
    draw_mixer(f, mixer, app, snap);
    // All of the legend or none of it: half would hide keys unseen.
    let legend_fits = legend_area.height as usize >= legend.len();
    if legend_fits {
        f.render_widget(Paragraph::new(legend), center_width(legend_area, LEGEND_W));
    }
    draw_transport(f, transport, app, snap, export, legend_fits);
    if app.track_info {
        draw_track_info(f, app, snap, info);
    }
    if let Some(row) = app.settings {
        draw_settings(f, app, snap, info, row);
    }
    if app.phone_panel {
        draw_phone(f, app);
    }
    if let Some(share) = &app.share {
        draw_share(f, share, export, None);
    }
    if app.help {
        draw_help(f, app);
    }
    if let Some(dialog) = &app.song_name {
        draw_name_song(f, dialog);
    }
}

/// After the first take of an untitled song: what to call it.
fn draw_name_song(f: &mut Frame, dialog: &crate::app::NameSong) {
    let question =
        if dialog.renaming { "What should the song be called?" } else { "Nice take! What's the song called?" };
    let mut lines = vec![
        Line::styled(question, Style::new().add_modifier(Modifier::BOLD)),
        Line::raw(""),
        Line::from(vec![
            Span::styled("Name  ", dim()),
            Span::styled(dialog.input.clone(), Style::new().add_modifier(Modifier::BOLD)),
            Span::styled("▏", Style::new().fg(accent())),
        ]),
    ];
    if let Some(e) = &dialog.error {
        lines.push(Line::raw(""));
        lines.push(Line::styled(e.clone(), Style::new().fg(RED)));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled("album/song puts it in an album", dim()));
    lines.push(Line::raw(""));
    let (save, keep) = if dialog.renaming { ("rename", "keep the name") } else { ("save", "keep Untitled") };
    let keys = vec![vec![("tab", "complete album"), ("ctrl-u", "clear")], vec![("enter", save), ("esc", keep)]];
    lines.extend(columns(keys, 0, 60, dim()));
    let title = if dialog.renaming { " RENAME THE SONG " } else { " NAME THE SONG " };
    crate::picker::draw_box(f, app_area(f.area()), title, lines, false);
}

/// The settings page (`,`): preferences for every song, then this song's.
fn draw_settings(f: &mut Frame, app: &App, snap: &Snapshot, info: &EngineInfo, row: usize) {
    const LABEL: usize = 20;
    let mut lines = vec![Line::default()];
    let heading = |text: &str| {
        Line::from(Span::styled(format!(" {text}"), Style::new().fg(accent()).add_modifier(Modifier::BOLD)))
    };
    lines.push(heading("PREFERENCES · all songs"));
    let mut help = String::new();
    for (i, setting) in SettingsRow::ALL.iter().enumerate() {
        if *setting == SettingsRow::Tape {
            lines.push(Line::default());
            lines.push(heading("THIS SONG · saved with it"));
        }
        let (label, value, swatch, about): (&str, String, _, String) = match *setting {
            SettingsRow::Pref(Pref::MidiRemote) => {
                let about = match (&app.midi_error, app.midi_sources.as_slice()) {
                    (Some(e), _) => e.clone(),
                    (None, []) => "MMC from MIDI inputs. None found yet: is the interface on?".into(),
                    (None, names) => format!("MMC from: {}", names.join(", ")),
                };
                (Pref::MidiRemote.label(), app.prefs.value_text(Pref::MidiRemote), None, about)
            }
            SettingsRow::Pref(pref) => {
                let swatch = match pref {
                    Pref::Highlight => Some(app.prefs.highlight.color()),
                    Pref::Accent => Some(app.prefs.accent.color()),
                    _ => None,
                };
                (pref.label(), app.prefs.value_text(pref), swatch, pref.help().into())
            }
            SettingsRow::Buffer => (
                "Audio buffer",
                format!("{} samples", info.buffer_frames),
                None,
                format!("Smaller: less delay, more work. Now {:.1} ms round trip.", info.latency_ms()),
            ),
            SettingsRow::Input | SettingsRow::Output => {
                let input = *setting == SettingsRow::Input;
                let (choice, devices, opened) = if input {
                    (&app.input_choice, &app.inputs, &info.input_name)
                } else {
                    (&app.output_choice, &app.outputs, &info.output_name)
                };
                let named = choice.as_ref().map(|c| {
                    devices.iter().find(|d| d.uid == *c || d.name.eq_ignore_ascii_case(c)).map_or(opened, |d| &d.name)
                });
                let value = match named {
                    None => "macOS default".to_string(),
                    Some(name) => truncate(name, 28),
                };
                let about = match named {
                    None => format!("Follows macOS: now \"{opened}\". Changes while stopped."),
                    Some(name) if name != opened => format!("Chosen, but opened \"{opened}\"."),
                    Some(_) => "Changes while stopped: the song reopens with it.".to_string(),
                };
                (if input { "Input" } else { "Output" }, value, None, about)
            }
            SettingsRow::Computer => (
                "Computer sound",
                if info.computer_input.is_some() { "on" } else { "off" }.to_string(),
                None,
                match info.computer_input {
                    Some(c) => format!("Inputs {} and {}: what other apps play. Never monitored.", c + 1, c + 2),
                    None => "Record what other apps play (music, videos) as two more inputs.".into(),
                },
            ),
            SettingsRow::Tape => (
                "Tape saturation",
                snap.tape.label().to_string(),
                None,
                "Off, light, hot or distorted: on playback and exports.".into(),
            ),
            SettingsRow::Monitor => (
                "Monitor",
                snap.monitor.label().to_string(),
                None,
                "Hear armed tracks' inputs through Tejp: on or off.".into(),
            ),
        };
        let chosen = i == row;
        if chosen {
            help = about;
        }
        let mut spans = vec![
            Span::raw("  "),
            Span::styled(format!(" {label:<LABEL$}"), if chosen { lit(highlight()) } else { Style::new() }),
            Span::raw("  "),
        ];
        let arrow = |a: &'static str| Span::styled(a, if chosen { Style::new() } else { dim() });
        spans.push(arrow("◂ "));
        spans.push(Span::styled(format!("{value:<12}"), Style::new().add_modifier(Modifier::BOLD)));
        spans.push(arrow(" ▸"));
        if let Some(color) = swatch {
            spans.push(Span::raw("  "));
            spans.push(Span::styled("    ", lit(color)));
        }
        lines.push(Line::from(spans));
    }
    lines.push(Line::default());
    // Always two rows, so the page keeps its height from setting to setting.
    let mut help = wrap(&help, 60);
    help.resize(help.len().max(2), String::new());
    lines.extend(help.into_iter().map(|l| Line::styled(format!("  {l}"), dim())));
    let keys = vec![vec![("↑ ↓", "choose")], vec![("← →", "change")], vec![("esc", "close")]];
    draw_panel(f, "SETTINGS", Vec::new(), lines, keys, 66);
}

/// A panel in the middle of the screen: a QR code if there is one, `text`,
/// and the keys in columns. It grows (from `min_w`) to what is in it. Where
/// the window is too short, the QR code goes first; the keys always show.
fn draw_panel(f: &mut Frame, title: &str, qr: Vec<Line>, mut text: Vec<Line<'static>>, keys: Vec<Group>, min_w: u16) {
    let area = app_area(f.area());
    let mut keys = columns(keys, 2, area.width.saturating_sub(3) as usize, dim());
    if !keys.is_empty() {
        keys.insert(0, Line::default());
    }
    keys.push(Line::default());
    let mut qr = qr;
    if !qr.is_empty() && qr.len() + text.len() + keys.len() + 2 > area.height as usize {
        qr.clear();
        text.insert(1, Line::styled("  (The QR code shows in a taller window.)", dim()));
    }
    let qr_w = widest(&qr);
    let w = (widest(&text).max(widest(&keys)) + 3).max(qr_w + 4).max(min_w as usize).min(area.width as usize);
    let pad = w.saturating_sub(2 + qr_w) / 2;
    let mut all: Vec<Line> = Vec::new();
    for mut l in qr {
        l.spans.insert(0, Span::raw(" ".repeat(pad)));
        all.push(l);
    }
    all.extend(text);
    let h = ((all.len() + keys.len() + 2) as u16).min(area.height);
    let w = w as u16;
    let rect = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(accent()))
        .title(format!(" {} ", truncate(title, w.saturating_sub(4) as usize)));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let [above, below] = Layout::vertical([Constraint::Fill(1), Constraint::Length(keys.len() as u16)]).areas(inner);
    f.render_widget(Paragraph::new(all), above);
    f.render_widget(Paragraph::new(keys), below);
}

/// A QR code as text: two rows of modules per line with half blocks, dark on
/// light with a quiet zone, in plain black and white so cameras read it in
/// any terminal theme.
pub fn qr_lines(text: &str) -> Vec<Line<'static>> {
    use qrcode::{Color as Module, EcLevel, QrCode};
    let Ok(code) = QrCode::with_error_correction_level(text, EcLevel::L) else { return Vec::new() };
    const QUIET: usize = 2;
    let w = code.width();
    let size = w + 2 * QUIET;
    let modules = code.to_colors();
    let dark = |x: usize, y: usize| {
        x >= QUIET
            && y >= QUIET
            && x < w + QUIET
            && y < w + QUIET
            && modules[(y - QUIET) * w + x - QUIET] == Module::Dark
    };
    let shade = |d: bool| if d { Color::Black } else { Color::White };
    (0..size.div_ceil(2))
        .map(|row| {
            let spans: Vec<Span> = (0..size)
                .map(|x| {
                    let (top, bottom) = (dark(x, 2 * row), dark(x, 2 * row + 1));
                    Span::styled("▀", Style::new().fg(shade(top)).bg(shade(bottom)))
                })
                .collect();
            Line::from(spans)
        })
        .collect()
}

/// The phone remote (w): a QR code with the remote's address, and help to
/// get the phone onto the same network, or onto the Mac's own.
fn draw_phone(f: &mut Frame, app: &App) {
    let p = &app.phone;
    let qr = p.url.as_deref().map(qr_lines).unwrap_or_default();
    let mut text: Vec<Line> = vec![Line::default()];
    let say = |t: String| keyed_line(&format!("  {t}"), Style::new());
    let note = |t: String| keyed_line(&format!("  {t}"), dim());
    if p.connected {
        text.push(Line::from(Span::styled(
            "  ● remote connected",
            Style::new().fg(GREEN).add_modifier(Modifier::BOLD),
        )));
    } else if p.url.is_some() {
        text.push(say("Scan with the phone's camera:".into()));
    }
    if let Some(url) = &p.url {
        text.push(note(url.clone()));
    }
    if text.len() > 1 {
        text.push(Line::default());
    }
    match (p.on, &p.own_network, &p.url) {
        (false, _, _) => {
            text.push(say("The phone remote is off: nothing runs, nothing listens.".into()));
            text.push(say("Turned on, it shows a QR code to scan.".into()));
            text.push(Line::default());
            text.push(note("No Wi-Fi here? The Mac can make a network of its own".into()));
            text.push(note("(it leaves the current Wi-Fi).".into()));
        }
        (true, Some(name), _) => {
            text.push(say(format!("Wi-Fi network “{name}” is on: join it on the phone")));
            text.push(say("first, then scan.".into()));
            if p.url.is_none() {
                text.push(note("Waiting for the Mac's address on it…".into()));
            }
            text.push(note("Stopped, the Mac goes back to its usual Wi-Fi.".into()));
        }
        (true, None, None) => {
            text.push(say("The Mac is on no network.".into()));
            text.push(say("It can make a Wi-Fi network “Tejp” for the phone.".into()));
        }
        (true, None, Some(_)) => {
            text.push(note("Phone and Mac must be on the same Wi-Fi.".into()));
            text.push(note("No Wi-Fi here? The Mac can make one (it leaves the current).".into()));
        }
    }
    if let Some(e) = &p.error {
        text.push(Line::default());
        for chunk in wrap(e, 60) {
            text.push(Line::from(Span::styled(format!("  {chunk}"), Style::new().fg(YELLOW))));
        }
    }

    let network = if p.own_network.is_some() { "stop Wi-Fi network" } else { "make Wi-Fi network" };
    let remote = if p.on { "turn off" } else { "turn on" };
    let keys = vec![vec![("s", remote)], vec![("n", network)], vec![("w", "close")]];
    draw_panel(f, if p.on { "PHONE REMOTE · on" } else { "PHONE REMOTE · off" }, qr, text, keys, 66);
}

/// A password as shown: dots unless it is to be read.
fn secret(password: &str, visible: bool) -> String {
    if visible { password.to_string() } else { "•".repeat(password.chars().count()) }
}

/// Sharing a song (e s): progress, then the link with its QR code and the
/// password to send to the band. `song` is its name when it is shared from
/// the song list.
pub fn draw_share(f: &mut Frame, share: &ShareView, progress: Option<f32>, song: Option<&str>) {
    let say = |t: String| keyed_line(&format!("  {t}"), Style::new());
    let note = |t: String| keyed_line(&format!("  {t}"), dim());
    let mut lines = vec![Line::default()];
    let mut qr = Vec::new();
    // From the song list esc stops the mixing, and the panel stays until the
    // server has answered; in the song it all goes on with the panel closed.
    let esc = match share {
        ShareView::Password { .. } => ("esc", "cancel"),
        ShareView::Mixing if song.is_some() => ("esc", "cancel"),
        ShareView::Uploading | ShareView::Deleting if song.is_some() => ("", ""),
        _ => ("esc", "close"),
    };
    let keys: Vec<Group> = match share {
        // The password, then the song on the server: shared, deleted.
        ShareView::Password { shared, visible, .. } => vec![
            vec![("tab", if *visible { "hide password" } else { "show password" }), ("ctrl-u", "clear password")],
            vec![("enter", "mix and share"), if *shared { ("ctrl-d", "delete share") } else { ("", "") }],
            vec![esc],
        ],
        ShareView::Done { band, password, copied, state, visible, .. } => vec![
            vec![
                match (password.is_empty(), *visible) {
                    (true, _) => ("", ""),
                    (_, true) => ("tab", "hide password"),
                    (_, false) => ("tab", "show password"),
                },
                ("p", "change password"),
            ],
            vec![(
                "c",
                match (band, copied) {
                    (Some(_), Some(Copied::Band)) => "copy song link",
                    (Some(_), _) => "copy band page",
                    (None, _) => "copy link",
                },
            )],
            vec![if *state == Shared::Changed { ("s", "share new mix") } else { ("", "") }, ("d", "delete share")],
            vec![esc],
        ],
        ShareView::ConfirmDelete => vec![vec![("y", "delete share")], vec![("any other key", "keep it")]],
        ShareView::Deleted => vec![vec![("s", "share again")], vec![esc]],
        ShareView::Failed(_) | ShareView::DeleteFailed(_) => vec![vec![("s", "try again")], vec![esc]],
        ShareView::Mixing | ShareView::Uploading | ShareView::Deleting => vec![vec![esc]],
    };
    match share {
        ShareView::Password { input, error, visible, .. } => {
            lines.push(say("Password for the band:".into()));
            lines.push(Line::from(vec![
                Span::raw("  > "),
                Span::styled(secret(input, *visible), Style::new().add_modifier(Modifier::BOLD)),
                Span::styled("▏", Style::new().fg(accent())),
            ]));
            if let Some(e) = error {
                lines.push(Line::from(Span::styled(format!("  {e}"), Style::new().fg(YELLOW))));
            }
            lines.push(Line::default());
            lines.push(note("Keep one password for all of a band's songs, so they".into()));
            lines.push(note("only remember one. Case, spaces and dashes don't matter.".into()));
        }
        ShareView::ConfirmDelete => {
            lines.push(Line::from(Span::styled(
                "  Delete this song from the share server?",
                Style::new().fg(YELLOW).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::default());
            lines.push(say("Its link stops working, every mix of it there goes,".into()));
            lines.push(say("and it leaves the band page. The song here stays.".into()));
        }
        ShareView::Deleting => lines.push(say("Deleting it from the share server…".into())),
        ShareView::Deleted => {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled("● deleted", Style::new().fg(GREEN).add_modifier(Modifier::BOLD)),
            ]));
            lines.push(say("The song is off the share server: its link no longer works.".into()));
            lines.push(Line::default());
            lines.push(note("Shared again, it gets a new link.".into()));
        }
        ShareView::Mixing => {
            let pct = progress.map(|p| format!(" {:.0}%", p * 100.0)).unwrap_or_default();
            lines.push(say(format!("Mixing L–R to MP3…{pct}")));
        }
        ShareView::Uploading => lines.push(say("Uploading the mix…".into())),
        ShareView::Done { link, band, password, copied, state, visible, .. } => {
            // The QR code is for the band page: one link for all the band's songs.
            qr = qr_lines(band.as_deref().unwrap_or(link));
            let status = if *state == Shared::UpToDate { "● up to date" } else { "● shared" };
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(status, Style::new().fg(GREEN).add_modifier(Modifier::BOLD)),
                Span::styled(
                    match copied {
                        Some(Copied::Band) => "  (band page copied)",
                        Some(Copied::Link) if band.is_some() => "  (song link copied)",
                        Some(Copied::Link) => "  (link copied)",
                        None => "",
                    },
                    dim(),
                ),
            ]));
            if let Some(band) = band {
                lines.push(say("Band page, every song with this password:".into()));
                lines.push(say(band.clone()));
            } else {
                lines.push(say(link.clone()));
            }
            lines.push(Line::from(vec![
                Span::raw("  password  "),
                // A song shared from another Mac comes without its password.
                match password.is_empty() {
                    true => Span::styled("not known on this Mac", dim()),
                    false => Span::styled(secret(password, *visible), Style::new().add_modifier(Modifier::BOLD)),
                },
            ]));
            if band.is_some() {
                lines.push(Line::default());
                lines.push(note("This song only:".into()));
                lines.push(note(link.clone()));
            }
            lines.push(Line::default());
            match state {
                Shared::Sent if band.is_some() => {
                    lines.push(note("Send the band page and password once: new songs show there.".into()));
                }
                Shared::Sent => lines.push(note("Send the link and the password to the band.".into())),
                Shared::UpToDate => lines.push(note("Nothing has changed since this mix was shared.".into())),
                Shared::Changed => {
                    lines.push(Line::styled(
                        "  The song has changed since this mix was shared.",
                        Style::new().fg(YELLOW),
                    ));
                }
            }
        }
        ShareView::DeleteFailed(e) => {
            for chunk in wrap(&format!("Still shared: {e}"), 60) {
                lines.push(Line::from(Span::styled(format!("  {chunk}"), Style::new().fg(YELLOW))));
            }
        }
        ShareView::Failed(e) => {
            for chunk in wrap(&format!("Not shared: {e}"), 60) {
                lines.push(Line::from(Span::styled(format!("  {chunk}"), Style::new().fg(YELLOW))));
            }
        }
    }
    let title = format!("SHARE · {}", song.unwrap_or("listening link"));
    draw_panel(f, &title, qr, lines, keys, 66);
}

/// Splits `text` into lines of at most `width` characters, at spaces.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match out.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => out.push(word.to_string()),
        }
    }
    out
}

/// Fits a timeline of `[0, end)` into `width` columns: which columns hold audio.
fn timeline(regions: &[(u64, u64)], end: u64, width: usize) -> Vec<bool> {
    let end = end.max(1);
    (0..width)
        .map(|c| {
            let from = end * c as u64 / width as u64;
            let to = (end * (c as u64 + 1) / width as u64).max(from + 1);
            regions.iter().any(|&(s, e)| s < to && e > from)
        })
        .collect()
}

/// The column of `pos` on a timeline of `[0, end)` in `width` columns.
fn timeline_col(pos: u64, end: u64, width: usize) -> usize {
    ((pos as u128 * width as u128 / end.max(1) as u128) as usize).min(width - 1)
}

/// Track info (enter): a lane per track showing where there is audio, then the
/// selected track's regions and whether the counter is on free tape.
fn draw_track_info(f: &mut Frame, app: &App, snap: &Snapshot, info: &EngineInfo) {
    let rate = info.sample_rate;
    let area = app_area(f.area());
    let w = 78.min(area.width);
    const LABEL: usize = 11; // " 8 El.Bass "
    let bar = (w as usize).saturating_sub(2 + LABEL + 2 + 1).max(10);
    // The tape shown: to the end of the song, the counter or R, at least a minute.
    let audio_end = app.audio.iter().flat_map(|(r, _)| r.last()).map(|r| r.1).max().unwrap_or(0);
    let last_locate = snap.locates.iter().flatten().copied().max().unwrap_or(0);
    let end =
        audio_end.max(app.song.length).max(snap.position).max(app.song.r()).max(last_locate).max(rate as u64 * 60);
    let end = end + end / 20; // a little room after the last note
    let sel = app.selected.min(NUM_TRACKS - 1);
    let mut lines = vec![Line::default()];

    for t in 0..NUM_TRACKS {
        let (regions, _) = &app.audio[t];
        let selected = t == app.selected;
        let label = format!(" {} {:<7} ", t + 1, app.names[t]);
        let mut spans = vec![Span::styled(label, if selected { lit(accent()) } else { Style::new() })];
        spans.push(Span::styled("▕", dim()));
        let fill = if selected { Style::new().fg(accent()) } else { Style::new() };
        for has in timeline(regions, end, bar) {
            spans.push(if has { Span::styled("█", fill) } else { Span::styled("·", dim()) });
        }
        spans.push(Span::styled("▏", dim()));
        if snap.tracks[t].recording {
            spans.push(Span::styled("●", Style::new().fg(RED).add_modifier(Modifier::BOLD)));
        } else if snap.tracks[t].armed {
            spans.push(Span::styled("○", Style::new().fg(RED)));
        }
        lines.push(Line::from(spans));
    }

    // Under the lanes: locate points, L, R and the counter (▲), then the times
    // at both ends. Where two share a column the later one here wins.
    let mut marks = vec![(" ", Style::new()); bar];
    const DIGITS: [&str; 4] = ["1", "2", "3", "4"];
    for (i, at) in snap.locates.iter().enumerate() {
        if let (Some(at), Some(d)) = (at, DIGITS.get(i)) {
            marks[timeline_col(*at, end, bar)] = (d, Style::new().fg(YELLOW));
        }
    }
    marks[timeline_col(app.song.l(), end, bar)] = ("L", dim());
    marks[timeline_col(app.song.r(), end, bar)] = ("R", dim());
    marks[timeline_col(snap.position, end, bar)] = ("▲", Style::new().fg(accent()).add_modifier(Modifier::BOLD));
    let mut spans = vec![Span::raw(" ".repeat(LABEL + 1))];
    spans.extend(marks.into_iter().map(|(c, s)| Span::styled(c, s)));
    lines.push(Line::from(spans));
    let (from, to) = (format_counter(0, rate), format_counter(end, rate));
    lines.push(Line::from(vec![
        Span::raw(" ".repeat(LABEL + 1)),
        Span::styled(format!("{from}{to:>width$}", width = bar - from.len()), dim()),
    ]));
    let points: Vec<String> = snap
        .locates
        .iter()
        .enumerate()
        .filter_map(|(i, at)| at.map(|at| format!("{} {}", i + 1, format_counter(at, rate))))
        .collect();
    if !points.is_empty() {
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(LABEL + 1)),
            Span::styled("locate ", dim()),
            Span::styled(points.join("  ·  "), Style::new().fg(YELLOW)),
        ]));
    }
    lines.push(Line::default());

    // The selected track in words.
    let (regions, takes) = &app.audio[sel];
    let name = if app.names[sel].is_empty() { String::new() } else { format!(" · {}", app.names[sel]) };
    lines
        .push(Line::from(Span::styled(format!(" TRACK {}{name}", sel + 1), Style::new().add_modifier(Modifier::BOLD))));
    let recording = snap.tracks[sel].recording;
    if regions.is_empty() && !recording {
        lines.push(Line::from(Span::styled(" Empty: free to record on.", Style::new().fg(GREEN))));
    } else {
        let parts = match regions.len() {
            1 => "1 part".to_string(),
            n => format!("{n} parts"),
        };
        let takes = match takes {
            1 => "1 take".to_string(),
            n => format!("{n} takes"),
        };
        let now = if recording { " · recording now" } else { "" };
        lines.push(Line::from(format!(" Audio in {parts} from {takes}{now}")));
        const SHOWN: usize = 4;
        for &(s, e) in regions.iter().take(SHOWN) {
            let secs = (e - s) as f64 / rate.max(1) as f64;
            lines.push(Line::from(vec![
                Span::raw(format!("   {} – {}", format_counter(s, rate), format_counter(e, rate))),
                Span::styled(format!("   {secs:.1} s"), dim()),
            ]));
        }
        if regions.len() > SHOWN {
            lines.push(Line::from(Span::styled(format!("   … and {} more", regions.len() - SHOWN), dim())));
        }
    }
    let here = format_counter(snap.position, rate);
    let at_counter = regions.iter().any(|&(s, e)| s <= snap.position && snap.position < e);
    lines.push(Line::from(if at_counter {
        vec![
            Span::raw(format!(" At the counter ({here}): ")),
            Span::styled("audio. Recording here replaces it (u undoes).", Style::new().fg(YELLOW)),
        ]
    } else {
        let next = regions.iter().find(|&&(s, _)| s > snap.position).map(|&(s, _)| s);
        let mut v =
            vec![Span::raw(format!(" At the counter ({here}): ")), Span::styled("free", Style::new().fg(GREEN))];
        if let Some(next) = next {
            v.push(Span::raw(format!(" until {}", format_counter(next, rate))));
        }
        v.push(Span::raw("."));
        v
    }));

    let keys = vec![vec![("↑ ↓", "choose track")], vec![("esc", "close")]];
    draw_panel(f, "TRACK INFO", Vec::new(), lines, keys, w);
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max - 1).collect::<String>() + "…" }
}

fn draw_title(f: &mut Frame, area: Rect, app: &App, info: &EngineInfo) {
    let album = app.album(info).map(|a| format!("{a}/")).unwrap_or_default();
    let line = Line::from(vec![
        Span::styled(" TEJP ", lit(highlight())),
        Span::styled(format!("  {album}"), Style::new().fg(accent())),
        Span::styled(info.project_name.clone(), Style::new().fg(accent()).add_modifier(Modifier::BOLD)),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

fn draw_info(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot, info: &EngineInfo) {
    let text = info_text(app, snap, info, area.width as usize);
    f.render_widget(Paragraph::new(Line::from(Span::styled(text, dim()))), area);
}

/// The line under the title: rate, devices, buffer, latency, tape setting and
/// the phone. Made to fit `width`: long device names are shortened first,
/// then the least needed parts go, so the tape setting and PHONE always show.
fn info_text(app: &App, snap: &Snapshot, info: &EngineInfo, width: usize) -> String {
    let tail = format!(
        "rt {:.1} ms · TAPE {}{}",
        info.latency_ms(),
        snap.tape.label(),
        if app.phone.on { " · PHONE" } else { "" }
    );
    let rate = format!("{:.1} kHz", info.sample_rate as f32 / 1000.0);
    let devices = |max: usize| {
        if info.input_name == info.output_name {
            truncate(&info.input_name, max + 6)
        } else {
            format!("{} → {}", truncate(&info.input_name, max), truncate(&info.output_name, max))
        }
    };
    let buf = format!("buf {}", info.buffer_frames);
    let mut tries = Vec::new();
    for max in [22, 16, 11] {
        tries.push(vec![rate.clone(), "24-bit".into(), devices(max), buf.clone(), tail.clone()]);
    }
    tries.push(vec![rate.clone(), devices(11), buf.clone(), tail.clone()]);
    tries.push(vec![rate.clone(), devices(8), tail.clone()]);
    tries.push(vec![rate.clone(), tail.clone()]);
    tries.push(vec![tail]);
    let fits = |t: &String| t.chars().count() <= width;
    let texts: Vec<String> = tries.into_iter().map(|parts| format!(" {}", parts.join(" · "))).collect();
    texts.iter().find(|t| fits(t)).cloned().unwrap_or_else(|| truncate(texts.last().unwrap(), width.max(2)))
}

/// The box around a section: blue while it has focus.
fn section(app: &App, focus: Focus) -> Block<'static> {
    let style = if app.focus == focus { Style::new().fg(highlight()) } else { dim() };
    Block::bordered().border_type(BorderType::Rounded).border_style(style)
}

fn draw_counter(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot) {
    let mut block = section(app, Focus::Counter);
    // In the top border: the L and R markers (what exports cover) and the
    // song length (where the last audio ends). Markers that are not set show
    // their automatic value, dimmed. The time of the marker the counter last
    // passed is bright.
    let song = &app.song;
    let time = |frames: u64| format_counter(frames, snap.sample_rate);
    let (l, r) = (song.l(), song.r());
    let passed = passed_marker(snap, l, r);
    let marker = |name: char, at: u64, set: bool| {
        let lit_now = matches!((passed, name), (Some(Marker::L), 'L') | (Some(Marker::R), 'R'));
        let value = if lit_now {
            // Not dimmed with the border when the counter has no focus.
            Style::new().fg(accent()).add_modifier(Modifier::BOLD).remove_modifier(Modifier::DIM)
        } else if set {
            Style::new()
        } else {
            dim()
        };
        [Span::styled(format!(" {name} "), dim()), Span::styled(time(at), value)]
    };
    let mut markers = marker('L', l, song.start.is_some()).to_vec();
    markers.push(Span::raw(" "));
    markers.extend(marker('R', r, song.end.is_some()));
    markers.push(Span::raw(" "));
    block = block.title_top(Line::from(markers).alignment(Alignment::Left)).title_top(
        Line::from(vec![
            Span::styled(" LENGTH ", dim()),
            Span::styled(time(song.length), Style::new().fg(accent()).add_modifier(Modifier::DIM)),
            Span::raw(" "),
        ])
        .alignment(Alignment::Right),
    );
    if snap.tracks.iter().any(|t| t.recording) {
        block = block.title_top(Line::from(Span::styled(" ● REC ", lit(RED))).alignment(Alignment::Center));
    } else if snap.transport.wants_roll() && !snap.rolling {
        let style = if app.blink_on() { lit(GREEN) } else { Style::new().fg(GREEN) };
        block = block.title_top(Line::from(Span::styled(" CUE ", style)).alignment(Alignment::Center));
    }
    let inner = block.inner(area);
    f.render_widget(block, area);

    let inner = match locate_line(snap, passed) {
        Some(line) => {
            let [digits, loc] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
            f.render_widget(Paragraph::new(line.alignment(Alignment::Center)), loc);
            digits
        }
        None => inner,
    };
    // A blank line above and below the big digits, when there is room.
    let inner = if inner.height >= font::HEIGHT as u16 + 2 {
        Rect { y: inner.y + 1, height: font::HEIGHT as u16, ..inner }
    } else {
        inner
    };
    let mut text = format_counter(snap.position, snap.sample_rate);
    if app.perf {
        // Performance mode: whole seconds, the milliseconds held at 000 so
        // the counter keeps its size.
        text.replace_range(6.., "000");
    }
    if inner.height < font::HEIGHT as u16 {
        // Compact: one line, letter-spaced.
        let spaced: String = text.chars().map(|c| format!("{c} ")).collect();
        let split = spaced.len().min(12);
        let line = Line::from(vec![
            Span::styled(spaced[..split].to_string(), Style::new().fg(accent()).add_modifier(Modifier::BOLD)),
            Span::styled(
                spaced[split..].to_string(),
                Style::new().fg(accent()).add_modifier(Modifier::DIM).add_modifier(Modifier::BOLD),
            ),
        ])
        .alignment(Alignment::Center);
        f.render_widget(Paragraph::new(line), inner);
        return;
    }
    let pad = (inner.width as usize).saturating_sub(font::width(&text)) / 2;
    let lines: Vec<Line> = font::render(&text)
        .into_iter()
        .map(|row| {
            let mut spans = vec![Span::raw(" ".repeat(pad))];
            for (i, part) in row {
                // Milliseconds (after the second colon) dimmed.
                let style = if i >= 6 {
                    Style::new().fg(accent()).add_modifier(Modifier::DIM)
                } else {
                    Style::new().fg(accent())
                };
                spans.push(Span::styled(part, style));
            }
            Line::from(spans)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

/// What a strip records from: "in 3", "in 3+4", or the computer's sound.
fn input_label(computer: Option<u16>, ch: u16, stereo: bool) -> String {
    match computer {
        Some(c) if ch >= c && stereo => "computer".into(),
        Some(c) if ch >= c => format!("comp {}", if ch == c { "L" } else { "R" }),
        _ if stereo => format!("in {}+{}", ch + 1, ch + 2),
        _ => format!("in {}", ch + 1),
    }
}

fn cell(text: impl Into<String>, style: Style) -> Span<'static> {
    let text = text.into();
    Span::styled(format!("{text:^COL_W$}"), style)
}

/// Columns a mixer strip takes: a stereo pair has one more, for its R meter.
fn strip_width(stereo: bool) -> usize {
    COL_W + usize::from(stereo)
}

fn master_cell(text: impl Into<String>, style: Style) -> Span<'static> {
    let text = text.into();
    Span::styled(format!("{text:^MASTER_W$}"), style)
}

fn label(text: &str) -> Span<'static> {
    Span::styled(format!(" {text:<w$}", w = LABEL_W - 1), dim())
}

fn pan_text(pan: f32) -> String {
    let p = (pan * 100.0).round() as i32;
    match p {
        0 => "C".into(),
        p if p < 0 => format!("L{}", -p),
        p => format!("R{p}"),
    }
}

/// Fader taper like a real console: most of the travel is around unity.
/// Points are (dB, position 0..1 from the bottom).
const TAPER: [(f32, f32); 8] = [
    (VOL_MIN_DB, 0.0),
    (-40.0, 0.14),
    (-30.0, 0.24),
    (-20.0, 0.36),
    (-10.0, 0.52),
    (-5.0, 0.64),
    (0.0, 0.78),
    (VOL_MAX_DB, 1.0),
];

fn fader_position(db: f32) -> f32 {
    let db = db.clamp(VOL_MIN_DB, VOL_MAX_DB);
    for w in TAPER.windows(2) {
        let ((d0, p0), (d1, p1)) = (w[0], w[1]);
        if db <= d1 {
            return p0 + (db - d0) / (d1 - d0) * (p1 - p0);
        }
    }
    1.0
}

/// Row (0 = top) of the fader knob for `db` in a fader `rows` tall.
fn fader_row(db: f32, rows: usize) -> usize {
    ((1.0 - fader_position(db)) * (rows - 1) as f32).round() as usize
}

/// Meter range: -48 dBFS at the bottom, 0 dBFS at the top.
const METER_FLOOR_DB: f32 = -48.0;
const EIGHTHS: [&str; 7] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇"];

fn meter_color(db: f32) -> Color {
    if db > -3.0 {
        RED
    } else if db > -12.0 {
        YELLOW
    } else {
        GREEN
    }
}

/// One character of a vertical meter: `row` counted from the top of `rows`.
fn meter_char(level: f32, row: usize, rows: usize) -> Span<'static> {
    let from_bottom = rows - 1 - row;
    let db = gain_to_db(level).max(METER_FLOOR_DB);
    let units = ((db - METER_FLOOR_DB) / -METER_FLOOR_DB * (rows * 8) as f32).round() as i32;
    let here = units - from_bottom as i32 * 8;
    let row_db = METER_FLOOR_DB * (1.0 - (from_bottom as f32 + 0.5) / rows as f32);
    let color = meter_color(row_db);
    match here {
        i32::MIN..=0 => Span::styled("╎", dim()),
        8.. => Span::styled("█", Style::new().fg(color)),
        n => Span::styled(EIGHTHS[n as usize - 1], Style::new().fg(color)),
    }
}

/// One character of a meter in performance mode: only a clip light at the
/// top, red for two seconds after the level reached full scale.
fn clip_char(clipping: bool, row: usize) -> Span<'static> {
    if row == 0 && clipping { Span::styled("█", Style::new().fg(RED)) } else { Span::styled("╎", dim()) }
}

/// The three-character fader slot: track with a 0 dB tick, or the knob.
/// The fader handle is its value, so every 1 dB step is visible even when the
/// handle stays on the same row: `[+1]`, `[0]`, `[-12]`, `[OFF]`.
/// The fader handle: the level in dB, with a decimal when it has one and it
/// fits in `width` (dropping the brackets if that makes it fit).
fn handle_text(db: f32, width: usize) -> String {
    if db <= VOL_MIN_DB {
        return "[OFF]".into();
    }
    let tenths = (db * 10.0).round() as i32;
    if tenths % 10 != 0 {
        let v = tenths as f32 / 10.0;
        if let Some(t) = [format!("[{v:+.1}]"), format!("{v:+.1}")].into_iter().find(|t| t.chars().count() <= width) {
            return t;
        }
    }
    match db.round() as i32 {
        0 => "[0]".into(),
        v => format!("[{v:+}]"),
    }
}

/// The fader slot (`width` wide, line in the middle): track with a 0 dB tick, or
/// the handle.
fn fader_slot(db: f32, row: usize, rows: usize, width: usize, selected: bool, active: bool) -> Span<'static> {
    let mid = (width - 1) / 2;
    if row == fader_row(db, rows) {
        let style = if selected {
            lit(highlight())
        } else if active {
            Style::new().add_modifier(Modifier::BOLD)
        } else {
            dim()
        };
        let text = handle_text(db, width);
        // Center the handle on the fader line.
        let left = mid.saturating_sub((text.chars().count() - 1) / 2);
        let right = width.saturating_sub(left + text.chars().count());
        Span::styled(format!("{}{text}{}", " ".repeat(left), " ".repeat(right)), style.add_modifier(Modifier::BOLD))
    } else if row == fader_row(0.0, rows) {
        let text = format!("{}╶┼╴{}", " ".repeat(mid - 1), " ".repeat(width - mid - 2));
        Span::styled(text, dim())
    } else {
        Span::styled(format!("{}│{}", " ".repeat(mid), " ".repeat(width - mid - 1)), dim())
    }
}

/// Scale labels for the fader, keyed by row.
fn scale_labels(rows: usize) -> Vec<Option<&'static str>> {
    let mut out = vec![None; rows];
    // In priority order: on short faders the later ones give way.
    for (db, text) in
        [(VOL_MAX_DB, "+6"), (0.0, "0"), (VOL_MIN_DB, "-∞"), (-10.0, "-10"), (-20.0, "-20"), (-40.0, "-40")]
    {
        let r = fader_row(db, rows);
        let free = out[r].is_none() && (r == 0 || out[r - 1].is_none()) && out.get(r + 1).is_none_or(|x| x.is_none());
        if free {
            out[r] = Some(text);
        }
    }
    out
}

/// Pan as a position on a short line: `───┃───`. The handle is drawn in the
/// selection blue when the track is selected and the mixer has focus.
fn pan_bar(pan: f32, selected: bool, focused: bool) -> Vec<Span<'static>> {
    const W: usize = 7;
    let idx = ((pan.clamp(-1.0, 1.0) + 1.0) / 2.0 * (W - 1) as f32).round() as usize;
    let handle = if selected && focused { Style::new().fg(highlight()) } else { Style::new() };
    (0..W)
        .map(|i| {
            if i == idx {
                Span::styled("┃", handle.add_modifier(Modifier::BOLD))
            } else if i == W / 2 {
                Span::styled("┼", dim())
            } else {
                Span::styled("─", dim())
            }
        })
        .collect()
}

/// Rows of the mixer that are not fader (its border included), with one input
/// line and the monitor line, plus the counter's LOC line (counted here for
/// the full layout's height). More armed tracks add input lines.
const MIXER_FIXED_ROWS: u16 = 13;
const FADER_MIN_ROWS: u16 = 5;
/// Terminal height needed for the big counter plus a usable fader.
const FULL_LAYOUT_ROWS: u16 = 3 + font::HEIGHT as u16 + 4 + MIXER_FIXED_ROWS + FADER_MIN_ROWS + TRANSPORT_ROWS;
/// Transport zone: a blank line, the three-row keys, their shortcuts, the
/// status line.
const TRANSPORT_ROWS: u16 = 6;
const FADER_MAX_ROWS: u16 = 9;

/// Mixer rows that are not fader: one input line per armed track (at least
/// one).
fn mixer_fixed_rows(snap: &Snapshot) -> u16 {
    let input_rows = snap.armed_tracks().count().max(1) as u16;
    MIXER_FIXED_ROWS - 2 + input_rows
}

/// The keys for the focused section, always shown under the mixer: three
/// columns, one per kind of thing (playing, recording, locating, ...), so
/// related keys sit together.
const LEGEND_KEY_W: usize = 8;
const LEGEND_DESC_W: usize = 16;
/// Three columns of key and description, two spaces after each.
const LEGEND_W: u16 = (3 * (LEGEND_KEY_W + LEGEND_DESC_W + 2)) as u16;

fn legend_lines(app: &App, snap: &Snapshot) -> Vec<Line<'static>> {
    const KEY_W: usize = LEGEND_KEY_W;
    const DESC_W: usize = LEGEND_DESC_W;
    let quit = if app.back_to_songs { "back to songs" } else { "quit" };
    // o says what it switches to.
    let monitor = match snap.monitor {
        MonitorMode::Off => "monitor on",
        MonitorMode::On => "monitor off",
    };
    let columns: [&[(&str, &str)]; 3] = match app.focus {
        // After e, l or L: what the next key does.
        _ if app.prefix == Some(Prefix::Export) => [
            // The mix.
            &[("e", "WAV + MP3"), ("w", "WAV only"), ("m", "MP3 only")],
            // The tracks, and the band.
            &[("t", "stems for a DAW"), ("s", "share link")],
            &[("esc", "cancel")],
        ],
        _ if app.prefix == Some(Prefix::Locate) => {
            [&[("1–4", "go to point")], &[("l", "go to L"), ("r", "go to R")], &[("esc", "cancel")]]
        }
        _ if app.prefix == Some(Prefix::Store) => [
            &[("1–4", "set point here")],
            &[("l", "set L here"), ("r", "set R here"), ("a", "L/R around sound")],
            &[("esc", "cancel")],
        ],
        Focus::Transport => [
            // Playing and winding.
            &[("space", "play / stop"), ("b  f", "rewind / forward"), (".", "stop ▸ start ▸ L"), ("0", "stop ▸ zero")],
            // Recording.
            &[
                ("r  *", "record, punch in"),
                ("p", "play, punch out"),
                ("g", "level check"),
                ("u  U", "undo / redo take"),
            ],
            // The song, and the input's level.
            &[("e", "export L–R"), ("o", monitor), ("[  ]", "input volume")],
        ],
        Focus::Mixer => [
            // The track.
            &[
                ("← → 1–8", "choose a track"),
                ("a  A", "arm / disarm all"),
                ("n", "name the track"),
                ("enter", "track info"),
            ],
            // Level and pan.
            &[("⇧↑ ⇧↓", "level ±1 dB"), ("⇧⌥↑ ⇧⌥↓", "level ±0.1 dB"), ("⇧← ⇧→", "pan ±10"), ("⇧⌥← ⇧⌥→", "pan ±1")],
            // Routing.
            &[("m  s", "mute / solo"), ("i  I", "input channel"), ("[  ]", "input volume"), ("k", "stereo / mono")],
        ],
        Focus::Counter => [
            // Moving.
            &[("← →", "nudge ½ second"), ("⇧← ⇧→", "prev/next marker"), ("0", "stop ▸ zero")],
            // Locating.
            &[("<  >", "set/clear L, R"), ("l", "locate"), ("L", "set locate")],
            // The song and Tape.
            &[("e", "export L–R"), (",", "settings"), ("w", "phone remote"), ("q", quit)],
        ],
    };
    let rows = columns.iter().map(|c| c.len()).max().unwrap_or(0);
    (0..rows)
        .map(|row| {
            let mut spans = Vec::new();
            for column in &columns {
                let (key, desc) = column.get(row).copied().unwrap_or(("", ""));
                spans.push(Span::styled(format!("{key:<KEY_W$}"), Style::new().add_modifier(Modifier::BOLD)));
                spans.push(Span::raw(format!("{desc:<DESC_W$}  ")));
            }
            Line::from(spans)
        })
        .collect()
}

fn draw_mixer(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot) {
    let plain = Style::new();
    let fader_rows = area.height.saturating_sub(mixer_fixed_rows(snap)).clamp(3, FADER_MAX_ROWS) as usize;
    // The selected track is lit blue while the mixer has focus, underlined otherwise
    // (its keys still work).
    let focused = app.focus == Focus::Mixer;
    let any_solo = snap.tracks.iter().any(|t| t.solo);
    let block = section(app, Focus::Mixer);
    let inner = block.inner(area);
    f.render_widget(block, area);
    // The strips keep their width and sit in the middle of a wider box.
    let strips = snap.strips();
    let strips_w: usize = strips.iter().map(|&(_, stereo)| strip_width(stereo)).sum();
    let area = center_width(inner, (LABEL_W + strips_w + MASTER_W) as u16);
    let mut lines = Vec::new();

    // The strips: a mono track, or a stereo pair: a mono strip with one more
    // column on the right, for the R meter.
    let extra = |stereo: bool| Span::raw(if stereo { " " } else { "" });
    let is_selected = |first: usize, stereo: bool| app.selected == first || (stereo && app.selected == first + 1);

    // Track numbers.
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    let number_style = |selected: bool| {
        if selected && focused {
            lit(highlight())
        } else if selected {
            Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::new().fg(accent()).add_modifier(Modifier::BOLD)
        }
    };
    for &(first, stereo) in &strips {
        let text = if stereo { format!("{} + {}", first + 1, first + 2) } else { (first + 1).to_string() };
        row.push(cell(text, number_style(is_selected(first, stereo))));
        row.push(extra(stereo));
    }
    row.push(master_cell("MASTER", number_style(app.selected == MASTER)));
    lines.push(Line::from(row));

    // Track names ("—" when a track has none). The selected one is edited in place.
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for &(first, stereo) in &strips {
        let name = &app.names[first];
        let selected = is_selected(first, stereo);
        row.push(match &app.naming {
            Some(typing) if selected => {
                let cursor = if typing.chars().count() < NAME_MAX { "▏" } else { "" };
                let style = Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
                cell(format!("{typing}{cursor}"), style)
            }
            _ if name.is_empty() => cell("—", dim()),
            _ if selected => cell(name.clone(), Style::new().add_modifier(Modifier::BOLD)),
            _ => cell(name.clone(), Style::new()),
        });
        row.push(extra(stereo));
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));

    // Input channel: a pair records two side by side.
    let mut row = vec![label("IN")];
    for &(first, stereo) in &strips {
        let text = input_label(app.computer_input, snap.tracks[first].input, stereo);
        row.push(cell(text, dim()));
        row.push(extra(stereo));
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));

    // Record lamp: off when safe, blinking red when armed, steady red while recording.
    let mut row = vec![label("ARM")];
    for &(first, stereo) in &strips {
        let tracks = &snap.tracks[first..first + if stereo { 2 } else { 1 }];
        let lit_now = tracks.iter().any(|t| t.recording || (t.armed && app.blink_on()));
        let lamp = if lit_now { ("●", Style::new().fg(RED).add_modifier(Modifier::BOLD)) } else { ("○", dim()) };
        row.push(cell(lamp.0, lamp.1));
        row.push(extra(stereo));
    }
    row.push(if app.master_clipping() { master_cell("CLIP", lit(RED)) } else { master_cell("", Style::new()) });
    lines.push(Line::from(row));

    // Faders with meters beside them (a pair: L and R), and the fader scale on
    // the left.
    let labels = scale_labels(fader_rows);
    for r in 0..fader_rows {
        let text = labels[r].unwrap_or("");
        let mut row = vec![Span::styled(format!("{text:>4} "), dim())];
        for &(first, stereo) in &strips {
            let t = &snap.tracks[first];
            let active = !t.mute && (!any_solo || t.solo);
            let selected = focused && is_selected(first, stereo);
            // Fader line under the track number, meter at the strip's right edge.
            // A stereo strip's R meter is its extra column.
            row.push(fader_slot(t.volume_db, r, fader_rows, COL_W - 1, selected, active));
            for t in first..first + if stereo { 2 } else { 1 } {
                row.push(if app.perf {
                    clip_char(app.track_clipping(t), r)
                } else {
                    meter_char(app.track_levels[t], r, fader_rows)
                });
            }
        }
        // Padding on both sides keeps fader and meters centered under MASTER.
        row.push(Span::styled(" ", Style::new()));
        row.push(fader_slot(snap.master_db, r, fader_rows, MASTER_W - 4, focused && app.selected == MASTER, true));
        for side in 0..2 {
            row.push(if app.perf {
                clip_char(app.master_clipping(), r)
            } else {
                meter_char(app.master_levels[side], r, fader_rows)
            });
        }
        row.push(Span::styled(" ", Style::new()));
        lines.push(Line::from(row));
    }

    // Pan: a position marker and the value. A pair's pan moves its stereo
    // picture.
    let mut row = vec![label("PAN")];
    for &(first, stereo) in &strips {
        // Center tick under the fader line.
        row.extend(pan_bar(snap.tracks[first].pan, is_selected(first, stereo), focused));
        row.push(Span::raw(" "));
        row.push(extra(stereo));
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for &(first, stereo) in &strips {
        row.push(cell(pan_text(snap.tracks[first].pan), dim()));
        row.push(extra(stereo));
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));

    // Mute / solo.
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for &(first, stereo) in &strips {
        let t = &snap.tracks[first];
        let m = if t.mute { lit(YELLOW) } else { dim() };
        let s = if t.solo { lit(GREEN) } else { dim() };
        row.push(Span::styled(" ", plain));
        row.push(Span::styled(" M ", m));
        row.push(Span::styled(" S ", s));
        row.push(Span::styled(" ", plain));
        row.push(extra(stereo));
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));
    lines.push(Line::raw(""));

    // Input meters for the armed tracks, and whether they are heard: not tied
    // to the strips, so they may run wider than they do.
    let strip_rows = lines.len() as u16;
    f.render_widget(Paragraph::new(lines), area);
    let mut below = input_meter_lines(app, snap);
    below.push(monitor_line(snap));
    let rest = Rect {
        y: area.y + strip_rows,
        height: area.height.saturating_sub(strip_rows),
        width: inner.right().saturating_sub(area.x),
        ..area
    };
    f.render_widget(Paragraph::new(below), rest);
}

/// The locate points, under the counter digits: the one the tape last passed
/// lit. None until a point is stored.
fn locate_line(snap: &Snapshot, passed: Option<Marker>) -> Option<Line<'static>> {
    if snap.locates.iter().all(Option::is_none) {
        return None;
    }
    let mut row = vec![Span::styled("LOC  ", dim())];
    let passed = match passed {
        Some(Marker::Locate(i)) => Some(i),
        _ => None,
    };
    for i in 0..NUM_LOCATES {
        let text = match snap.locates[i] {
            Some(pos) => format_counter(pos, snap.sample_rate),
            None => "--:--:---".into(),
        };
        let (number, time) = if passed == Some(i) {
            (lit(highlight()), Style::new().fg(accent()).add_modifier(Modifier::BOLD))
        } else if snap.locates[i].is_some() {
            (dim(), Style::new())
        } else {
            (dim(), dim())
        };
        if i > 0 {
            row.push(Span::raw("   "));
        }
        row.push(Span::styled(format!(" {} ", i + 1), number));
        row.push(Span::styled(format!(" {text}"), time));
    }
    Some(Line::from(row))
}

/// A marker on the tape: a locate point (0–3), L or R.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Marker {
    Locate(usize),
    L,
    R,
}

/// The one marker the tape last passed, lit in the counter box: the latest
/// locate point, L or R at or before the counter, whether the tape is moving
/// or not. Where several share a position, R wins over L and L over a locate
/// point.
fn passed_marker(snap: &Snapshot, l: u64, r: u64) -> Option<Marker> {
    let locates = snap.locates.iter().enumerate().filter_map(|(i, at)| at.map(|at| (at, Marker::Locate(i))));
    locates
        .chain([(l, Marker::L), (r, Marker::R)])
        .filter(|&(at, _)| at <= snap.position)
        .max_by_key(|&(at, m)| (at, matches!(m, Marker::L | Marker::R), m))
        .map(|(_, m)| m)
}

/// A horizontal input meter, `width` segments from -60 to 0 dBFS.
/// An input meter bar; `steady` (performance mode) is all green.
fn input_bar(level: f32, width: usize, steady: bool) -> Vec<Span<'static>> {
    let db = gain_to_db(level).max(-60.0);
    let filled = (((db + 60.0) / 60.0) * width as f32).round() as usize;
    let mut spans = vec![Span::styled("▕", dim())];
    for i in 0..width {
        let seg_db = -60.0 + 60.0 * (i as f32 + 0.5) / width as f32;
        let color = if steady {
            GREEN
        } else if seg_db > -3.0 {
            RED
        } else if seg_db > -12.0 {
            YELLOW
        } else {
            GREEN
        };
        if i < filled {
            spans.push(Span::styled("█", Style::new().fg(color)));
        } else {
            spans.push(Span::styled("·", dim()));
        }
    }
    spans.push(Span::styled("▏", dim()));
    spans
}

/// One input meter line per armed track: input → track, meter, level, CLIP.
/// Monitoring on or off, under the input meters: whether armed tracks' inputs
/// are heard through Tejp.
fn monitor_line(snap: &Snapshot) -> Line<'static> {
    let what = match snap.monitor {
        MonitorMode::On => "armed tracks' inputs heard through Tejp (some delay)",
        MonitorMode::Off => "armed tracks' inputs not heard here: monitor on your interface",
    };
    let state = match snap.monitor {
        MonitorMode::On => lit(GREEN),
        MonitorMode::Off => Style::new().add_modifier(Modifier::BOLD),
    };
    Line::from(vec![
        label("MON"),
        Span::styled(format!(" {} ", snap.monitor.label().to_uppercase()), state),
        Span::styled(format!("  {what}"), dim()),
    ])
}

fn input_meter_lines(app: &App, snap: &Snapshot) -> Vec<Line<'static>> {
    let armed: Vec<usize> = snap.armed_tracks().collect();
    if armed.is_empty() {
        let mut spans = vec![label("IN")];
        spans.extend(keyed("no track armed (select a track and press `a`)", dim()));
        return vec![Line::from(spans)];
    }
    armed
        .iter()
        .enumerate()
        .map(|(i, &t)| {
            // Performance mode: the average over about a second.
            let level = if app.perf { app.input_avg[t] } else { app.input_levels[t] };
            let mut spans = vec![if i == 0 { label("IN") } else { label("") }];
            spans.push(Span::styled(
                format!("{} → {}  ", input_label(app.computer_input, snap.tracks[t].input, false), t + 1),
                dim(),
            ));
            spans.extend(input_bar(level, 30, app.perf));
            let db = gain_to_db(level).max(-60.0);
            let text = if level <= 0.0 { "  -inf dB".to_string() } else { format!(" {db:>5.1} dB") };
            spans.push(Span::styled(text, Style::new()));
            // The CLIP light keeps its place, so what follows doesn't jump.
            if app.input_clipping(t) {
                spans.push(Span::styled(" CLIP ", lit(RED)));
            } else {
                spans.push(Span::raw("      "));
            }
            // The device's own volume for this input, before Tejp: [ ] turn it.
            match app.input_volumes.get(&snap.tracks[t].input) {
                Some(Some(v)) => {
                    spans.push(Span::styled("  device ", dim()));
                    spans.push(Span::raw(format!("{:+.1} dB ", v.db)));
                    spans.extend(keyed("`[ ]`", dim()));
                }
                Some(None) => spans.push(Span::styled("  level on the device", dim())),
                None => {}
            }
            Line::from(spans)
        })
        .collect()
}

/// Shortcuts under REW, PLAY, STOP, FF, REC and RTZ. A hint only shows when that
/// key would do something right now (space means play when stopped, stop otherwise;
/// `.` goes back to where play started, then to the marker before).
fn shortcut_hints(snap: &Snapshot, song: &crate::app::SongView) -> [&'static str; 6] {
    use TransportState::*;
    let s = snap.transport;
    let at_zero = snap.position == 0;
    let rew = if s == Rewinding || (at_zero && s == Stopped) { "" } else { "b" };
    let play = match s {
        Stopped => "space",
        Recording => "p  punch out",
        Playing | Rewinding | FastForwarding => "",
    };
    let stop = match StopReturn::next(snap, song) {
        _ if s != Stopped => "space  .",
        Some(to) => match to.says() {
            "back" => ".  back",
            "to zero" => ".  to 0",
            "to L" => ".  to L",
            "to R" => ".  to R",
            "to 1" => ".  to 1",
            "to 2" => ".  to 2",
            "to 3" => ".  to 3",
            _ => ".  to 4",
        },
        None => "",
    };
    let ff = if s == FastForwarding { "" } else { "f" };
    // Without an armed track REC does nothing (pressing it shows a warning).
    let rec = match s {
        _ if !snap.any_armed() => "",
        Recording | Rewinding | FastForwarding => "",
        Playing => "r  punch in",
        Stopped => "r",
    };
    let rtz = if at_zero && s != Playing { "" } else { "0" };
    [rew, play, stop, ff, rec, rtz]
}

/// A shortcut hint under a transport key, centered in `width`: its keys bold
/// ("space  ." is two keys, "r  punch in" a key and what it does).
fn shortcut_spans(hint: &str, width: usize) -> Vec<Span<'static>> {
    let marked: Vec<String> = hint
        .split("  ")
        .enumerate()
        .map(|(i, part)| if i == 0 || part.chars().count() == 1 { format!("`{part}`") } else { part.to_string() })
        .collect();
    let marked = marked.join("  ");
    let w = keyed_width(&marked);
    let left = width.saturating_sub(w) / 2;
    let right = width.saturating_sub(w + left);
    let mut spans = vec![Span::raw(" ".repeat(left))];
    if !hint.is_empty() {
        spans.extend(keyed(&marked, dim()));
    }
    spans.push(Span::raw(" ".repeat(right)));
    spans
}

/// How a transport key looks.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Look {
    /// Not latched: an outline with the label in this style.
    Outline(Style),
    /// Latched: filled with this color. Drawn with half blocks so its edges
    /// sit where an outline key's lines are: the same size, no gap.
    Solid(Color),
}

/// One of the three rows of a transport key, `width` wide.
fn key_row(label: &str, look: Look, width: usize, row: usize) -> Vec<Span<'static>> {
    let inner = width.saturating_sub(2);
    match look {
        Look::Solid(color) => {
            let edge = Style::new().fg(color);
            match row {
                0 => vec![Span::styled(format!("▗{}▖", "▄".repeat(inner)), edge)],
                2 => vec![Span::styled(format!("▝{}▘", "▀".repeat(inner)), edge)],
                _ => vec![
                    Span::styled("▐", edge),
                    Span::styled(format!("{label:^inner$}"), lit(color)),
                    Span::styled("▌", edge),
                ],
            }
        }
        Look::Outline(style) => frame(label, inner, row, dim(), style),
    }
}

/// A key outline in `border`, with the label row inside in `fill`.
fn frame(label: &str, inner: usize, row: usize, border: Style, fill: Style) -> Vec<Span<'static>> {
    match row {
        0 => vec![Span::styled(format!("╭{}╮", "─".repeat(inner)), border)],
        2 => vec![Span::styled(format!("╰{}╯", "─".repeat(inner)), border)],
        _ => vec![Span::styled("│", border), Span::styled(format!("{label:^inner$}"), fill), Span::styled("│", border)],
    }
}

/// Rows the line at the bottom takes: a long message gets a second one.
fn status_rows(status: &Line, width: u16) -> u16 {
    if status.width() > width as usize { 2 } else { 1 }
}

/// `legend_fits`: the legend above shows the keys, so a prompt needn't.
fn draw_transport(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot, export: Option<f32>, legend_fits: bool) {
    use TransportState::*;
    let s = snap.transport;
    let off = Look::Outline(dim());
    let play = match s {
        Playing | Recording if snap.rolling || app.blink_on() => Look::Solid(GREEN),
        _ => off,
    };
    let rec = if s == Recording {
        Look::Solid(RED)
    } else if snap.any_armed() {
        Look::Outline(Style::new().fg(RED).add_modifier(Modifier::BOLD))
    } else {
        off
    };
    let when = |on: bool, look: Look| if on { look } else { off };
    // (label, shortcut shown under the key, look)
    let [h_rew, h_play, h_stop, h_ff, h_rec, h_rtz] = shortcut_hints(snap, &app.song);
    let keys = [
        ("◀◀  REW", h_rew, when(s == Rewinding, Look::Solid(accent()))),
        ("▶  PLAY", h_play, play),
        // Stopped: lit in the theme's own text color.
        ("■  STOP", h_stop, when(s == Stopped, Look::Solid(Color::Reset))),
        ("▶▶  FF", h_ff, when(s == FastForwarding, Look::Solid(accent()))),
        ("●  REC", h_rec, rec),
        ("0  RTZ", h_rtz, off),
    ];
    let status = status_line(app, export, legend_fits, area.width);
    // A second row takes the blank one above the transport keys.
    let rows = status_rows(&status, area.width);
    let [_, keys_area, status_area] =
        Layout::vertical([Constraint::Length(2 - rows), Constraint::Length(4), Constraint::Length(rows)]).areas(area);
    let area = keys_area;
    // Keys as wide as the mixer strips together, one column apart, centered.
    let width = (MIXER_W - (keys.len() - 1)) / keys.len();
    let area = center_width(area, (keys.len() * width + keys.len() - 1) as u16);
    // Three rows: the label sits in the middle row of each solid key.
    let mut rows: [Vec<Span>; 3] = std::array::from_fn(|_| Vec::new());
    let mut hints = Vec::new();
    for (i, (text, shortcut, look)) in keys.into_iter().enumerate() {
        for (r, row) in rows.iter_mut().enumerate() {
            if i > 0 {
                row.push(Span::raw(" "));
            }
            row.extend(key_row(text, look, width, r));
        }
        if i > 0 {
            hints.push(Span::raw(" "));
        }
        hints.extend(shortcut_spans(shortcut, width));
    }
    let [top, middle, bottom] = rows.map(Line::from);
    let hints = Line::from(hints);

    f.render_widget(Paragraph::new(vec![top, middle, bottom, hints]), area);
    f.render_widget(Paragraph::new(status).wrap(Wrap { trim: false }), status_area);
}

/// The line at the bottom: a prompt, a message, or where all keys are.
fn status_line(app: &App, export: Option<f32>, legend_fits: bool, app_w: u16) -> Line<'static> {
    // Keys in prompts and messages are marked `like this` and drawn bold.
    if app.naming.is_some() {
        keyed_line(
            &format!(
                "  NAME track {}: up to {NAME_MAX} characters · `enter` save (empty clears) · `esc` cancel",
                app.selected + 1
            ),
            Style::new().fg(accent()),
        )
    } else if let Some(p) = app.prefix {
        let text = match (p, legend_fits) {
            (Prefix::Locate, true) => "LOCATE · go where?",
            (Prefix::Store, true) => "SET · which point?",
            (Prefix::Export, true) => "EXPORT L–R · as what?",
            (Prefix::Locate, _) => "LOCATE: `1–4` go to point · `l` go to L · `r` go to R",
            (Prefix::Store, _) => "SET: `1–4` point here · `l` L here · `r` R here · `a` L/R around sound",
            (Prefix::Export, _) => "EXPORT: `e` WAV + MP3 · `w` WAV · `m` MP3 · `t` stems · `s` share · `esc` cancel",
        };
        keyed_line(&format!("  {text}"), Style::new().fg(accent()))
    } else if let Some(trouble) = &app.audio_trouble {
        keyed_line(&format!("  ! {trouble}"), Style::new().fg(RED).add_modifier(Modifier::BOLD))
    } else if let Some(left) = app.checking {
        keyed_line(
            &format!("  LEVEL CHECK {:.0} s · play as hard as in a real take · `g` cancels", left.ceil()),
            Style::new().fg(accent()),
        )
    } else if let Some(progress) = export {
        Line::styled(format!("  EXPORT {:>3.0}%", progress * 100.0), Style::new().fg(accent()))
    } else {
        match app.status_text() {
            Some(Notice::Info(t)) => keyed_line(&format!("  {t}"), Style::new()),
            Some(Notice::Warn(t)) => keyed_line(&format!("  ! {t}"), Style::new().fg(YELLOW)),
            // In line with the legend's columns.
            None => {
                let quit = if app.back_to_songs { "songs" } else { "quit" };
                let mut spans = vec![Span::raw(" ".repeat((app_w.saturating_sub(LEGEND_W) / 2) as usize))];
                for (key, does) in [("↑ ↓", "sections"), ("?", "all keys"), ("q", quit)] {
                    let mark = format!("`{key:<LEGEND_KEY_W$}`{does:<w$}", w = LEGEND_DESC_W + 2);
                    spans.extend(keyed(&mark, dim()));
                }
                Line::from(spans)
            }
        }
    }
}

/// Every key, by what it is for.
fn help_sections(app: &App) -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        (
            "MOVING AROUND",
            vec![
                ("↑ ↓", "other section: counter, mixer, transport"),
                ("← →", "mixer: other track; counter: nudge the tape ½ second"),
                ("⇧ ← →", "counter: previous / next marker (0, L, R, 1–4)"),
            ],
        ),
        (
            "PLAYING",
            vec![
                ("space", "play / stop"),
                (".", "stop; stopped: back to where play started, then to the marker before"),
                ("0", "stop; stopped: to zero (also `Home`)"),
                ("b  f", "rewind / fast forward, until `space`"),
            ],
        ),
        (
            "RECORDING",
            vec![
                ("a  A", "arm or disarm the track / disarm all; arm several to record them together"),
                ("[  ]", "input volume on the audio device: lower it if CLIP shows"),
                ("g", "level check: play for 5 s, then the gain is set or suggested"),
                ("o", "monitor on / off: hear armed tracks through Tejp"),
                ("r  *", "record; while playing: punch in"),
                ("p", "play; while recording: punch out"),
                ("u  U", "undo / redo the last take, on every track it was recorded on"),
            ],
        ),
        (
            "MARKERS",
            vec![
                ("<  >", "set L / R (song start / end) here; again clears"),
                ("L 1–4", "set a locate point here"),
                ("L l  L r", "set L / R here"),
                ("L a", "set L / R around the sound recorded"),
                ("l 1–4", "go to a locate point"),
                ("l l  l r", "go to L / R"),
            ],
        ),
        (
            "TRACKS",
            vec![
                ("1–8", "choose a track (past 8 is the master)"),
                ("enter", "track info: where there is audio"),
                ("n", "name the track, e.g. El.Bass"),
                ("i  I", "next / previous input channel"),
                ("k", "stereo with its neighbour (1–2, 3–4…), or mono again"),
                ("m  s", "mute / solo"),
            ],
        ),
        (
            "LEVEL AND PAN",
            vec![
                ("⇧ ↑ ↓", "level ±1 dB; also `+ -`"),
                ("⇧⌥ ↑ ↓", "level ±0.1 dB"),
                ("⇧ ← →", "pan ±10; also `z x`"),
                ("⇧⌥ ← →", "pan ±1; also `Z X`"),
            ],
        ),
        (
            "EXPORTING L–R",
            vec![
                ("e e", "the mix as WAV + MP3"),
                ("e w  e m", "the mix as WAV / MP3 only"),
                ("e t", "stems for a DAW"),
                ("e s", "share link for the band"),
            ],
        ),
        (
            "SONG AND APP",
            vec![
                ("N", "rename the song; `album/song` puts it in an album"),
                (",", "settings: colors, sounds, devices, tape, monitor"),
                ("w", "phone remote"),
                ("q", if app.back_to_songs { "back to the song list (all is saved)" } else { "quit (all is saved)" }),
            ],
        ),
    ]
}

/// The sections as lines of at most `width`: long texts go on below.
fn help_lines(section: &(&'static str, Vec<(&'static str, &'static str)>), width: usize) -> Vec<Line<'static>> {
    const KEY_W: usize = 10;
    let heading = Style::new().fg(accent()).add_modifier(Modifier::BOLD);
    let mut lines = vec![Line::styled(format!(" {}", section.0), heading)];
    for (key, does) in &section.1 {
        // The marks take no room, so a line can only turn out shorter.
        for (i, text) in wrap(does, width.saturating_sub(KEY_W + 2)).into_iter().enumerate() {
            let key = if i == 0 { *key } else { "" };
            let mut spans = vec![Span::styled(format!("  {key:<KEY_W$}"), Style::new().add_modifier(Modifier::BOLD))];
            spans.extend(keyed(&text, Style::new()));
            lines.push(Line::from(spans));
        }
    }
    lines
}

/// All keys (?): in two columns where there is room, and scrolled where the
/// window is still too short.
fn draw_help(f: &mut Frame, app: &App) {
    let area = f.area();
    let sections = help_sections(app);
    let two = area.width >= 96;
    let w = if two { area.width.min(112) } else { area.width.min(78) };
    let col_w = if two { (w as usize - 4) / 2 } else { w as usize - 3 };
    let blocks: Vec<Vec<Line>> = sections.iter().map(|s| help_lines(s, col_w)).collect();
    // Two columns: as even as whole sections allow.
    let height = |b: &[Vec<Line>]| b.iter().map(|l| l.len() + 1).sum::<usize>().saturating_sub(1);
    let split = match two {
        true => {
            (1..blocks.len()).min_by_key(|&i| height(&blocks[..i]).max(height(&blocks[i..]))).unwrap_or(blocks.len())
        }
        false => blocks.len(),
    };
    let join = |b: &[Vec<Line<'static>>]| -> Vec<Line<'static>> { b.join(&Line::default()) };
    let (left, right) = (join(&blocks[..split]), join(&blocks[split..]));
    let rows = left.len().max(right.len()) as u16;
    let h = (rows + 2).min(area.height);
    let more = rows.saturating_sub(h.saturating_sub(2));
    let at = app.help_scroll.get().0.min(more);
    app.help_scroll.set((at, more));
    let rect = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, rect);
    let title =
        if more > 0 { " KEYS · `↑ ↓` scroll · any other key closes " } else { " KEYS · any key closes " };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(accent()))
        .title(keyed_line(title, Style::new()));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let [a, b] = Layout::horizontal([Constraint::Length(col_w as u16 + 1), Constraint::Fill(1)]).areas(inner);
    f.render_widget(Paragraph::new(left).scroll((at, 0)), a);
    f.render_widget(Paragraph::new(right).scroll((at, 0)), b);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tape_core::{Deck, NUM_TRACKS};

    fn render(width: u16, height: u16) -> String {
        let mut deck = Deck::new(48_000);
        deck.tracks[1].volume_db = -10.0;
        deck.tracks[2].pan = -1.0;
        deck.tracks[3].pan = 0.5;
        deck.tracks[4].mute = true;
        deck.tracks[2].armed = true;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let info = EngineInfo {
            project_name: "my-song".into(),
            project_dir: "my-song".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "MOTU 8pre".into(),
            output_name: "MOTU 8pre".into(),
            input_channels: 8,
            latency_frames: 380,
            computer_input: None,
        };
        let mut app = App::new();
        app.names[0] = "Drums".into();
        app.names[1] = "El.Bass".into();
        app.track_levels = [0.9, 0.5, 0.25, 0.1, 0.0, 0.05, 0.7, 1.0];
        app.master_levels = [0.6, 0.4];
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        app.song = crate::app::SongView { length: 48_000 * 222 + 4_800, start: Some(48_000 * 2), end: None };
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn renders_at_common_sizes() {
        let tall = render(80, 40);
        println!("{tall}");
        let short = render(80, 24);
        println!("{short}");
        assert!(short.contains("0 0 : 0 0 : 0 0 0"), "compact counter in short terminals");
        assert!(tall.contains("TEJP") && tall.contains("my-song"));
        assert!(tall.contains("╭ L 00:02:000  R 03:42:100 ─"), "markers bottom left in the counter box");
        assert!(tall.contains("─ LENGTH 03:42:100 ╮"), "length bottom right");
        assert!(tall.contains("Drums  El.Bass    —"), "track names under the numbers");
        assert!(tall.contains("MASTER") && tall.contains("REW"));
        // Each strip lines up: arm lamp, fader line, pan center and the C under it.
        // Column of `c` inside the mixer box (past its left border).
        let col = |line: &str, c: char| line.chars().skip(1).position(|x| x == c).unwrap();
        let lines: Vec<&str> = tall.lines().collect();
        let arm = lines.iter().find(|l| l.contains("ARM")).unwrap();
        let bottom_fader = lines.iter().find(|l| l.contains("-∞")).unwrap();
        let pan_values = lines.iter().find(|l| l.trim_start_matches('│').trim_start().starts_with("C ")).unwrap();
        assert_eq!(col(bottom_fader, '│'), col(arm, '○'), "fader line under the arm lamp");
        assert_eq!(col(pan_values, 'C'), col(arm, '○'), "pan value under the arm lamp");
        // Wide terminals: the app keeps its maximum width, centered, with the
        // mixer centered in its box.
        let wide = render(140, 40);
        let counter_top = wide.lines().nth(3).unwrap();
        assert_eq!(counter_top.trim_start().chars().count(), APP_MAX_W as usize);
        assert_eq!(counter_top.chars().take_while(|c| *c == ' ').count(), 20);
        let numbers = wide.lines().find(|l| l.contains("MASTER")).unwrap();
        let box_left = numbers.find('│').unwrap();
        let strip_left = numbers.find('1').unwrap();
        // 98 inside the box, 78 of strips: 10 columns each side, then the label and the centered "1".
        assert_eq!(strip_left - box_left - "│".len(), 10 + LABEL_W + 3);
        // Small terminals must not panic.
        let _ = render(80, 24);
        let _ = render(40, 10);
    }

    #[test]
    fn naming_a_track() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let snap = Deck::new(48_000).snapshot(false, [false; NUM_TRACKS]);
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut app = App::new();
        app.names[1] = "Bass".into();
        let press =
            |app: &mut App, code: KeyCode| app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &snap, &info);
        press(&mut app, KeyCode::Char('2'));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.naming.as_deref(), Some("Bass"));
        for c in ['x'; 3] {
            press(&mut app, KeyCode::Char(c));
        }
        assert_eq!(app.naming.as_deref(), Some("Bassxxx"));
        // Full: no more characters, and keys like space do not start the tape.
        assert!(press(&mut app, KeyCode::Char(' ')).is_empty());
        assert_eq!(app.naming.as_deref(), Some("Bassxxx"));
        for _ in 0..3 {
            press(&mut app, KeyCode::Backspace);
        }
        for c in ".El".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.renamed, Some((1, "Bass.El".into())));
        assert!(app.naming.is_none());
        // Esc keeps the old name.
        press(&mut app, KeyCode::Char('n'));
        press(&mut app, KeyCode::Char('z'));
        press(&mut app, KeyCode::Esc);
        assert!(app.naming.is_none());
    }

    #[test]
    fn markers_and_export_keys() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::{Command, ExportKind};
        let mut deck = Deck::new(48_000);
        deck.position = 1000;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut app = App::new();
        app.song = crate::app::SongView { length: 9000, start: None, end: None };
        let press =
            |app: &mut App, c: char| app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), &snap, &info);
        assert_eq!(press(&mut app, '<'), vec![Command::SetSongStart(Some(1000))]);
        app.song.start = Some(1000);
        assert_eq!(press(&mut app, '<'), vec![Command::SetSongStart(None)], "pressing again here clears L");
        assert_eq!(press(&mut app, '>'), vec![Command::SetSongEnd(Some(1000))]);
        // Going to R when it is automatic: the end of the audio.
        press(&mut app, 'l');
        assert_eq!(press(&mut app, 'r'), vec![Command::Locate(9000)], "l r: go to R, not record");
        press(&mut app, 'l');
        assert_eq!(press(&mut app, 'l'), vec![Command::Locate(1000)], "l l: go to L");
        press(&mut app, 'L');
        assert_eq!(press(&mut app, 'r'), vec![Command::SetSongEnd(Some(1000))], "L r: set R");
        press(&mut app, 'L');
        assert_eq!(press(&mut app, 'l'), vec![Command::SetSongStart(None)], "L l at L clears it, like <");
        press(&mut app, 'L');
        assert_eq!(press(&mut app, 'a'), vec![Command::MarkSound], "L a: L and R around the sound");
        press(&mut app, 'e');
        assert_eq!(press(&mut app, 'e'), vec![Command::Export(ExportKind::MixAndMp3)], "e e: WAV + MP3");
        press(&mut app, 'e');
        assert_eq!(press(&mut app, 'm'), vec![Command::Export(ExportKind::Mp3)]);
        press(&mut app, 'e');
        assert_eq!(press(&mut app, 'w'), vec![Command::Export(ExportKind::Mix)]);
        press(&mut app, 'e');
        assert_eq!(press(&mut app, 't'), vec![Command::Export(ExportKind::Tracks)]);
        press(&mut app, 'e');
        assert!(press(&mut app, 'x').is_empty(), "any other key cancels");
        assert!(app.prefix.is_none());
    }

    #[test]
    fn performance_mode_shows_seconds_clip_lights_and_steady_inputs() {
        let mut deck = Deck::new(48_000);
        deck.tracks[2].armed = true;
        deck.position = 48_000 * 12 + 24_000;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 8,
            latency_frames: 0,
            computer_input: None,
        };
        let mut app = App::new();
        app.track_levels = [0.9; NUM_TRACKS];
        app.master_levels = [0.9, 0.9];
        app.input_levels[2] = 1.0;
        app.input_avg[2] = 0.1;
        app.track_clip_until[0] = Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
        let screen = |app: &App, height: u16| {
            let mut term = Terminal::new(TestBackend::new(80, height)).unwrap();
            term.draw(|f| draw(f, app, &snap, &info, None)).unwrap();
            term.backend().buffer().clone()
        };
        let text = |buf: &ratatui::buffer::Buffer| -> Vec<String> {
            (0..buf.area.height).map(|y| (0..80).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect()
        };
        // Meter cells above the pan row: green or yellow blocks, and red ones.
        let meter_cells = |buf: &ratatui::buffer::Buffer| {
            let lines = text(buf);
            let pan = lines.iter().position(|l| l.contains("PAN")).unwrap() as u16;
            let (mut lit, mut red) = (0, 0);
            for y in 0..pan {
                for x in 0..80 {
                    let c = &buf[(x, y)];
                    if c.symbol() == "█" && c.fg == RED {
                        red += 1;
                    } else if "█▁▂▃▄▅▆▇".contains(c.symbol()) && (c.fg == GREEN || c.fg == YELLOW) {
                        lit += 1;
                    }
                }
            }
            (lit, red)
        };
        assert!(meter_cells(&screen(&app, 40)).0 > 20, "normal meters move");
        assert!(text(&screen(&app, 24)).iter().any(|l| l.contains("0 0 : 1 2 : 5 0 0")));

        app.perf = true;
        let buf = screen(&app, 40);
        assert_eq!(meter_cells(&buf), (0, 1), "only track 1's clip light");
        let lines = text(&buf);
        let input = lines.iter().find(|l| l.contains("in 3 → 3")).expect("input line");
        assert!(input.contains("-20.0 dB"), "the average: {input}");
        let y = lines.iter().position(|l| l.contains("in 3 → 3")).unwrap() as u16;
        let bar: Vec<_> = (0..80).map(|x| &buf[(x, y)]).filter(|c| c.symbol() == "█").collect();
        assert!(!bar.is_empty() && bar.iter().all(|c| c.fg == GREEN), "steady green");
        let short = text(&screen(&app, 24));
        assert!(short.iter().any(|l| l.contains("0 0 : 1 2 : 0 0 0")), "whole seconds, milliseconds held");
    }

    #[test]
    fn arming_is_a_checkbox_and_shows_a_meter_per_track() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::Command;
        let mut deck = Deck::new(48_000);
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 8,
            latency_frames: 0,
            computer_input: None,
        };
        let mut app = App::new();
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        // Arming track 2 leaves track 1 armed.
        deck.tracks[0].armed = true;
        app.selected = 1;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        assert_eq!(app.handle_key(key('a'), &snap, &info), vec![Command::SetArm { track: 1, armed: true }]);
        deck.tracks[1].armed = true;
        deck.tracks[5].armed = true;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        assert_eq!(app.handle_key(key('a'), &snap, &info), vec![Command::SetArm { track: 1, armed: false }]);
        assert_eq!(app.handle_key(key('A'), &snap, &info).len(), 3, "A disarms all");
        assert_eq!(app.handle_key(key('g'), &snap, &info), vec![Command::CheckLevels]);
        app.focus = crate::app::Focus::Mixer;
        let shift_up = KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT);
        assert_eq!(app.handle_key(shift_up, &snap, &info), vec![Command::SetVolume { track: 1, db: 1.0 }]);
        let shift_z = KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::SHIFT);
        assert_eq!(app.handle_key(shift_z, &snap, &info), vec![Command::SetPan { track: 1, pan: -0.01 }]);
        assert_eq!(pan_text(-0.01), "L1");

        app.input_levels[1] = 1.0;
        app.input_clip_until[1] = Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
        app.checking = Some(3.2);
        let mut term = Terminal::new(TestBackend::new(80, 40)).unwrap();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let buf = term.backend().buffer().clone();
        let text: String =
            (0..40).flat_map(|y| (0..80).map(move |x| (x, y))).map(|(x, y)| buf[(x, y)].symbol().to_string()).collect();
        let lines: Vec<String> = (0..40).map(|y| (0..80).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect();
        let at = lines.iter().position(|l| l.contains("│ IN  in 1 → 1")).expect("first input line");
        assert!(lines[at + 1].starts_with("│     in 2 → 2  ▕████") && lines[at + 1].contains("CLIP"));
        assert!(lines[at + 2].starts_with("│     in 6 → 6"), "a line for each armed track");
        assert!(!text.contains("LOC"), "no LOC line without locate points");
        assert!(text.contains("LEVEL CHECK 4 s · play as hard as in a real take · g cancels"));
    }

    #[test]
    fn arrows_move_between_sections_and_every_key_still_works() {
        use crate::app::Focus;
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::Command;
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut deck = Deck::new(48_000);
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        let press = |app: &mut App, code| app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &snap, &info);
        // Starts on the transport (its keys are pressed by shortcut, not chosen).
        assert_eq!(app.focus, Focus::Transport);
        assert!(press(&mut app, KeyCode::Right).is_empty());
        // Up: the mixer, track 1; ← → choose tracks, + - set the level.
        press(&mut app, KeyCode::Up);
        assert_eq!((app.focus, app.selected), (Focus::Mixer, 0));
        press(&mut app, KeyCode::Right);
        assert_eq!(press(&mut app, KeyCode::Char('+')), [Command::SetVolume { track: 1, db: 0.1 }]);
        assert_eq!(press(&mut app, KeyCode::Char('-')), [Command::SetVolume { track: 1, db: -0.1 }]);
        // Up again: the counter; once more wraps round to the transport.
        press(&mut app, KeyCode::Up);
        assert_eq!(app.focus, Focus::Counter);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.focus, Focus::Transport, "up wraps round");
        press(&mut app, KeyCode::Down);
        assert_eq!(app.focus, Focus::Counter, "and down wraps back");
        let screen = |app: &App| {
            let mut term = Terminal::new(TestBackend::new(80, 40)).unwrap();
            term.draw(|f| draw(f, app, &snap, &info, None)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..40).map(|y| (0..80).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>()
        };
        assert!(screen(&app).iter().any(|l| l.contains("<  >    set/clear L, R")), "the legend follows the focus");
        // Grouped by kind: the locate keys share a column.
        let at =
            |s: &[String], text: &str| s.iter().find_map(|l| Some(l[..l.find(text)?].chars().count())).expect(text);
        let s = screen(&app);
        let column = at(&s, "set/clear L, R");
        for other in ["locate", "set locate"] {
            assert_eq!(at(&s, other), column, "{other}");
        }
        if std::env::var_os("SHOW_LEGEND").is_some() {
            let was = app.focus;
            for focus in [Focus::Counter, Focus::Mixer, Focus::Transport] {
                app.focus = focus;
                let lines: Vec<String> = legend_lines(&app, &snap).iter().map(|l| l.to_string()).collect();
                eprintln!("{focus:?}:\n{}", lines.join("\n"));
            }
            app.focus = was;
        }
        // Number keys select a track and focus the mixer.
        press(&mut app, KeyCode::Char('3'));
        assert_eq!((app.focus, app.selected), (Focus::Mixer, 2));
        assert!(screen(&app).iter().any(|l| l.contains("⇧↑ ⇧↓   level ±1 dB")));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.focus, Focus::Transport);
        assert!(screen(&app).iter().any(|l| l.contains("space   play / stop")));

        // Keys work whatever has focus, also while recording.
        deck.handle(&Command::SetArm { track: 0, armed: true });
        deck.handle(&Command::Record);
        deck.position = 4800;
        let snap = deck.snapshot(true, [true; NUM_TRACKS]);
        let key = KeyEvent::new(KeyCode::Char('<'), KeyModifiers::NONE);
        assert_eq!(app.handle_key(key, &snap, &info), [Command::SetSongStart(Some(4800))]);
    }

    #[test]
    fn stop_returns_to_the_play_start_then_the_markers_before() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::Command;
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut app = App::new();
        app.song = crate::app::SongView { length: 900_000, start: Some(2_000), end: None };
        let mut deck = Deck::new(48_000);
        let stop = |deck: &mut Deck, app: &mut App| {
            let snap = deck.snapshot(deck.state.wants_roll(), [false; NUM_TRACKS]);
            let cmds = app.handle_key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::NONE), &snap, &info);
            for c in &cmds {
                deck.handle(c);
            }
            cmds
        };
        deck.position = 624_000; // 00:13:000
        deck.handle(&Command::Play);
        deck.advance(5_904); // 00:13:123
        deck.locates[2] = Some(300_000);
        assert_eq!(stop(&mut deck, &mut app), [Command::Stop], "playing: stops right there");
        assert_eq!(deck.position, 629_904);
        assert_eq!(stop(&mut deck, &mut app), [Command::Locate(624_000)], "stopped: back to where play started");
        assert_eq!(stop(&mut deck, &mut app), [Command::Locate(300_000)], "then the marker before: 3, even mid-wind");
        assert_eq!(stop(&mut deck, &mut app), [Command::Locate(2_000)], "then L");
        assert_eq!(stop(&mut deck, &mut app), [Command::Locate(0)], "then zero");
        while deck.state.is_winding() {
            deck.wind(512);
        }
        assert_eq!(deck.position, 0);
        assert!(stop(&mut deck, &mut app).is_empty(), "at zero it stays");
        // Wound past where play started: back there first.
        deck.position = 800_000;
        assert_eq!(stop(&mut deck, &mut app), [Command::Locate(624_000)]);
        // Winding, it only stops.
        deck.handle(&Command::Rewind);
        assert_eq!(stop(&mut deck, &mut app), [Command::Stop]);
    }

    #[test]
    fn k_links_a_pair_and_the_selection_treats_it_as_one() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::Command;
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 6,
            latency_frames: 0,
            computer_input: None,
        };
        let mut deck = Deck::new(48_000);
        let mut app = App::new();
        let press = |app: &mut App, deck: &mut Deck, code: KeyCode| {
            let snap = deck.snapshot(false, [false; NUM_TRACKS]);
            let cmds = app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &snap, &info);
            for c in &cmds {
                deck.handle(c);
            }
            cmds
        };
        press(&mut app, &mut deck, KeyCode::Char('4'));
        assert_eq!(press(&mut app, &mut deck, KeyCode::Char('k')), [Command::SetLink { track: 2, on: true }]);
        assert_eq!(app.selected, 2, "the pair is selected by its first track");
        press(&mut app, &mut deck, KeyCode::Char('2'));
        press(&mut app, &mut deck, KeyCode::Right);
        assert_eq!(app.selected, 2, "2 → the pair 3–4");
        press(&mut app, &mut deck, KeyCode::Right);
        assert_eq!(app.selected, 4, "past the pair in one step");
        press(&mut app, &mut deck, KeyCode::Left);
        assert_eq!(app.selected, 2, "back onto it");
        press(&mut app, &mut deck, KeyCode::Char('4'));
        assert_eq!(app.selected, 2, "4 selects the pair");
        press(&mut app, &mut deck, KeyCode::Char('i'));
        assert_eq!((deck.tracks[2].input, deck.tracks[3].input), (3, 4), "inputs move together");
        press(&mut app, &mut deck, KeyCode::Char('i'));
        press(&mut app, &mut deck, KeyCode::Char('i'));
        assert_eq!((deck.tracks[2].input, deck.tracks[3].input), (0, 1), "and wrap so both fit (6 inputs)");
        assert_eq!(press(&mut app, &mut deck, KeyCode::Char('k')), [Command::SetLink { track: 2, on: false }]);
    }

    #[test]
    fn a_pair_takes_the_computers_sound_whole_or_not_at_all() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::Command;
        // Two device inputs, then the computer's left and right.
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 4,
            latency_frames: 0,
            computer_input: Some(2),
        };
        let mut deck = Deck::new(48_000);
        deck.handle(&Command::SetLink { track: 0, on: true });
        let mut app = App::new();
        app.computer_input = info.computer_input;
        let mut press = |code: KeyCode| {
            let snap = deck.snapshot(false, [false; NUM_TRACKS]);
            for c in app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &snap, &info) {
                deck.handle(&c);
            }
            deck.tracks[0].input
        };
        press(KeyCode::Char('1'));
        assert_eq!(press(KeyCode::Char('i')), 2, "in 1+2 → the computer, not in 2 + comp L");
        assert_eq!(press(KeyCode::Char('i')), 0, "and round");
        assert_eq!(press(KeyCode::Char('I')), 2, "back the other way");
        assert_eq!(input_label(Some(2), 2, true), "computer");
        assert_eq!(input_label(Some(2), 3, false), "comp R");
        assert_eq!(input_label(Some(2), 1, false), "in 2");
        assert_eq!(input_label(None, 0, true), "in 1+2");
    }

    #[test]
    fn the_monitor_mode_sits_under_the_inputs_and_o_says_what_comes_next() {
        use tape_core::{Command, MonitorMode};
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut app = App::new();
        // o is in the transport's keys, with recording.
        app.focus = Focus::Transport;
        let mut deck = Deck::new(48_000);
        // A stereo pair makes the strips narrower; the MON line still fits.
        deck.handle(&Command::SetLink { track: 4, on: true });
        for (mode, state, next) in [(MonitorMode::Off, "OFF", "monitor on"), (MonitorMode::On, "ON", "monitor off")] {
            deck.handle(&Command::SetMonitor(mode));
            let snap = deck.snapshot(false, [false; NUM_TRACKS]);
            let mut term = Terminal::new(TestBackend::new(100, 44)).unwrap();
            term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
            let buf = term.backend().buffer();
            let lines: Vec<String> =
                (0..44).map(|y| (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect();
            if std::env::var_os("SHOW_MON").is_some() {
                eprintln!("{}", lines[18..].join("\n"));
            }
            let at = |text: &str| lines.iter().position(|l| l.contains(text)).unwrap_or_else(|| panic!("{text}"));
            let mon = at(&format!("MON  {state} "));
            assert_eq!(mon, at("no track armed") + 1, "right under the input meters");
            assert!(lines[mon].contains("armed tracks' inputs"));
            assert!(lines[mon].contains("(some delay)") || lines[mon].contains("on your interface"), "fits");
            assert!(lines.iter().any(|l| l.contains(&format!("o       {next}"))), "{next}");
            assert!(!lines[1].contains("MON"), "not in the header any more");
        }
    }

    #[test]
    fn brackets_set_the_input_volume_on_the_device_next_to_its_meter() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::Command;
        use tape_engine::InputVolume;
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "MacBook Pro Microphone".into(),
            output_name: "x".into(),
            input_channels: 1,
            latency_frames: 0,
            computer_input: None,
        };
        let mut deck = Deck::new(48_000);
        deck.handle(&Command::SetArm { track: 0, armed: true });
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        app.selected = 0;
        let screen = |app: &App| {
            let mut term = Terminal::new(TestBackend::new(100, 44)).unwrap();
            term.draw(|f| draw(f, app, &snap, &info, None)).unwrap();
            let buf = term.backend().buffer();
            (0..44).map(|y| (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>()
        };
        let press =
            |app: &mut App, c| app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), &snap, &info);

        // Not read yet (or no track armed on it): nothing to turn.
        press(&mut app, ']');
        assert_eq!(app.input_volume_request, None);
        assert!(matches!(app.status_text(), Some(Notice::Info(t)) if t.contains("Arm a track")));

        // The Mac's mic: shown on the armed track's input line, a dB a step.
        let mic = InputVolume { db: 3.0, min_db: -12.0, max_db: 12.0, all_inputs: true };
        assert_eq!(mic.step(), 1.0);
        assert_eq!(InputVolume { min_db: 0.0, max_db: 60.0, ..mic }.step(), 2.5);
        assert_eq!(InputVolume { min_db: 0.0, max_db: 3.0, ..mic }.step(), 0.5);
        app.input_volumes.insert(0, Some(mic));
        let lines = screen(&app);
        let line = lines.iter().find(|l| l.contains("in 1 → 1")).expect("input line");
        assert!(line.contains("device +3.0 dB [ ]"), "{line}");
        press(&mut app, '[');
        assert_eq!(app.input_volume_request.take(), Some((0, 2.0)));
        app.input_volumes.insert(0, Some(InputVolume { db: 12.0, ..mic }));
        press(&mut app, ']');
        assert_eq!(app.input_volume_request.take(), Some((0, 12.0)), "never past the end");

        // An interface with a gain knob: say so.
        app.input_volumes.insert(0, None);
        assert!(screen(&app).iter().any(|l| l.contains("in 1 → 1") && l.contains("level on the device")));
        press(&mut app, '[');
        assert_eq!(app.input_volume_request, None);
        assert!(matches!(app.status_text(), Some(Notice::Info(t)) if t.contains("gain knob")));
    }

    #[test]
    fn audio_trouble_stays_on_screen_in_full() {
        let info = EngineInfo {
            project_name: "x".into(),
            project_dir: "x".into(),
            sample_rate: 48_000,
            buffer_frames: 256,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 1,
            latency_frames: 0,
            computer_input: None,
        };
        let snap = Deck::new(48_000).snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        app.audio_trouble = Some(
            "\"MOTU UltraLite mk3 Hybrid\" disconnected; the take is saved up to there. \
             The song goes on when it's back, or choose another in settings `,`"
                .into(),
        );
        // A later message doesn't hide it.
        app.info("Saved take 3");
        let mut term = Terminal::new(TestBackend::new(100, 44)).unwrap();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let buf = term.backend().buffer();
        let screen: String = (40..44).flat_map(|y| (0..100).map(move |x| buf[(x, y)].symbol().to_string())).collect();
        assert!(screen.contains("! \"MOTU UltraLite mk3 Hybrid\" disconnected"), "{screen}");
        assert!(screen.contains("settings ,"), "{screen}");
    }

    #[test]
    fn the_buffer_setting_steps_through_sizes_and_waits_for_stop() {
        use crate::app::{BUFFER_SIZES, SettingsRow, step_buffer};
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::Command;
        assert_eq!(step_buffer(128, false), 64);
        assert_eq!(step_buffer(128, true), 256);
        assert_eq!(step_buffer(16, false), 16, "the smallest stays");
        assert_eq!(step_buffer(1024, true), 1024, "the largest stays");
        assert_eq!(step_buffer(15, true), 16, "a size the device rounded to");
        assert_eq!(step_buffer(100, false), 64);
        assert!(BUFFER_SIZES.windows(2).all(|w| w[0] < w[1]));

        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 640,
            computer_input: None,
        };
        let mut deck = Deck::new(48_000);
        let mut app = App::new();
        app.settings = SettingsRow::ALL.iter().position(|r| *r == SettingsRow::Buffer);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut term = Terminal::new(TestBackend::new(100, 40)).unwrap();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Audio buffer") && text.contains("128 samples"));
        assert!(text.contains("13.3 ms round trip"), "the help line, for the chosen row");

        assert!(app.handle_key(key(KeyCode::Left), &snap, &info).is_empty());
        assert_eq!(
            app.audio_change.take(),
            Some(crate::app::AudioChange::Buffer(64)),
            "stopped: the song reopens with it"
        );
        deck.handle(&Command::Play);
        let playing = deck.snapshot(true, [false; NUM_TRACKS]);
        app.handle_key(key(KeyCode::Left), &playing, &info);
        assert_eq!(app.audio_change, None, "not while the tape moves");
    }

    #[test]
    fn input_and_output_devices_are_chosen_in_settings() {
        use crate::app::{AudioChange, Device, SettingsRow, step_device};
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dev = |uid: &str, name: &str| Device { uid: uid.into(), name: name.into() };
        let inputs = vec![dev("mic", "MacBook Pro Microphone"), dev("bose", "Bose QC Headphones")];
        // macOS's default first, then each device; no wrapping round.
        assert_eq!(step_device(&inputs, None, "x", true), Some("mic".into()));
        assert_eq!(step_device(&inputs, None, "x", false), None);
        assert_eq!(step_device(&inputs, Some("mic"), "x", true), Some("bose".into()));
        assert_eq!(step_device(&inputs, Some("bose"), "x", true), Some("bose".into()));
        assert_eq!(step_device(&inputs, Some("mic"), "x", false), None);
        // A name typed after --input counts, and so does part of one (by what it opened).
        assert_eq!(step_device(&inputs, Some("bose qc headphones"), "x", false), Some("mic".into()));
        assert_eq!(step_device(&inputs, Some("2"), "Bose QC Headphones", false), Some("mic".into()));

        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "MacBook Pro Microphone".into(),
            output_name: "Bose QC Headphones".into(),
            input_channels: 1,
            latency_frames: 640,
            computer_input: None,
        };
        let mut app = App::new();
        app.inputs = inputs.clone();
        app.outputs = vec![dev("spk", "MacBook Pro Speakers"), dev("bose", "Bose QC Headphones")];
        app.output_choice = Some("bose".into());
        app.settings = SettingsRow::ALL.iter().position(|r| *r == SettingsRow::Input);
        let snap = Deck::new(48_000).snapshot(false, [false; NUM_TRACKS]);
        let mut term = Terminal::new(TestBackend::new(100, 44)).unwrap();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Input") && text.contains("macOS default"));
        assert!(text.contains("Bose QC Headphones"), "the chosen output by name");
        assert!(text.contains(r#"Follows macOS: now "MacBook Pro Microphone""#));

        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_key(key(KeyCode::Right), &snap, &info);
        assert_eq!(app.audio_change.take(), Some(AudioChange::Input(Some("mic".into()))));
        app.handle_key(key(KeyCode::Down), &snap, &info);
        app.handle_key(key(KeyCode::Left), &snap, &info);
        assert_eq!(app.audio_change.take(), Some(AudioChange::Output(Some("spk".into()))));
        app.handle_key(key(KeyCode::Right), &snap, &info);
        assert_eq!(app.audio_change, None, "already the last one");
    }

    #[test]
    fn keys_in_hints_are_bold_and_their_marks_never_show() {
        use crate::app::{Prefix, SettingsRow};
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 640,
            computer_input: None,
        };
        let snap = Deck::new(48_000).snapshot(false, [false; NUM_TRACKS]);
        // (what is open, a key to find bold, the text after it)
        let mut cases: Vec<(App, &str, &str)> = Vec::new();
        let mut app = App::new();
        app.back_to_songs = false;
        cases.push((app, "?      ", " all keys"));
        let mut app = App::new();
        app.prefix = Some(Prefix::Export);
        cases.push((app, "w      ", " WAV only"));
        let mut app = App::new();
        app.help = true;
        cases.push((app, "Home", ")"));
        let mut app = App::new();
        app.settings = SettingsRow::ALL.iter().position(|r| *r == SettingsRow::Buffer);
        cases.push((app, "esc", " close"));
        let mut app = App::new();
        app.info("Arm a track first: select it with `1–8` and press `a`");
        cases.push((app, "1–8", " and press"));
        for (app, key, after) in cases {
            let mut term = Terminal::new(TestBackend::new(100, 44)).unwrap();
            term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
            let buf = term.backend().buffer();
            let rows: Vec<String> =
                (0..44).map(|y| (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect();
            assert!(!rows.iter().any(|r| r.contains('`')), "a mark shows:\n{}", rows.join("\n"));
            let wanted = format!("{key}{after}");
            let (y, row) = rows.iter().enumerate().find(|(_, r)| r.contains(&wanted)).expect(&wanted);
            let x = row[..row.find(&wanted).unwrap()].chars().count() as u16;
            assert!(buf[(x, y as u16)].modifier.contains(Modifier::BOLD), "{key} is bold");
            let x_after = x + key.chars().count() as u16 + 1;
            assert!(!buf[(x_after, y as u16)].modifier.contains(Modifier::BOLD), "{after} is not");
        }
        // Under the transport keys: "space" under PLAY.
        let mut term = Terminal::new(TestBackend::new(100, 44)).unwrap();
        let app = App::new();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let buf = term.backend().buffer();
        let y =
            (0..44).find(|&y| (0..100).map(|x| buf[(x, y)].symbol()).collect::<String>().contains("space")).unwrap();
        let row: String = (0..100).map(|x| buf[(x, y)].symbol()).collect();
        let x = row[..row.rfind("space").unwrap()].chars().count() as u16;
        assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn a_stereo_pair_is_one_strip_with_two_meters() {
        let mut deck = Deck::new(48_000);
        deck.handle(&tape_core::Command::SetLink { track: 0, on: true });
        deck.handle(&tape_core::Command::SetMute { track: 0, on: true });
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut app = App::new();
        app.names[0] = "Keys".into();
        app.focus = Focus::Mixer;
        let mut term = Terminal::new(TestBackend::new(80, 40)).unwrap();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let buf = term.backend().buffer();
        let lines: Vec<String> = (0..40).map(|y| (0..80).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect();
        if std::env::var_os("SHOW_MIXER").is_some() {
            eprintln!("{}", lines.join("\n"));
        }
        let numbers = lines.iter().find(|l| l.contains("MASTER")).unwrap();
        assert!(numbers.contains("1 + 2"), "{numbers}");
        assert!(lines.iter().any(|l| l.contains("in 1+2")));
        // Every mixer row is as wide as the box.
        let width = |l: &String| l.chars().count();
        let rows: Vec<&String> = lines.iter().filter(|l| l.starts_with('│') && l.contains('│')).collect();
        assert!(rows.iter().all(|l| width(l) == 80));
        // The fader line and the pan handle sit under the "+", and the strip is
        // as wide as a mono one, with two meters.
        let col = |line: &str, c: char| line.chars().position(|x| x == c).unwrap();
        let fader = lines.iter().find(|l| l.contains("-∞")).unwrap();
        let pan = lines.iter().find(|l| l.contains("PAN")).unwrap();
        let numbers_col = numbers.chars().position(|c| c == '+').unwrap();
        assert_eq!(col(numbers, '3') - numbers_col, COL_W + 1, "a mono strip and one more column");
        assert!(fader.contains("│   ╎╎   │   ╎"), "the R meter after the L meter: {fader}");
        assert_eq!(col(&fader.replacen('│', " ", 1), '│'), numbers_col, "fader line under 1 + 2");
        assert_eq!(col(pan, '┃'), numbers_col, "a centered pan's handle under it too");
    }

    #[test]
    fn the_pan_handle_is_lit_like_the_selected_track() {
        let handle = |selected, focused| {
            pan_bar(0.0, selected, focused).into_iter().find(|s| s.content == "┃").expect("a handle").style
        };
        assert_eq!(handle(true, true), Style::new().fg(highlight()).add_modifier(Modifier::BOLD));
        assert_eq!(handle(true, false), Style::new().add_modifier(Modifier::BOLD));
        assert_eq!(handle(false, true), Style::new().add_modifier(Modifier::BOLD));
    }

    #[test]
    fn the_passed_marker_time_is_bright_even_in_a_dim_border() {
        let mut deck = Deck::new(48_000);
        deck.position = 48_000 * 2;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut app = App::new();
        app.focus = Focus::Mixer;
        app.song = crate::app::SongView { length: 48_000 * 222, start: Some(48_000 * 2), end: None };
        let mut term = Terminal::new(TestBackend::new(100, 40)).unwrap();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let buf = term.backend().buffer();
        let y = (0..10).find(|&y| (0..100).any(|x| buf[(x, y)].symbol() == "╭")).unwrap();
        let x = (0..100).find(|&x| buf[(x, y)].symbol() == "L").unwrap() + 2;
        assert_eq!(buf[(x, y)].symbol(), "0", "the time of L");
        assert_eq!(buf[(x, y)].fg, accent());
        assert!(buf[(x, y)].modifier.contains(Modifier::BOLD) && !buf[(x, y)].modifier.contains(Modifier::DIM));
    }

    #[test]
    fn locate_points_sit_in_the_counter_box() {
        let mut deck = Deck::new(48_000);
        deck.locates[0] = Some(48_000 * 20);
        deck.position = 48_000 * 25;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let app = App::new();
        for height in [40, 24] {
            let mut term = Terminal::new(TestBackend::new(100, height)).unwrap();
            term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
            let buf = term.backend().buffer();
            let lines: Vec<String> =
                (0..height).map(|y| (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect();
            let loc = lines.iter().position(|l| l.contains("LOC")).expect("a LOC line");
            assert!(lines[loc].contains(" 1  00:20:000") && lines[loc].contains(" 2  --:--:---"));
            assert!(lines[loc + 1].contains("╰──"), "last line inside the counter box (height {height})");
            assert_eq!(lines.iter().filter(|l| l.contains("LOC")).count(), 1, "not in the mixer too");
        }
    }

    #[test]
    fn only_the_last_passed_marker_lights_up() {
        use Marker::*;
        let mut deck = Deck::new(48_000);
        deck.locates[0] = Some(48_000 * 20);
        deck.locates[1] = Some(48_000 * 5);
        deck.locates[3] = Some(48_000 * 40);
        deck.position = 48_000 * 25;
        let mut snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let (l, r) = (48_000 * 3, 48_000 * 30);
        assert_eq!(passed_marker(&snap, l, r), Some(Locate(0)), "20 s, not 5 s: the closest behind");
        snap.position = 48_000 * 20;
        assert_eq!(passed_marker(&snap, l, r), Some(Locate(0)), "exactly at a point counts");
        snap.position = 48_000 * 4;
        assert_eq!(passed_marker(&snap, l, r), Some(L), "past L, before every locate point");
        snap.position = 48_000;
        assert_eq!(passed_marker(&snap, l, r), None, "before everything");
        snap.position = 48_000 * 35;
        assert_eq!(passed_marker(&snap, l, r), Some(R), "R, not locate point 1 before it");
        snap.position = 48_000 * 50;
        assert_eq!(passed_marker(&snap, l, r), Some(Locate(3)));
        assert_eq!(passed_marker(&snap, l, 48_000 * 40), Some(R), "R wins a tie");
    }

    #[test]
    fn track_info_shows_where_there_is_audio() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut deck = Deck::new(48_000);
        deck.locates[0] = Some(0);
        deck.locates[2] = Some(48_000 * 40);
        deck.position = 48_000 * 15;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        app.names[1] = "Bass".into();
        app.audio[1] = (vec![(48_000 * 10, 48_000 * 20), (48_000 * 40, 48_000 * 50)], 3);
        app.song = crate::app::SongView { length: 48_000 * 50, start: None, end: None };
        let press = |app: &mut App, code| app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &snap, &info);
        let screen = |app: &App| {
            let mut term = Terminal::new(TestBackend::new(90, 44)).unwrap();
            term.draw(|f| draw(f, app, &snap, &info, None)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..44).map(|y| (0..90).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>()
        };

        press(&mut app, KeyCode::Enter);
        assert!(app.track_info);
        let s = screen(&app);
        assert!(s.iter().any(|l| l.contains("TRACK 1")), "{}", s.join("\n"));
        assert!(s.iter().any(|l| l.contains("Empty: free to record on.")));
        assert!(s.iter().any(|l| l.contains("free.")), "the counter is on free tape");
        let marks = s.iter().find(|l| l.contains('▲')).unwrap();
        assert!(marks.contains('3') && !marks.contains('2'), "locate points are marked: {marks}");
        assert!(s.iter().any(|l| l.contains("locate 1 00:00:000  ·  3 00:40:000")));

        press(&mut app, KeyCode::Down);
        assert_eq!(app.selected, 1, "↓ goes to the next track");
        let s = screen(&app);
        let lane = s.iter().find(|l| l.contains(" 2 Bass")).unwrap();
        assert!(lane.contains('█') && lane.contains('·'), "{lane}");
        assert!(s.iter().any(|l| l.contains("Audio in 2 parts from 3 takes")));
        assert!(s.iter().any(|l| l.contains("00:10:000 – 00:20:000")));
        assert!(s.iter().any(|l| l.contains("audio. Recording here replaces it")), "{}", s.join("\n"));

        // Other keys do nothing with it open; esc closes it.
        assert!(press(&mut app, KeyCode::Char(' ')).is_empty());
        assert!(app.track_info);
        press(&mut app, KeyCode::Esc);
        assert!(!app.track_info);
    }

    #[test]
    fn an_untitled_song_is_named_in_a_dialog() {
        use crate::app::NameSong;
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let root = std::env::temp_dir().join(format!("tape-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Taken")).unwrap();
        let info = EngineInfo {
            project_name: "Untitled".into(),
            project_dir: root.join("Untitled"),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let deck = Deck::new(48_000);
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        app.song_name = Some(NameSong::default());
        let press = |app: &mut App, c| app.handle_key(KeyEvent::new(c, KeyModifiers::NONE), &snap, &info);

        let mut term = Terminal::new(TestBackend::new(100, 40)).unwrap();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("NAME THE SONG") && text.contains("esc   keep Untitled"));

        // Keys type the name: r and space don't record or play.
        for c in "Taken".chars() {
            assert!(press(&mut app, KeyCode::Char(c)).is_empty());
        }
        press(&mut app, KeyCode::Enter);
        assert!(app.song_name.as_ref().unwrap().error.as_ref().unwrap().contains("already"), "a song has it");
        assert_eq!(app.song_renamed, None);
        for _ in 0..5 {
            press(&mut app, KeyCode::Backspace);
        }
        for c in "Sun rise".chars() {
            assert!(press(&mut app, KeyCode::Char(c)).is_empty());
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!((app.song_name.clone(), app.song_renamed.clone()), (None, Some(root.join("Sun rise"))));

        // Esc keeps the name.
        app.song_renamed = None;
        app.song_name = Some(NameSong::default());
        press(&mut app, KeyCode::Esc);
        assert_eq!((app.song_name.clone(), app.song_renamed.clone()), (None, None));

        // N renames a song, starting from its name; the same name changes nothing.
        let shift =
            |app: &mut App, c| app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT), &snap, &info);
        shift(&mut app, 'N');
        assert_eq!(app.song_name.as_ref().map(|d| (d.input.as_str(), d.renaming)), Some(("Untitled", true)));
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("RENAME THE SONG") && text.contains("enter rename"));
        press(&mut app, KeyCode::Enter);
        assert_eq!((app.song_name.clone(), app.song_renamed.clone()), (None, None));
        shift(&mut app, 'N');
        press(&mut app, KeyCode::Char('2'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.song_renamed.take(), Some(root.join("Untitled2")));

        // album/song puts it in an album; tab completes one that is there.
        app.albums = vec!["revolver".into()];
        app.song_name = Some(NameSong::default());
        for c in "rev".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Tab);
        for c in "taxman".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.song_renamed.take(), Some(root.join("revolver/taxman")));

        // A song in an album says so, and its new name starts in there.
        let inside = EngineInfo { project_dir: root.join("revolver/Untitled"), ..info.clone() };
        app.song_root = Some(root.clone());
        app.ask_song_name(&inside);
        assert_eq!(app.song_name.as_ref().unwrap().input, "revolver/");
        app.song_name = None;
        term.draw(|f| draw(f, &app, &snap, &inside, None)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("revolver/Untitled"));

        // Not while the tape moves: the song closes and opens again to rename.
        app.song_renamed = None;
        let mut moving = Deck::new(48_000);
        moving.handle(&tape_core::Command::Play);
        let snap = moving.snapshot(false, [false; NUM_TRACKS]);
        app.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT), &snap, &info);
        assert!(app.song_name.is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn e_s_shares_a_link_with_its_password() {
        use crate::app::ShareView;
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::{Command, ExportKind};
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let deck = Deck::new(48_000);
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        let press = |app: &mut App, c| app.handle_key(KeyEvent::new(c, KeyModifiers::NONE), &snap, &info);

        // Without a server: a hint, no export.
        press(&mut app, KeyCode::Char('e'));
        assert!(press(&mut app, KeyCode::Char('s')).is_empty());
        assert!(matches!(app.status_text(), Some(Notice::Info(t)) if t.contains("--share-server")));
        assert_eq!(app.share, None);

        // First the password: the last one used, ready to keep or change.
        app.share_server = Some("https://tape-share.example".into());
        app.share_password = "garage".into();
        press(&mut app, KeyCode::Char('e'));
        assert!(press(&mut app, KeyCode::Char('s')).is_empty(), "nothing mixed before the password");
        assert_eq!(
            app.share,
            Some(ShareView::Password { input: "garage".into(), error: None, shared: false, visible: false })
        );
        for _ in 0..3 {
            press(&mut app, KeyCode::Backspace);
        }
        assert!(press(&mut app, KeyCode::Enter).is_empty(), "too short");
        assert!(matches!(&app.share, Some(ShareView::Password { error: Some(_), .. })));
        for c in "ling band".chars() {
            press(&mut app, KeyCode::Char(c)); // typing, not commands: s, l, n...
        }
        let mut term = Terminal::new(TestBackend::new(100, 50)).unwrap();
        // Dots, until tab shows it.
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let text = format!("{:?}", term.backend().buffer());
        assert!(
            !text.contains("garling band") && text.contains("> ••••••••••••▏") && text.contains("tab    show password")
        );
        press(&mut app, KeyCode::Tab);
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let text = format!("{:?}", term.backend().buffer());
        assert!(text.contains("> garling band▏") && text.contains("tab    hide password"));
        assert_eq!(press(&mut app, KeyCode::Enter), [Command::Export(ExportKind::Share)]);
        assert_eq!(app.share, Some(ShareView::Mixing));
        assert_eq!(app.share_password, "garling band");

        let link = "https://tape-share.example/s/AAAAAAAAAAAAAAAAAAAAAA";
        let band = "https://tape-share.example/b/BBBBBBBBBBBBBBBBBBBBBB";
        app.share = Some(ShareView::Done {
            link: link.into(),
            band: Some(band.into()),
            password: "k7fp-q2mx-9tha".into(),
            copied: Some(Copied::Band),
            mix: Some("as shared".into()),
            state: Shared::UpToDate,
            visible: false,
        });
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let text = format!("{:?}", term.backend().buffer());
        assert!(
            !text.contains("k7fp") && text.contains("password  •••••••••••••• ") && text.contains("tab show password")
        );
        press(&mut app, KeyCode::Tab);
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let buf = term.backend().buffer().clone();
        let text: String = (0..50)
            .flat_map(|y| (0..100).map(move |x| (x, y)))
            .map(|(x, y)| buf[(x, y)].symbol().to_string())
            .collect();
        for want in [
            "SHARE",
            "● up to date",
            band,
            "password  k7fp-q2mx-9tha",
            "(band page copied)",
            "This song only:",
            link,
            "Nothing has changed since",
            "tab hide password",
            "p   change password",
            "c copy song link",
            "d delete share",
            "▀",
        ] {
            assert!(text.contains(want), "{want}");
        }

        // A short window has no room for the QR code, but for the keys.
        let mut short = Terminal::new(TestBackend::new(100, 24)).unwrap();
        short.draw(|f| draw_share(f, app.share.as_ref().unwrap(), None, None)).unwrap();
        let text = format!("{:?}", short.backend().buffer());
        assert!(!text.contains("▀") && text.contains("taller window") && text.contains("esc close"), "{text}");

        // Up to date, s has nothing to do; once the song has changed it shares
        // the new mix with the same password.
        assert!(press(&mut app, KeyCode::Char('s')).is_empty());
        app.share.as_mut().unwrap().compare("as shared");
        assert!(matches!(app.share, Some(ShareView::Done { state: Shared::UpToDate, .. })));
        let done = app.share.clone();
        app.share.as_mut().unwrap().compare("louder");
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let text = format!("{:?}", term.backend().buffer());
        assert!(
            text.contains("The song has changed since this mix")
                && text.contains("s share new mix")
                && text.contains("● shared")
        );
        assert_eq!(press(&mut app, KeyCode::Char('s')), [Command::Export(ExportKind::Share)]);
        assert_eq!((&app.share, app.share_password.as_str()), (&Some(ShareView::Mixing), "k7fp-q2mx-9tha"));
        // p asks for another password, filled in with this one.
        app.share = done.clone();
        press(&mut app, KeyCode::Char('p'));
        assert!(
            matches!(&app.share, Some(ShareView::Password { input, shared: true, .. }) if input == "k7fp-q2mx-9tha")
        );
        app.share = done;

        // After a failure s tries again.
        let shared = app.share.replace(ShareView::Failed("no net".into()));
        assert!(press(&mut app, KeyCode::Char('s')).is_empty());
        assert!(matches!(app.share, Some(ShareView::Password { .. })));
        app.share = shared;

        // d asks before deleting it from the share server; any other key keeps it.
        let done = app.share.clone();
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(app.share, Some(ShareView::ConfirmDelete));
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        assert!(format!("{:?}", term.backend().buffer()).contains("Delete this song from the share server?"));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.share, None);
        assert!(!app.unshare_request, "kept");
        app.share = done;
        press(&mut app, KeyCode::Char('d'));
        assert!(press(&mut app, KeyCode::Char('y')).is_empty());
        assert_eq!(app.share, Some(ShareView::Deleting));
        assert!(app.unshare_request, "the main loop deletes it");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.share, None);
    }

    #[test]
    fn phone_panel_shows_a_qr_code_and_the_network_choice() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let deck = Deck::new(48_000);
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        let press = |app: &mut App, code| app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &snap, &info);
        let screen = |app: &App| {
            let mut term = Terminal::new(TestBackend::new(100, 50)).unwrap();
            term.draw(|f| draw(f, app, &snap, &info, None)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..50)
                .map(|y| (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        };

        press(&mut app, KeyCode::Char('w'));
        assert!(app.phone_panel);
        assert_eq!(app.phone_request, None, "opening the panel starts nothing");
        let text = screen(&app);
        assert!(text.contains("phone remote is off") && !text.contains("PHONE\n"));
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.phone_request.take(), Some(true));
        app.phone.on = true;
        let url = "http://192.168.10.215:7474/?k=0123456789abcdef01234567";
        app.phone.url = Some(url.into());
        let text = screen(&app);
        println!("{text}");
        assert!(text.contains("PHONE REMOTE") && text.contains(url) && text.contains("n make Wi-Fi network"));
        // The QR code: square, with a light quiet zone all round.
        let qr = qr_lines(url);
        let w = qr[0].width();
        assert!(w >= 25 && qr.len() == w.div_ceil(2), "{w} × {}", qr.len());
        let light = Style::new().fg(Color::White).bg(Color::White);
        assert!(qr[0].spans.iter().all(|s| s.style == light), "quiet zone on top");

        assert!(text.contains("TAPE light · PHONE"), "the info line says the remote is on");
        // n asks for the Mac's own network; with it on, n asks to stop it.
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.own_network_request.take(), Some(true));
        assert_eq!(app.phone_request, None, "already on");
        app.phone = crate::app::PhoneView { on: true, own_network: Some("Tejp".into()), ..Default::default() };
        let text = screen(&app);
        assert!(text.contains("“Tejp” is on") && text.contains("Waiting for the Mac's address"));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.own_network_request.take(), Some(false));
        // From off, n turns the remote on too; s turns it off.
        app.phone = Default::default();
        press(&mut app, KeyCode::Char('n'));
        assert_eq!((app.phone_request.take(), app.own_network_request.take()), (Some(true), Some(true)));
        app.phone.on = true;
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.phone_request.take(), Some(false));
        // w closes it.
        press(&mut app, KeyCode::Char('w'));
        assert!(!app.phone_panel);
    }

    #[test]
    fn the_song_gets_no_keys_while_a_panel_is_open() {
        use crate::app::{Focus, SettingsRow};
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut deck = Deck::new(48_000);
        deck.position = 48_000 * 15;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        type Open = fn(&mut App);
        let panels: [(&str, Open); 8] = [
            ("settings", |a| a.settings = SettingsRow::ALL.iter().position(|r| *r == SettingsRow::Input)),
            ("track info", |a| a.track_info = true),
            ("phone", |a| a.phone_panel = true),
            ("mixing", |a| a.share = Some(ShareView::Mixing)),
            ("failed", |a| a.share = Some(ShareView::Failed("no net".into()))),
            ("keys", |a| a.help = true),
            ("track name", |a| a.naming = Some(String::new())),
            ("song name", |a| a.song_name = Some(Default::default())),
        ];
        let mut keys: Vec<KeyCode> = " .*0+-<>[]?,123456789".chars().map(KeyCode::Char).collect();
        keys.extend(('a'..='z').chain('A'..='Z').map(KeyCode::Char));
        keys.extend([KeyCode::Left, KeyCode::Right, KeyCode::Up, KeyCode::Down, KeyCode::Home]);
        for (name, open) in panels {
            for &code in &keys {
                for mods in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
                    let mut app = App::new();
                    app.focus = Focus::Counter;
                    open(&mut app);
                    let cmds = app.handle_key(KeyEvent::new(code, mods), &snap, &info);
                    assert!(cmds.is_empty(), "{name}, {code:?}: {cmds:?}");
                    assert!(!app.quit && app.focus == Focus::Counter, "{name}, {code:?}");
                }
            }
        }
    }

    #[test]
    fn settings_page_changes_prefs_and_song_settings() {
        use crate::prefs::{Pref, ThemeColor};
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::{Command, MonitorMode, TapeMode};
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let deck = Deck::new(48_000);
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        let press = |app: &mut App, code| app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &snap, &info);

        press(&mut app, KeyCode::Char(','));
        assert_eq!(app.settings, Some(0));
        let mut term = Terminal::new(TestBackend::new(100, 40)).unwrap();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        let buf = term.backend().buffer().clone();
        let text: String = (0..40)
            .flat_map(|y| (0..100).map(move |x| (x, y)))
            .map(|(x, y)| buf[(x, y)].symbol().to_string())
            .collect();
        for want in ["SETTINGS", "PREFERENCES · all songs", "Highlight color", "Scrub speed", "THIS SONG", "light"] {
            assert!(text.contains(want), "{want}");
        }

        // A preference: changed in the app, flagged for the main loop to save.
        press(&mut app, KeyCode::Right);
        assert_eq!(app.prefs.highlight, ThemeColor::Cyan);
        assert!(app.prefs_changed);
        // ↑ wraps to the last row (monitor), then the tape row above it.
        press(&mut app, KeyCode::Up);
        assert_eq!(press(&mut app, KeyCode::Left), [Command::SetMonitor(MonitorMode::On)]);
        press(&mut app, KeyCode::Up);
        assert_eq!(press(&mut app, KeyCode::Right), [Command::SetTape(TapeMode::Hot)]);
        assert_eq!(press(&mut app, KeyCode::Left), [Command::SetTape(TapeMode::Off)]);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.settings, None);
        let _ = Pref::Wind;

        // The header shows the song's tape setting.
        let mut term = Terminal::new(TestBackend::new(100, 40)).unwrap();
        term.draw(|f| draw(f, &App::new(), &snap, &info, None)).unwrap();
        let buf = term.backend().buffer().clone();
        let header: String = (0..100).map(|x| buf[(x, 1)].symbol().to_string()).collect();
        assert!(header.contains("TAPE light"), "{header}");

        // Long device names on a narrow window: shortened, the end still there.
        let long = EngineInfo {
            input_name: "MacBook Pro Microphone".into(),
            output_name: "Bose QC Headphones".into(),
            ..info.clone()
        };
        let mut app = App::new();
        app.phone.on = true;
        let full = info_text(&app, &snap, &long, 200);
        assert!(full.contains("24-bit · MacBook Pro Microphone → Bose QC Headphones · buf"), "{full}");
        for width in [100, 80, 70, 60, 50, 40] {
            let text = info_text(&app, &snap, &long, width);
            assert!(text.chars().count() <= width, "{width}: {text}");
            assert!(text.ends_with("TAPE light · PHONE"), "{width}: {text}");
        }
        assert!(info_text(&app, &snap, &long, 80).contains("→"), "devices stay when there's room");
    }

    #[test]
    fn shift_arrows_change_the_value_under_them() {
        use crate::app::Focus;
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::Command;
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut deck = Deck::new(48_000);
        deck.tracks[2].volume_db = -3.0;
        deck.tracks[2].pan = 0.2;
        deck.locates[1] = Some(48_000 * 30);
        deck.position = 48_000 * 20;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        let mut app = App::new();
        app.song = crate::app::SongView { length: 48_000 * 60, start: Some(48_000 * 10), end: None };
        let key = |app: &mut App, code, mods| app.handle_key(KeyEvent::new(code, mods), &snap, &info);
        let (shift, none) = (KeyModifiers::SHIFT, KeyModifiers::NONE);

        // Mixer: ⇧↑ ⇧↓ level, ⇧← ⇧→ pan; plain arrows still move around.
        app.focus = Focus::Mixer;
        app.selected = 2;
        assert_eq!(key(&mut app, KeyCode::Up, shift), [Command::SetVolume { track: 2, db: -2.0 }]);
        assert_eq!(key(&mut app, KeyCode::Down, shift), [Command::SetVolume { track: 2, db: -4.0 }]);
        assert_eq!(key(&mut app, KeyCode::Left, shift), [Command::SetPan { track: 2, pan: 0.1 }]);
        assert_eq!(key(&mut app, KeyCode::Right, shift), [Command::SetPan { track: 2, pan: 0.3 }]);
        assert_eq!(app.selected, 2, "shift doesn't change the track");
        // With option too (terminals say alt or meta): finely.
        for option in [KeyModifiers::ALT, KeyModifiers::META, KeyModifiers::SUPER] {
            let fine = shift | option;
            assert_eq!(key(&mut app, KeyCode::Up, fine), [Command::SetVolume { track: 2, db: -2.9 }]);
            assert_eq!(key(&mut app, KeyCode::Down, fine), [Command::SetVolume { track: 2, db: -3.1 }]);
            assert_eq!(key(&mut app, KeyCode::Left, fine), [Command::SetPan { track: 2, pan: 0.19 }]);
            assert_eq!(key(&mut app, KeyCode::Right, fine), [Command::SetPan { track: 2, pan: 0.21 }]);
        }
        // PgUp / PgDn and c no longer touch level or pan.
        assert!(key(&mut app, KeyCode::PageUp, none).is_empty());
        assert!(key(&mut app, KeyCode::Char('c'), none).is_empty());

        // Counter: ← → nudge half a second, ⇧← ⇧→ previous / next marker.
        app.focus = Focus::Counter;
        assert_eq!(key(&mut app, KeyCode::Left, none), [Command::Nudge(-24_000)]);
        assert_eq!(key(&mut app, KeyCode::Right, none), [Command::Nudge(24_000)]);
        assert_eq!(key(&mut app, KeyCode::Left, shift), [Command::Locate(48_000 * 10)], "back to L");
        assert_eq!(key(&mut app, KeyCode::Right, shift), [Command::Locate(48_000 * 30)], "on to locate 2");
        // Elsewhere, shift + arrows change nothing.
        app.focus = Focus::Transport;
        assert!(key(&mut app, KeyCode::Up, shift).is_empty());

        // * records, 0 stops; stopped, 0 goes to zero.
        deck.tracks[0].armed = true;
        let armed = deck.snapshot(false, [false; NUM_TRACKS]);
        let press = |app: &mut App, c, snap: &Snapshot| {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), snap, &info)
        };
        assert_eq!(press(&mut app, '*', &armed), [Command::Record]);
        deck.handle(&Command::Play);
        let playing = deck.snapshot(true, [false; NUM_TRACKS]);
        assert_eq!(press(&mut app, '0', &playing), [Command::Stop]);
        assert_eq!(press(&mut app, '0', &snap), [Command::ReturnToZero]);
    }

    #[test]
    fn marker_steps_go_on_from_where_a_locate_is_heading() {
        use crate::app::Focus;
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use tape_core::Command;
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut deck = Deck::new(48_000);
        deck.locates[0] = Some(48_000 * 40);
        deck.position = 48_000 * 50;
        let mut app = App::new();
        app.song = crate::app::SongView { length: 48_000 * 60, start: Some(48_000 * 10), end: None };
        app.focus = Focus::Counter;
        let back = KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT);
        let mut stops = Vec::new();
        for _ in 0..4 {
            let snap = deck.snapshot(false, [false; NUM_TRACKS]);
            for c in app.handle_key(back, &snap, &info) {
                if let Command::Locate(to) = c {
                    stops.push(to / 48_000);
                }
                deck.handle(&c);
            }
            deck.wind(512); // still winding when the next press comes
        }
        assert_eq!(stops, [40, 10, 0], "locate 1, L, zero, then nothing");
    }

    #[test]
    fn midi_machine_control_works_like_the_keys() {
        use crate::app::RemoteFrom;
        use tape_core::Command;
        use tape_core::mmc::Mmc;
        use tape_core::remote::Remote;
        let mut deck = Deck::new(48_000);
        deck.tracks[0].armed = true;
        deck.locates[1] = Some(96_000);
        let mut app = App::new();
        app.song = crate::app::SongView { length: 900_000, start: Some(2_000), end: None };
        let run = |app: &mut App, deck: &mut Deck, mmc| {
            let snap = deck.snapshot(deck.state.wants_roll(), [false; NUM_TRACKS]);
            let cmds = app.remote(RemoteFrom::Midi, Remote::from_mmc(mmc, 48_000), &snap);
            for c in &cmds {
                deck.handle(c);
            }
            while deck.state.is_winding() {
                deck.wind(512);
            }
            cmds
        };

        deck.position = 48_000;
        assert_eq!(run(&mut app, &mut deck, Mmc::Play), [Command::Play]);
        deck.advance(4800);
        assert_eq!(run(&mut app, &mut deck, Mmc::Pause), [Command::Stop], "pause stops");
        assert_eq!(run(&mut app, &mut deck, Mmc::Stop), [Command::Locate(48_000)], "stop steps back like .");
        assert_eq!(run(&mut app, &mut deck, Mmc::Pause), [Command::Play], "pause again plays");
        assert_eq!(run(&mut app, &mut deck, Mmc::Stop), [Command::Stop], "stop while playing: stops there");

        // Record works by default, and is ignored when turned off in settings.
        assert!(app.prefs.remote_record);
        app.prefs.remote_record = false;
        assert!(run(&mut app, &mut deck, Mmc::RecordStrobe).is_empty());
        app.prefs.remote_record = true;
        assert_eq!(run(&mut app, &mut deck, Mmc::RecordStrobe), [Command::Record]);
        assert_eq!(run(&mut app, &mut deck, Mmc::RecordExit), [Command::Play], "punch out");
        run(&mut app, &mut deck, Mmc::Stop);

        // Locate to a time code, or to locate point 2 (register GP1).
        let t = tape_core::mmc::MmcTime { hours: 0, minutes: 0, seconds: 3, frames: 0, subframes: 0, fps: 25.0 };
        assert_eq!(run(&mut app, &mut deck, Mmc::Locate(t)), [Command::Locate(144_000)]);
        assert_eq!(run(&mut app, &mut deck, Mmc::LocateRegister(1)), [Command::RecallLocate(1)]);
        assert!(run(&mut app, &mut deck, Mmc::LocateRegister(0)).is_empty(), "locate point 1 is empty");

        // Turned off in settings, MIDI does nothing; the phone still works.
        app.prefs.midi_remote = false;
        assert!(run(&mut app, &mut deck, Mmc::Play).is_empty());
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        assert_eq!(app.remote(RemoteFrom::Phone, Remote::SongStart, &snap), [Command::Locate(2_000)]);
        assert_eq!(app.remote(RemoteFrom::Phone, Remote::Zero, &snap), [Command::ReturnToZero]);
        assert!(matches!(app.status_text(), Some(tape_engine::Notice::Info(t)) if t == "Phone: return to zero"));
    }

    #[test]
    fn lit_keys_are_the_same_size_as_unlit_ones() {
        let off = Look::Outline(dim());
        let on = Look::Solid(GREEN);
        for row in 0..3 {
            let width =
                |look| key_row("▶  PLAY", look, 12, row).iter().map(|s| s.content.chars().count()).sum::<usize>();
            assert_eq!(width(off), width(on), "row {row}");
        }
    }

    #[test]
    fn colors_come_from_the_terminal_theme() {
        // Only the 16 ANSI colors and the theme's defaults: nothing fixed.
        let mut deck = Deck::new(48_000);
        deck.tracks[0].armed = true;
        deck.tracks[1].mute = true;
        deck.tracks[2].solo = true;
        deck.handle(&tape_core::Command::Play);
        deck.handle(&tape_core::Command::Record);
        let snap = deck.snapshot(true, [true; NUM_TRACKS]);
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let mut app = App::new();
        app.track_levels = [1.0; NUM_TRACKS];
        app.input_levels = [1.0; NUM_TRACKS];
        app.help = true;
        let mut term = Terminal::new(TestBackend::new(100, 44)).unwrap();
        term.draw(|f| draw(f, &app, &snap, &info, None)).unwrap();
        for cell in term.backend().buffer().content() {
            for c in [cell.fg, cell.bg] {
                assert!(!matches!(c, Color::Indexed(_) | Color::Rgb(..)), "fixed color {c:?} at {:?}", cell.symbol());
            }
        }
    }

    #[test]
    fn length_grows_while_recording() {
        let mut deck = Deck::new(48_000);
        deck.tracks[0].armed = true;
        deck.position = 96_000;
        let snap = deck.snapshot(true, [false; NUM_TRACKS]);
        assert_eq!(song_length(&snap, 48_000), 48_000);
        let snap = deck.snapshot(true, [true, false, false, false, false, false, false, false]);
        assert_eq!(song_length(&snap, 48_000), 96_000);
        assert_eq!(song_length(&snap, 200_000), 200_000);
    }

    #[test]
    fn hints_follow_the_transport() {
        let mut deck = Deck::new(48_000);
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        // Stopped at zero: space plays, nothing to stop, rewind or zero.
        let song = crate::app::SongView::default();
        assert_eq!(shortcut_hints(&snap, &song), ["", "space", "", "f", "", ""]);
        deck.handle(&tape_core::Command::SetArm { track: 0, armed: true });
        deck.handle(&tape_core::Command::Play);
        deck.position = 48_000;
        let snap = deck.snapshot(true, [false; NUM_TRACKS]);
        assert_eq!(shortcut_hints(&snap, &song), ["b", "", "space  .", "f", "r  punch in", "0"]);
        deck.handle(&tape_core::Command::Stop);
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        assert_eq!(shortcut_hints(&snap, &song), ["b", "space", ".  back", "f", "r", "0"]);
        deck.position = 0;
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        assert_eq!(shortcut_hints(&snap, &song)[2], "", "at play start and zero: nothing before");
        deck.position = 48_000;
        deck.handle(&tape_core::Command::Play);
        deck.handle(&tape_core::Command::Record);
        let snap = deck.snapshot(true, [true; NUM_TRACKS]);
        assert_eq!(shortcut_hints(&snap, &song), ["b", "p  punch out", "space  .", "f", "", "0"]);
    }

    #[test]
    fn handle_shows_every_step() {
        assert_eq!(handle_text(0.0, 7), "[0]");
        assert_eq!(handle_text(1.0, 7), "[+1]");
        assert_eq!(handle_text(-12.0, 7), "[-12]");
        assert_eq!(handle_text(VOL_MIN_DB, 7), "[OFF]");
        assert!(handle_text(-59.0, MASTER_W - 4).chars().count() <= MASTER_W - 4);
        // Nudged levels show their tenth where it fits.
        assert_eq!(handle_text(-4.3, 7), "[-4.3]");
        assert_eq!(handle_text(-12.3, 7), "[-12.3]");
        assert_eq!(handle_text(0.1, 5), "+0.1");
        assert_eq!(handle_text(-12.3, 5), "-12.3");
        assert_eq!(handle_text(-1.0000001, 7), "[-1]");
    }

    #[test]
    fn fader_taper_is_monotonic() {
        let mut last = -1.0;
        for db in -60..=6 {
            let p = fader_position(db as f32);
            assert!(p >= last);
            last = p;
        }
        assert_eq!(fader_row(VOL_MAX_DB, 10), 0);
        assert_eq!(fader_row(VOL_MIN_DB, 10), 9);
    }

    /// What a window of this size shows, a line per row.
    fn rows_of(w: u16, h: u16, draw: impl FnOnce(&mut Frame)) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(draw).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_string()).collect()
    }

    #[test]
    fn no_panel_crops_its_keys() {
        let snap = Deck::new(48_000).snapshot(false, [false; NUM_TRACKS]);
        let info = EngineInfo {
            project_name: "s".into(),
            project_dir: "s".into(),
            sample_rate: 48_000,
            buffer_frames: 128,
            input_name: "x".into(),
            output_name: "x".into(),
            input_channels: 2,
            latency_frames: 0,
            computer_input: None,
        };
        let password = |shared| ShareView::Password { input: "garage".into(), error: None, shared, visible: false };
        let done = |state| ShareView::Done {
            link: format!("https://tejp.vercel.app/s/{}", "A".repeat(22)),
            band: Some(format!("https://tejp.vercel.app/b/{}", "B".repeat(22))),
            password: "garage band".into(),
            copied: None,
            mix: None,
            state,
            visible: false,
        };
        type Case<'a> = (&'a str, Box<dyn Fn(&mut App)>, &'a [&'a str]);
        let share = |view: ShareView| -> Box<dyn Fn(&mut App)> { Box::new(move |a| a.share = Some(view.clone())) };
        let cases: Vec<Case> = vec![
            (
                "password",
                share(password(true)),
                &[
                    "tab    show password",
                    "ctrl-u clear password",
                    "enter  mix and share",
                    "ctrl-d delete share",
                    "esc cancel",
                ],
            ),
            (
                "changed",
                share(done(Shared::Changed)),
                &[
                    "tab show password",
                    "p   change password",
                    "c copy band page",
                    "s share new mix",
                    "d delete share",
                    "esc close",
                ],
            ),
            ("confirm", share(ShareView::ConfirmDelete), &["y delete share", "any other key keep it"]),
            ("failed", share(ShareView::Failed("no net".into())), &["s try again", "esc close"]),
            ("settings", Box::new(|a| a.settings = Some(0)), &["↑ ↓ choose", "← → change", "esc close"]),
            ("track info", Box::new(|a| a.track_info = true), &["↑ ↓ choose track", "esc close"]),
            ("phone", Box::new(|a| a.phone_panel = true), &["s turn on", "n make Wi-Fi network", "w close"]),
            (
                "phone on",
                Box::new(|a| {
                    a.phone_panel = true;
                    a.phone.on = true;
                    a.phone.url = Some("http://192.168.1.20:7490/?t=abcdefghijklmnop".into());
                }),
                &["s turn off", "n make Wi-Fi network", "w close"],
            ),
        ];
        for (w, h) in [(80, 24), (80, 40), (100, 50), (140, 60)] {
            for (name, set, wants) in &cases {
                let mut app = App::new();
                set(&mut app);
                let rows = rows_of(w, h, |f| draw(f, &app, &snap, &info, None));
                let text = rows.join("\n");
                if std::env::var_os("SHOW_HINTS").is_some() && (w, h) == (80, 40) {
                    let from = rows.iter().rposition(|r| r.contains('╰')).unwrap_or(0);
                    eprintln!("--- {name}\n{text}\n{from}");
                }
                for want in *wants {
                    assert!(text.contains(want), "{name} at {w}x{h}: missing {want:?}\n{text}");
                }
            }
            // The prompts: in the legend, or in short in the line below.
            for (prefix, wants) in [
                (Prefix::Export, ["WAV", "MP3", "stems", "share", "cancel"]),
                (Prefix::Locate, ["LOCATE", "1–4", "go to point", "go to L", "go to R"]),
                (Prefix::Store, ["SET", "1–4", "point", "L", "around sound"]),
            ] {
                let mut app = App::new();
                app.prefix = Some(prefix);
                let text = rows_of(w, h, |f| draw(f, &app, &snap, &info, None)).join("\n");
                for want in wants {
                    assert!(text.contains(want), "{prefix:?} at {w}x{h}: missing {want:?}\n{text}");
                }
            }
            // A message too long for one line goes on in a second.
            let mut app = App::new();
            app.info(format!("{}the end", "word ".repeat(22)));
            let text = rows_of(w, h, |f| draw(f, &app, &snap, &info, None)).join("\n");
            assert!(text.contains("the end"), "{w}x{h}\n{text}");
            // A long song name leaves room for the box and the keys.
            let name = "a very long song name ".repeat(5);
            let view = done(Shared::Changed);
            let text = rows_of(w, h, |f| draw_share(f, &view, None, Some(&name))).join("\n");
            assert!(text.contains("…") && text.contains("esc close"), "{text}");
        }
    }

    #[test]
    fn the_keys_page_shows_every_word() {
        let app = App::new();
        for (w, h) in [(80, 24), (80, 40), (100, 44), (100, 60), (160, 50)] {
            // Scrolled through to the end, every line has been there.
            let mut seen = String::new();
            for at in 0..80 {
                app.help_scroll.set((at, 0));
                seen += &rows_of(w, h, |f| draw_help(f, &app)).join("\n");
            }
            let two = w >= 96;
            let col_w = if two { (w.min(112) as usize - 4) / 2 } else { w.min(78) as usize - 3 };
            for line in help_sections(&app).iter().flat_map(|s| help_lines(s, col_w)) {
                assert!(line.width() <= col_w, "{line}");
                assert!(seen.contains(line.to_string().trim_end()), "{w}x{h}: missing {line}");
            }
        }
        assert_eq!(app.help_scroll.get().1, 0, "a tall, wide window needs no scrolling");
        if std::env::var_os("SHOW_HINTS").is_some() {
            app.help_scroll.set((0, 0));
            eprintln!("{}", rows_of(100, 44, |f| draw_help(f, &app)).join("\n"));
        }
    }
}
