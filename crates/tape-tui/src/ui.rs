//! Drawing. Title and info lines, then three zones: counter on top, mixer in the
//! middle, transport at the bottom.

// Columns are tracks 1–8 plus the master strip, so index loops read clearest.
#![allow(clippy::needless_range_loop)]

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use tape_core::mixer::gain_to_db;
use tape_core::time::format_counter;
use tape_core::{NUM_LOCATES, Snapshot, TransportState, VOL_MAX_DB, VOL_MIN_DB};
use tape_engine::{EngineInfo, Notice};

use crate::app::{App, MASTER, NAME_MAX, Prefix};
use crate::font;

// Palette (256-color, works in Terminal.app): petrol and cyan accents with royal
// blue for selection and latched keys. Red, yellow and green are kept for things
// that mean something: recording, warnings and levels.
pub(crate) const ACCENT: Color = Color::Indexed(44); // cyan #00d7d7
pub(crate) const ACCENT_DIM: Color = Color::Indexed(30); // petrol #008787
pub(crate) const BLUE: Color = Color::Indexed(33); // royal blue #0087ff
pub(crate) const DIM: Color = Color::Indexed(242);
pub(crate) const FAINT: Color = Color::Indexed(238);
pub(crate) const RED: Color = Color::Indexed(196);
pub(crate) const GREEN: Color = Color::Indexed(36); // teal green #00af87
pub(crate) const YELLOW: Color = Color::Indexed(220);

const LABEL_W: usize = 6;
const COL_W: usize = 8;
/// Master strip: one column of left padding, fader slot, L and R meters, one of right padding.
const MASTER_W: usize = 9;
/// Total mixer width, which the transport buttons also span.
const MIXER_W: usize = LABEL_W + 8 * COL_W + MASTER_W;

/// Song length to show: where the last take ends, or the take being recorded if
/// it already runs past that.
pub fn song_length(snap: &Snapshot, recorded: u64) -> u64 {
    if snap.tracks.iter().any(|t| t.recording) { recorded.max(snap.position) } else { recorded }
}

pub fn draw(f: &mut Frame, app: &App, snap: &Snapshot, info: &EngineInfo, export: Option<f32>) {
    // In short terminals the counter shrinks to one line so the faders keep room.
    let compact = f.area().height < FULL_LAYOUT_ROWS;
    let counter_rows = if compact { 3 } else { font::HEIGHT as u16 + 2 };
    let [title, header, counter, mixer, transport] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(counter_rows),
        Constraint::Fill(1),
        Constraint::Length(TRANSPORT_ROWS),
    ])
    .areas(f.area());

    draw_title(f, title, info);
    draw_info(f, header, snap, info);
    draw_counter(f, counter, app, snap);
    draw_mixer(f, mixer, app, snap);
    draw_transport(f, transport, app, snap, export);
    if app.help {
        draw_help(f, app);
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max - 1).collect::<String>() + "…" }
}

