//! Drawing. Three zones: counter on top, mixer in the middle, transport at the bottom.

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

use crate::app::{App, MASTER, Prefix};
use crate::font;

// A small vintage palette (256-color, works in Terminal.app).
const AMBER: Color = Color::Indexed(214);
const AMBER_DIM: Color = Color::Indexed(130);
const DIM: Color = Color::Indexed(242);
const FAINT: Color = Color::Indexed(238);
const SELECT_BG: Color = Color::Indexed(236);
const RED: Color = Color::Indexed(196);
const GREEN: Color = Color::Indexed(41);
const YELLOW: Color = Color::Indexed(220);

const LABEL_W: usize = 6;
const COL_W: usize = 7;

pub fn draw(f: &mut Frame, app: &App, snap: &Snapshot, info: &EngineInfo, mixdown: Option<f32>) {
    let [header, counter, mixer, transport] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(font::HEIGHT as u16 + 2),
        Constraint::Min(11),
        Constraint::Length(3),
    ])
    .areas(f.area());

    draw_header(f, header, snap, info);
    draw_counter(f, counter, app, snap);
    draw_mixer(f, mixer, app, snap);
    draw_transport(f, transport, app, snap, mixdown);
    if app.help {
        draw_help(f);
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max - 1).collect::<String>() + "…" }
}

fn draw_header(f: &mut Frame, area: Rect, snap: &Snapshot, info: &EngineInfo) {
    let left = Line::from(vec![
        Span::styled(" TAPE ", Style::new().fg(Color::Black).bg(AMBER).add_modifier(Modifier::BOLD)),
        Span::styled(format!("  {}", info.project_name), Style::new().fg(AMBER)),
    ]);
    let devices = if info.input_name == info.output_name {
        truncate(&info.input_name, 24)
    } else {
        format!("{} → {}", truncate(&info.input_name, 18), truncate(&info.output_name, 18))
    };
    let right = Line::from(Span::styled(
        format!(
            "{:.1} kHz · {devices} · buf {} · rt {:.1} ms · MON {} ",
            info.sample_rate as f32 / 1000.0,
            info.buffer_frames,
            info.latency_ms(),
            snap.monitor.label()
        ),
        Style::new().fg(DIM),
    ))
    .alignment(Alignment::Right);
    f.render_widget(Paragraph::new(left), area);
    f.render_widget(Paragraph::new(right), area);
}