fn draw_title(f: &mut Frame, area: Rect, info: &EngineInfo) {
    let line = Line::from(vec![
        Span::styled(" TAPE ", Style::new().fg(Color::White).bg(BLUE).add_modifier(Modifier::BOLD)),
        Span::styled(format!("  {}", info.project_name), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

fn draw_info(f: &mut Frame, area: Rect, snap: &Snapshot, info: &EngineInfo) {
    let devices = if info.input_name == info.output_name {
        truncate(&info.input_name, 28)
    } else {
        format!("{} → {}", truncate(&info.input_name, 22), truncate(&info.output_name, 22))
    };
    let line = Line::from(Span::styled(
        format!(
            " {:.1} kHz · 24-bit · {devices} · buf {} · rt {:.1} ms · MON {}",
            info.sample_rate as f32 / 1000.0,
            info.buffer_frames,
            info.latency_ms(),
            snap.monitor.label()
        ),
        Style::new().fg(DIM),
    ));
    f.render_widget(Paragraph::new(line), area);
}

fn draw_counter(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot) {
    let mut block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(FAINT));
    // In the bottom border: the L and R markers (what exports cover) and the
    // song length (where the last audio ends). Markers that are not set show
    // their automatic value, dimmed.
    let song = &app.song;
    let time = |frames: u64| format_counter(frames, snap.sample_rate);
    let mark = |set: bool| if set { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { Style::new().fg(FAINT) };
    block = block
        .title_bottom(
            Line::from(vec![
                Span::styled(" L ", Style::new().fg(DIM)),
                Span::styled(time(song.l()), mark(song.start.is_some())),
                Span::styled("  R ", Style::new().fg(DIM)),
                Span::styled(time(song.r()), mark(song.end.is_some())),
                Span::raw(" "),
            ])
            .alignment(Alignment::Left),
        )
        .title_bottom(
            Line::from(vec![
                Span::styled(" LENGTH ", Style::new().fg(DIM)),
                Span::styled(time(song.length), Style::new().fg(ACCENT_DIM)),
                Span::raw(" "),
            ])
            .alignment(Alignment::Right),
        );
    if snap.tracks.iter().any(|t| t.recording) {
        block = block.title_top(
            Line::from(Span::styled(" ● REC ", Style::new().fg(Color::White).bg(RED).add_modifier(Modifier::BOLD)))
                .alignment(Alignment::Right),
        );
    } else if snap.transport.wants_roll() && !snap.rolling {
        let style = if app.blink_on() { Style::new().fg(Color::Black).bg(GREEN) } else { Style::new().fg(GREEN) };
        block = block.title_top(Line::from(Span::styled(" CUE ", style)).alignment(Alignment::Right));
    }
    let inner = block.inner(area);
    f.render_widget(block, area);

    let text = format_counter(snap.position, snap.sample_rate);
    if inner.height < font::HEIGHT as u16 {
        // Compact: one line, letter-spaced.
        let spaced: String = text.chars().map(|c| format!("{c} ")).collect();
        let line = Line::from(vec![
            Span::styled(spaced[..12].to_string(), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(spaced[12..].to_string(), Style::new().fg(ACCENT_DIM).add_modifier(Modifier::BOLD)),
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
                // Milliseconds (after the second colon) in a dimmer amber.
                let color = if i >= 6 { ACCENT_DIM } else { ACCENT };
                spans.push(Span::styled(part, Style::new().fg(color)));
            }
            Line::from(spans)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

fn cell(text: impl Into<String>, style: Style) -> Span<'static> {
    let text = text.into();
    Span::styled(format!("{text:^COL_W$}"), style)
}

fn master_cell(text: impl Into<String>, style: Style) -> Span<'static> {
    let text = text.into();
    Span::styled(format!("{text:^MASTER_W$}"), style)
}

fn label(text: &str) -> Span<'static> {
    Span::styled(format!("  {text:<w$}", w = LABEL_W - 2), Style::new().fg(DIM))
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
        i32::MIN..=0 => Span::styled("╎", Style::new().fg(FAINT)),
        8.. => Span::styled("█", Style::new().fg(color)),
        n => Span::styled(EIGHTHS[n as usize - 1], Style::new().fg(color)),
    }
}

/// The three-character fader slot: track with a 0 dB tick, or the knob.
/// The fader handle is its value, so every 1 dB step is visible even when the
/// handle stays on the same row: `[+1]`, `[0]`, `[-12]`, `[OFF]`.
fn handle_text(db: f32) -> String {
    let v = db.round() as i32;
    match v {
        _ if db <= VOL_MIN_DB => "[OFF]".into(),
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
            Style::new().fg(Color::White).bg(BLUE)
        } else if active {
            Style::new().fg(Color::White)
        } else {
            Style::new().fg(DIM)
        };
        let text = handle_text(db);
        // Center the handle on the fader line.
        let left = mid.saturating_sub((text.chars().count() - 1) / 2);
        let right = width.saturating_sub(left + text.chars().count());
        Span::styled(format!("{}{text}{}", " ".repeat(left), " ".repeat(right)), style.add_modifier(Modifier::BOLD))
    } else if row == fader_row(0.0, rows) {
        let text = format!("{}╶┼╴{}", " ".repeat(mid - 1), " ".repeat(width - mid - 2));
        Span::styled(text, Style::new().fg(FAINT))
    } else {
        Span::styled(format!("{}│{}", " ".repeat(mid), " ".repeat(width - mid - 1)), Style::new().fg(FAINT))
    }
}

/// Scale labels for the fader, keyed by row.
fn scale_labels(rows: usize) -> Vec<Option<&'static str>> {
    let mut out = vec![None; rows];
    // In priority order: on short faders the later ones give way.
    for (db, text) in [(VOL_MAX_DB, "+6"), (0.0, "0"), (VOL_MIN_DB, "-∞"), (-10.0, "-10"), (-20.0, "-20"), (-40.0, "-40")] {
        let r = fader_row(db, rows);
        let free = out[r].is_none() && (r == 0 || out[r - 1].is_none()) && out.get(r + 1).is_none_or(|x| x.is_none());
        if free {
            out[r] = Some(text);
        }
    }
    out
}

/// Pan as a position on a short line: `───┃───`.
fn pan_bar(pan: f32, selected: bool) -> Vec<Span<'static>> {
    const W: usize = 7;
    let idx = ((pan.clamp(-1.0, 1.0) + 1.0) / 2.0 * (W - 1) as f32).round() as usize;
    let mark = if selected { ACCENT } else { Color::White };
    (0..W)
        .map(|i| {
            if i == idx {
                Span::styled("┃", Style::new().fg(mark).add_modifier(Modifier::BOLD))
            } else if i == W / 2 {
                Span::styled("┼", Style::new().fg(DIM))
            } else {
                Span::styled("─", Style::new().fg(FAINT))
            }
        })
        .collect()
}

/// Rows of the mixer that are not fader.
const MIXER_FIXED_ROWS: u16 = 11;
const FADER_MIN_ROWS: u16 = 5;
/// Terminal height needed for the big counter plus a usable fader.
const FULL_LAYOUT_ROWS: u16 = 2 + font::HEIGHT as u16 + 2 + MIXER_FIXED_ROWS + FADER_MIN_ROWS + TRANSPORT_ROWS;
/// Transport zone: a blank line, three-row keys, their shortcuts, the status line.
const TRANSPORT_ROWS: u16 = 6;
const FADER_MAX_ROWS: u16 = 9;

fn draw_mixer(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot) {
    let plain = Style::new().fg(Color::Gray);
    let fader_rows = area.height.saturating_sub(MIXER_FIXED_ROWS).clamp(3, FADER_MAX_ROWS) as usize;
    let any_solo = snap.tracks.iter().any(|t| t.solo);
    let mut lines = vec![Line::raw("")];

    // Track numbers.
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for col in 0..=MASTER {
        let style = if col == app.selected {
            Style::new().fg(Color::White).bg(BLUE).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
        };
        row.push(if col == MASTER { master_cell("MASTER", style) } else { cell((col + 1).to_string(), style) });
    }
    lines.push(Line::from(row));

    // Track names ("—" when a track has none). The selected one is edited in place.
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for col in 0..MASTER {
        let name = &app.names[col];
        row.push(match &app.naming {
            Some(typing) if col == app.selected => {
                let cursor = if typing.chars().count() < NAME_MAX { "▏" } else { "" };
                cell(
                    format!("{typing}{cursor}"),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                )
            }
            _ if name.is_empty() => cell("—", Style::new().fg(FAINT)),
            _ if col == app.selected => cell(name.clone(), Style::new().fg(Color::White).add_modifier(Modifier::BOLD)),
            _ => cell(name.clone(), Style::new().fg(Color::Gray)),
        });
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));

    // Input channel.
    let mut row = vec![label("IN")];
    for col in 0..MASTER {
        row.push(cell(format!("in {}", snap.tracks[col].input + 1), Style::new().fg(DIM)));
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));

    // Record lamp: off when safe, blinking red when armed, steady red while recording.
    let mut row = vec![label("ARM")];
    for col in 0..MASTER {
        let t = &snap.tracks[col];
        let lit = t.recording || (t.armed && app.blink_on());
        row.push(if lit {
            cell("●", Style::new().fg(RED).add_modifier(Modifier::BOLD))
        } else {
            cell("○", Style::new().fg(FAINT))
        });
    }
    row.push(if app.master_clipping() {
        master_cell("CLIP", Style::new().fg(Color::White).bg(RED).add_modifier(Modifier::BOLD))
    } else {
        master_cell("", Style::new())
    });
    lines.push(Line::from(row));

    // Faders with meters beside them, and the fader scale on the left.
    let labels = scale_labels(fader_rows);
    for r in 0..fader_rows {
        let text = labels[r].unwrap_or("");
        let mut row = vec![Span::styled(format!("{text:>4}  "), Style::new().fg(DIM))];
        for col in 0..MASTER {
            let t = &snap.tracks[col];
            let active = !t.mute && (!any_solo || t.solo);
            // Fader line under the track number, meter at the column's right edge.
            row.push(fader_slot(t.volume_db, r, fader_rows, COL_W - 1, col == app.selected, active));
            row.push(meter_char(app.track_levels[col], r, fader_rows));
        }
        // Padding on both sides keeps fader and meters centered under MASTER.
        row.push(Span::styled(" ", Style::new()));
        row.push(fader_slot(snap.master_db, r, fader_rows, MASTER_W - 4, app.selected == MASTER, true));
        row.push(meter_char(app.master_levels[0], r, fader_rows));
        row.push(meter_char(app.master_levels[1], r, fader_rows));
        row.push(Span::styled(" ", Style::new()));
        lines.push(Line::from(row));
    }

    // Pan: a position marker and the value.
    let mut row = vec![label("PAN")];
    for col in 0..MASTER {
        // Center tick under the fader line.
        row.extend(pan_bar(snap.tracks[col].pan, col == app.selected));
        row.push(Span::styled(" ", Style::new()));
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for col in 0..MASTER {
        row.push(cell(pan_text(snap.tracks[col].pan), Style::new().fg(DIM)));
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));

    // Mute / solo.
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for col in 0..MASTER {
        let t = &snap.tracks[col];
        let m = if t.mute { Style::new().fg(Color::Black).bg(YELLOW) } else { Style::new().fg(FAINT) };
        let s = if t.solo { Style::new().fg(Color::Black).bg(GREEN) } else { Style::new().fg(FAINT) };
        row.push(Span::styled(" ", plain));
        row.push(Span::styled(" M ", m));
        row.push(Span::styled(" S ", s));
        row.push(Span::styled(" ", plain));
    }
    row.push(master_cell("", Style::new()));
    lines.push(Line::from(row));
    lines.push(Line::raw(""));

    // Input meter for the armed track.
    lines.push(input_meter_line(app, snap));

    // Locate points.
    let mut row = vec![label("LOC")];
    for i in 0..NUM_LOCATES {
        let text = match snap.locates[i] {
            Some(pos) => format_counter(pos, snap.sample_rate),
            None => "--:--:---".into(),
        };
        let style = if snap.locates[i].is_some() { Style::new().fg(Color::Gray) } else { Style::new().fg(FAINT) };
        row.push(Span::styled(format!("{} ", i + 1), Style::new().fg(DIM)));
        row.push(Span::styled(format!("{text}   "), style));
    }
    lines.push(Line::from(row));

    f.render_widget(Paragraph::new(lines), area);
}

fn input_meter_line(app: &App, snap: &Snapshot) -> Line<'static> {
    const WIDTH: usize = 30;
    let Some(t) = snap.armed_track() else {
        return Line::from(vec![
            label("IN"),
            Span::styled("no track armed (select a track and press a)", Style::new().fg(FAINT)),
        ]);
    };
    let db = gain_to_db(app.input_level).max(-60.0);
    let filled = (((db + 60.0) / 60.0) * WIDTH as f32).round() as usize;
    let mut spans = vec![
        label("IN"),
        Span::styled(format!("in {} → {}  ", snap.tracks[t].input + 1, t + 1), Style::new().fg(DIM)),
        Span::styled("▕", Style::new().fg(FAINT)),
    ];
    for i in 0..WIDTH {
        let seg_db = -60.0 + 60.0 * (i as f32 + 0.5) / WIDTH as f32;
        let color = if seg_db > -3.0 {
            RED
        } else if seg_db > -12.0 {
            YELLOW
        } else {
            GREEN
        };
        if i < filled {
            spans.push(Span::styled("█", Style::new().fg(color)));
        } else {
            spans.push(Span::styled("·", Style::new().fg(FAINT)));
        }
    }
    spans.push(Span::styled("▏", Style::new().fg(FAINT)));
    let level = if app.input_level <= 0.0 { "  -inf dB".to_string() } else { format!(" {db:>5.1} dB") };
    spans.push(Span::styled(level, Style::new().fg(Color::Gray)));
    if app.input_clipping() {
        spans.push(Span::styled(" CLIP ", Style::new().fg(Color::White).bg(RED).add_modifier(Modifier::BOLD)));
    }
    Line::from(spans)
}