fn draw_counter(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot) {
    let mut block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(FAINT));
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
    let pad = (inner.width as usize).saturating_sub(font::width(&text)) / 2;
    let lines: Vec<Line> = font::render(&text)
        .into_iter()
        .map(|row| {
            let mut spans = vec![Span::raw(" ".repeat(pad))];
            for (i, part) in row {
                // Milliseconds (after the second colon) in a dimmer amber.
                let color = if i >= 6 { AMBER_DIM } else { AMBER };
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

fn label(text: &str) -> Span<'static> {
    Span::styled(format!("  {text:<w$}", w = LABEL_W - 2), Style::new().fg(DIM))
}

fn db_text(db: f32) -> String {
    if db <= VOL_MIN_DB { "OFF".into() } else { format!("{db:+.1}") }
}

fn fader_bar(db: f32) -> String {
    let frac = ((db - VOL_MIN_DB) / (VOL_MAX_DB - VOL_MIN_DB)).clamp(0.0, 1.0);
    let filled = (frac * 5.0).round() as usize;
    format!("{}{}", "▮".repeat(filled), "▯".repeat(5 - filled))
}

fn pan_text(pan: f32) -> String {
    let p = (pan * 100.0).round() as i32;
    match p {
        0 => "C".into(),
        p if p < 0 => format!("L{}", -p),
        p => format!("R{p}"),
    }
}

fn draw_mixer(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot) {
    let sel_bg = |col: usize, style: Style| if col == app.selected { style.bg(SELECT_BG) } else { style };
    let plain = Style::new().fg(Color::Gray);
    let mut lines = vec![Line::raw("")];

    // Track numbers.
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for col in 0..=MASTER {
        let text = if col == MASTER { "MASTER".to_string() } else { (col + 1).to_string() };
        let style = if col == app.selected {
            Style::new().fg(Color::Black).bg(AMBER).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(AMBER).add_modifier(Modifier::BOLD)
        };
        row.push(cell(text, style));
    }
    lines.push(Line::from(row));

    // Input channel.
    let mut row = vec![label("IN")];
    for col in 0..=MASTER {
        let text = if col == MASTER { String::new() } else { format!("in {}", snap.tracks[col].input + 1) };
        row.push(cell(text, sel_bg(col, Style::new().fg(DIM))));
    }
    lines.push(Line::from(row));

    // SAFE / READY / REC.
    let mut row = vec![label("ARM")];
    for col in 0..=MASTER {
        let span = if col == MASTER {
            if app.master_clipping() {
                cell("CLIP", Style::new().fg(Color::White).bg(RED).add_modifier(Modifier::BOLD))
            } else {
                cell("", sel_bg(col, plain))
            }
        } else {
            let t = &snap.tracks[col];
            if t.recording {
                cell("REC", Style::new().fg(Color::White).bg(RED).add_modifier(Modifier::BOLD))
            } else if t.armed {
                let style = if app.blink_on() {
                    Style::new().fg(YELLOW).add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(AMBER_DIM)
                };
                cell("READY", sel_bg(col, style))
            } else {
                cell("SAFE", sel_bg(col, Style::new().fg(FAINT)))
            }
        };
        row.push(span);
    }
    lines.push(Line::from(row));

    // Volume and fader.
    let vol = |col: usize| if col == MASTER { snap.master_db } else { snap.tracks[col].volume_db };
    let mut row = vec![label("VOL")];
    for col in 0..=MASTER {
        row.push(cell(db_text(vol(col)), sel_bg(col, Style::new().fg(Color::White))));
    }
    lines.push(Line::from(row));
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for col in 0..=MASTER {
        row.push(cell(fader_bar(vol(col)), sel_bg(col, Style::new().fg(AMBER_DIM))));
    }
    lines.push(Line::from(row));

    // Pan.
    let mut row = vec![label("PAN")];
    for col in 0..=MASTER {
        let text = if col == MASTER { String::new() } else { pan_text(snap.tracks[col].pan) };
        row.push(cell(text, sel_bg(col, plain)));
    }
    lines.push(Line::from(row));

    // Mute / solo.
    let mut row = vec![Span::raw(" ".repeat(LABEL_W))];
    for col in 0..=MASTER {
        if col == MASTER {
            row.push(cell("", sel_bg(col, plain)));
            continue;
        }
        let t = &snap.tracks[col];
        let m = if t.mute { Style::new().fg(Color::Black).bg(YELLOW) } else { sel_bg(col, Style::new().fg(FAINT)) };
        let s = if t.solo { Style::new().fg(Color::Black).bg(GREEN) } else { sel_bg(col, Style::new().fg(FAINT)) };
        row.push(Span::styled(" ", sel_bg(col, plain)));
        row.push(Span::styled(" M ", m));
        row.push(Span::styled(" S ", s));
    }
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

fn button(text: &str, lit: Option<Style>) -> Span<'static> {
    let style = lit.unwrap_or(Style::new().fg(DIM));
    Span::styled(format!(" {text} "), style)
}

fn draw_transport(f: &mut Frame, area: Rect, app: &App, snap: &Snapshot, mixdown: Option<f32>) {
    use TransportState::*;
    let s = snap.transport;
    let lit = |c: Color| Some(Style::new().fg(Color::Black).bg(c).add_modifier(Modifier::BOLD));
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
    let gap = Span::raw("  ");
    let buttons = Line::from(vec![
        Span::raw("  "),
        button("◀◀ REW", (s == Rewinding).then(|| lit(YELLOW)).flatten()),
        gap.clone(),
        button("▶ PLAY", play_lit),
        gap.clone(),
        button("■ STOP", (s == Stopped).then(|| lit(Color::Gray)).flatten()),
        gap.clone(),
        button("▶▶ FF", (s == FastForwarding).then(|| lit(YELLOW)).flatten()),
        gap.clone(),
        button("● REC", rec_style),
        gap.clone(),
        button("0 RTZ", None),
    ]);

    let status = if let Some(p) = app.prefix {
        let text = match p {
            Prefix::Locate => "LOCATE: press 1–4 to go to a locate point",
            Prefix::Store => "STORE: press 1–4 to store the current position",
        };
        Span::styled(format!("  {text}"), Style::new().fg(YELLOW))
    } else if let Some(progress) = mixdown {
        Span::styled(format!("  MIXDOWN {:>3.0}%", progress * 100.0), Style::new().fg(AMBER))
    } else {
        match app.status_text() {
            Some(Notice::Info(t)) => Span::styled(format!("  {t}"), Style::new().fg(Color::Gray)),
            Some(Notice::Warn(t)) => Span::styled(format!("  ! {t}"), Style::new().fg(YELLOW)),
            None => Span::styled(
                "  space play/stop · r rec · b/f wind · a arm · ↑↓ level · ? keys · q quit",
                Style::new().fg(FAINT),
            ),
        }
    };

    let lines = vec![Line::raw(""), buttons, Line::from(status)];
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_help(f: &mut Frame) {
    let keys: &[(&str, &str)] = &[
        ("TRANSPORT", ""),
        ("space", "play / stop"),
        ("p", "play (also punches out of record)"),
        ("r", "record (from stop: record+play; while playing: punch in)"),
        ("b  f", "rewind / fast forward (latching, stop with space)"),
        ("0", "return to zero"),
        ("l 1–4", "go to locate point"),
        ("L 1–4", "store locate point"),
        ("", ""),
        ("TRACKS & MIXER", ""),
        ("1–8  ← →", "select track (→ past 8 selects master)"),
        ("↑ ↓", "level ±1 dB   (PgUp/PgDn ±6 dB)"),
        ("z  x  c", "pan left / right / center"),
        ("m  s", "mute / solo"),
        ("a", "arm track: SAFE ↔ READY"),
        ("i  I", "next / previous input channel"),
        ("o", "monitor mode: auto → input → off"),
        ("", ""),
        ("SONG", ""),
        ("u", "undo last take (the file is kept)"),
        ("e", "mix down to mixdown/mixdown-NNN.wav"),
        ("q", "quit (saves everything)"),
    ];
    let lines: Vec<Line> = keys
        .iter()
        .map(|(k, d)| {
            if d.is_empty() {
                Line::from(Span::styled(format!(" {k}"), Style::new().fg(AMBER).add_modifier(Modifier::BOLD)))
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
        .border_style(Style::new().fg(AMBER))
        .title(" keys · any key closes ");
    f.render_widget(Paragraph::new(lines).block(block), rect);
}