const BUTTON_BG: Color = Color::Indexed(235);

/// Shortcuts under REW, PLAY, STOP, FF, REC and RTZ. A hint only shows when that
/// key would do something right now (space means play when stopped, stop otherwise).
fn shortcut_hints(snap: &Snapshot) -> [&'static str; 6] {
    use TransportState::*;
    let s = snap.transport;
    let at_zero = snap.position == 0;
    let rew = if s == Rewinding || (at_zero && s == Stopped) { "" } else { "b" };
    let play = match s {
        Stopped => "space",
        Recording => "p  punch out",
        Playing | Rewinding | FastForwarding => "",
    };
    let stop = if s == Stopped { "" } else { "space" };
    let ff = if s == FastForwarding { "" } else { "f" };
    // Without an armed track REC does nothing (pressing it shows a warning).
    let rec = match s {
        _ if snap.armed_track().is_none() => "",
        Recording | Rewinding | FastForwarding => "",
        Playing => "r  punch in",
        Stopped => "r",
    };
    let rtz = if at_zero && s != Playing { "" } else { "0" };
    [rew, play, stop, ff, rec, rtz]
}

/// A transport key: a solid block `width` wide, lit in its color when latched.
fn button(text: &str, lit: Option<Style>, width: usize) -> Span<'static> {
    let style = lit.unwrap_or(Style::new().fg(DIM).bg(BUTTON_BG));
    Span::styled(format!("{text:^width$}"), style)
}

fn draw_transport(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot, export: Option<f32>) {
    use TransportState::*;
    let s = snap.transport;
    let lit = |c: Color| {
        // White text on the dark key colors, black on the light ones.
        let fg = if c == BLUE || c == RED { Color::White } else { Color::Black };
        Some(Style::new().fg(fg).bg(c).add_modifier(Modifier::BOLD))
    };
    let play_lit = match s {
        Playing | Recording if snap.rolling || app.blink_on() => lit(GREEN),
        _ => None,
    };
    let rec_style = if s == Recording {
        lit(RED)
    } else if snap.armed_track().is_some() {
        Some(Style::new().fg(RED))
    } else {
        None
    };
    let rec_style = rec_style.map(|st| if st.bg.is_none() { st.bg(BUTTON_BG) } else { st });
    // (label, shortcut shown under the key, style)
    let [h_rew, h_play, h_stop, h_ff, h_rec, h_rtz] = shortcut_hints(snap);
    let keys = [
        ("◀◀  REW", h_rew, (s == Rewinding).then(|| lit(BLUE)).flatten()),
        ("▶  PLAY", h_play, play_lit),
        ("■  STOP", h_stop, (s == Stopped).then(|| lit(Color::Gray)).flatten()),
        ("▶▶  FF", h_ff, (s == FastForwarding).then(|| lit(BLUE)).flatten()),
        ("●  REC", h_rec, rec_style),
        ("0  RTZ", h_rtz, None),
    ];
    // Span the mixer's width (from the indent of its labels), one column between keys.
    const INDENT: usize = 2;
    let span = MIXER_W.min(area.width as usize).saturating_sub(INDENT);
    let width = span.saturating_sub(keys.len() - 1) / keys.len();
    // Three rows: the label sits in the middle row of each solid key.
    let mut rows: [Vec<Span>; 3] = std::array::from_fn(|_| vec![Span::raw(" ".repeat(INDENT))]);
    let mut hints = vec![Span::raw(" ".repeat(INDENT))];
    for (i, (text, shortcut, style)) in keys.into_iter().enumerate() {
        for (r, row) in rows.iter_mut().enumerate() {
            if i > 0 {
                row.push(Span::raw(" "));
            }
            row.push(button(if r == 1 { text } else { "" }, style, width));
        }
        if i > 0 {
            hints.push(Span::raw(" "));
        }
        hints.push(Span::styled(format!("{shortcut:^width$}"), Style::new().fg(DIM)));
    }
    let [top, middle, bottom] = rows.map(Line::from);
    let hints = Line::from(hints);

    let status = if app.naming.is_some() {
        Span::styled(
            format!(
                "  NAME track {}: up to {NAME_MAX} characters · enter save (empty clears) · esc cancel",
                app.selected + 1
            ),
            Style::new().fg(ACCENT),
        )
    } else if let Some(p) = app.prefix {
        let text = match p {
            Prefix::Locate => "LOCATE: 1–4 go to a locate point · < go to L · > go to R",
            Prefix::Store => "STORE: press 1–4 to store the current position",
            Prefix::Export => "EXPORT L–R: w mix (WAV) · m mix (WAV + MP3) · t tracks for a DAW · esc cancel",
        };
        Span::styled(format!("  {text}"), Style::new().fg(ACCENT))
    } else if let Some(progress) = export {
        Span::styled(format!("  EXPORT {:>3.0}%", progress * 100.0), Style::new().fg(ACCENT))
    } else {
        match app.status_text() {
            Some(Notice::Info(t)) => Span::styled(format!("  {t}"), Style::new().fg(Color::Gray)),
            Some(Notice::Warn(t)) => Span::styled(format!("  ! {t}"), Style::new().fg(YELLOW)),
            None => Span::styled(
                if app.back_to_songs {
                    "  1–8 select · a arm · ↑↓ level · z/x pan · m/s mute/solo · ? all keys · q songs"
                } else {
                    "  1–8 select · a arm · ↑↓ level · z/x pan · m/s mute/solo · ? all keys · q quit"
                },
                Style::new().fg(FAINT),
            ),
        }
    };

    let lines = vec![Line::raw(""), top, middle, bottom, hints, Line::from(status)];
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_help(f: &mut Frame, app: &App) {
    let keys: &[(&str, &str)] = &[
        ("TRANSPORT", ""),
        ("space", "play / stop"),
        ("p", "play (also punches out of record)"),
        ("r", "record (from stop: record+play; while playing: punch in)"),
        ("b  f", "rewind / fast forward (latching, stop with space)"),
        ("0", "return to zero"),
        ("l 1–4", "go to locate point"),
        ("L 1–4", "store locate point"),
        ("<  >", "set L / R (song start / end) here; again clears"),
        ("l <  l >", "go to L / R"),
        ("", ""),
        ("TRACKS & MIXER", ""),
        ("1–8  ← →", "select track (→ past 8 selects master)"),
        ("↑ ↓", "level ±1 dB   (PgUp/PgDn ±6 dB)"),
        ("z  x  c", "pan left / right / center"),
        ("m  s", "mute / solo"),
        ("a", "arm track for recording (red lamp blinks)"),
        ("n", "name the track, e.g. El.Bass (up to 7 characters)"),
        ("i  I", "next / previous input channel"),
        ("o", "monitor mode: auto → input → off"),
        ("", ""),
        ("SONG", ""),
        ("u", "undo last take (the file is kept)"),
        ("e", "export L–R: mix WAV, mix WAV + MP3, or tracks for a DAW"),
        ("q", if app.back_to_songs { "back to the song list (saves everything)" } else { "quit (saves everything)" }),
    ];
    let lines: Vec<Line> = keys
        .iter()
        .map(|(k, d)| {
            if d.is_empty() {
                Line::from(Span::styled(format!(" {k}"), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)))
            } else {
                Line::from(vec![
                    Span::styled(format!("  {k:<11}"), Style::new().fg(Color::White)),
                    Span::styled(d.to_string(), Style::new().fg(Color::Gray)),
                ])
            }
        })
        .collect();
    let area = f.area();
    let w = 72.min(area.width);
    let h = (lines.len() as u16 + 2).min(area.height);
    let rect = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(" keys · any key closes ");
    f.render_widget(Paragraph::new(lines).block(block), rect);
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
        assert!(tall.contains("TAPE") && tall.contains("my-song"));
        assert!(tall.contains("╰ L 00:02:000  R 03:42:100 ─"), "markers bottom left in the counter box");
        assert!(tall.contains("─ LENGTH 03:42:100 ╯"), "length bottom right");
        assert!(tall.contains("Drums  El.Bass    —"), "track names under the numbers");
        assert!(tall.contains("MASTER") && tall.contains("REW"));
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
        };
        let mut app = App::new();
        app.names[1] = "Bass".into();
        let press = |app: &mut App, code: KeyCode| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &snap, &info)
        };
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
        };
        let mut app = App::new();
        app.song = crate::app::SongView { length: 9000, start: None, end: None };
        let press = |app: &mut App, c: char| app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), &snap, &info);
        assert_eq!(press(&mut app, '<'), vec![Command::SetSongStart(Some(1000))]);
        app.song.start = Some(1000);
        assert_eq!(press(&mut app, '<'), vec![Command::SetSongStart(None)], "pressing again here clears L");
        assert_eq!(press(&mut app, '>'), vec![Command::SetSongEnd(Some(1000))]);
        // Going to R when it is automatic: the end of the audio.
        press(&mut app, 'l');
        assert_eq!(press(&mut app, '>'), vec![Command::Locate(9000)]);
        press(&mut app, 'l');
        assert_eq!(press(&mut app, '<'), vec![Command::Locate(1000)]);
        press(&mut app, 'e');
        assert_eq!(press(&mut app, 'm'), vec![Command::Export(ExportKind::MixAndMp3)]);
        press(&mut app, 'e');
        assert_eq!(press(&mut app, 't'), vec![Command::Export(ExportKind::Tracks)]);
        press(&mut app, 'e');
        assert!(press(&mut app, 'x').is_empty(), "any other key cancels");
        assert!(app.prefix.is_none());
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
        assert_eq!(shortcut_hints(&snap), ["", "space", "", "f", "", ""]);
        deck.handle(&tape_core::Command::SetArm { track: 0, armed: true });
        deck.handle(&tape_core::Command::Play);
        deck.position = 48_000;
        let snap = deck.snapshot(true, [false; NUM_TRACKS]);
        assert_eq!(shortcut_hints(&snap), ["b", "", "space", "f", "r  punch in", "0"]);
        deck.handle(&tape_core::Command::Stop);
        let snap = deck.snapshot(false, [false; NUM_TRACKS]);
        assert_eq!(shortcut_hints(&snap), ["b", "space", "", "f", "r", "0"]);
        deck.handle(&tape_core::Command::Play);
        deck.handle(&tape_core::Command::Record);
        let snap = deck.snapshot(true, [true; NUM_TRACKS]);
        assert_eq!(shortcut_hints(&snap), ["b", "p  punch out", "space", "f", "", "0"]);
    }

    #[test]
    fn handle_shows_every_step() {
        assert_eq!(handle_text(0.0), "[0]");
        assert_eq!(handle_text(1.0), "[+1]");
        assert_eq!(handle_text(-12.0), "[-12]");
        assert_eq!(handle_text(VOL_MIN_DB), "[OFF]");
        assert!(handle_text(-59.0).chars().count() <= MASTER_W - 4);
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
}
