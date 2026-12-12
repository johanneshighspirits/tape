//! Screens shown before a song is open: the first-run question about where songs
//! live, and the song picker (open, create, purge unused takes).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState};
use ratatui::{DefaultTerminal, Frame};
use tape_core::time::counter_parts;
use tape_engine::library::{self, PurgeMethod, SongInfo, format_size};

use crate::config::{default_songs_dir, expand_tilde, tilde};
use crate::ui::{ACCENT, BLUE, DIM, FAINT, GREEN, RED, YELLOW};

type Res<T> = Result<T, String>;

/// What a screen ended with.
pub enum Outcome<T> {
    Done(T),
    Quit,
    /// A dev rebuild was detected (see `--dev-reload`).
    Reload,
}

/// Called while waiting for a key; returns true when a dev rebuild should restart.
pub type ReloadCheck<'a> = &'a mut dyn FnMut() -> bool;

/// Wait for a key press, or None if `reload` fired.
fn read_key(reload: ReloadCheck) -> Res<Option<KeyEvent>> {
    loop {
        if reload() {
            return Ok(None);
        }
        if !event::poll(std::time::Duration::from_millis(250)).map_err(|e| e.to_string())? {
            continue;
        }
        if let Event::Key(key) = event::read().map_err(|e| e.to_string())?
            && key.kind == KeyEventKind::Press
        {
            return Ok(Some(key));
        }
    }
}

fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c')
}

fn title_line(right: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(" TAPE ", Style::new().fg(Color::White).bg(BLUE).add_modifier(Modifier::BOLD)),
        Span::raw("  "),
        Span::styled(right.to_string(), Style::new().fg(ACCENT)),
    ])
}

/// A one-line text field. The cursor is always at the end.
#[derive(Default)]
struct Input(String);

impl Input {
    /// Returns true if the key edited the text.
    fn edit(&mut self, key: &KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => self.0.clear(),
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => self.0.push(c),
            KeyCode::Backspace => {
                self.0.pop();
            }
            _ => return false,
        }
        true
    }

    fn line(&self, prompt: &str) -> Line<'static> {
        Line::from(vec![
            Span::styled(prompt.to_string(), Style::new().fg(DIM)),
            Span::styled(self.0.clone(), Style::new().fg(Color::White).add_modifier(Modifier::BOLD)),
            Span::styled("▏", Style::new().fg(ACCENT)),
        ])
    }
}

// ---------------------------------------------------------------------------
// First run

/// Ask where songs should live and create the folder.
pub fn setup(terminal: &mut DefaultTerminal, reload: ReloadCheck) -> Res<Outcome<PathBuf>> {
    let mut input = Input(tilde(&default_songs_dir()));
    let mut error: Option<String> = None;
    loop {
        terminal.draw(|f| draw_setup(f, &input, error.as_deref())).map_err(|e| e.to_string())?;
        let Some(key) = read_key(reload)? else { return Ok(Outcome::Reload) };
        if is_ctrl_c(&key) || key.code == KeyCode::Esc {
            return Ok(Outcome::Quit);
        }
        if key.code == KeyCode::Enter {
            let text = input.0.trim();
            if text.is_empty() {
                error = Some("Back to the default folder: press enter to use it".into());
                input = Input(tilde(&default_songs_dir()));
                continue;
            }
            let dir = expand_tilde(text);
            let dir = if dir.is_relative() {
                std::env::current_dir().map(|c| c.join(&dir)).unwrap_or(dir)
            } else {
                dir
            };
            match std::fs::create_dir_all(&dir) {
                Ok(()) => return Ok(Outcome::Done(dir)),
                Err(e) => error = Some(format!("Can't use {}: {e}", tilde(&dir))),
            }
        } else if input.edit(&key) {
            error = None;
        }
    }
}

fn draw_setup(f: &mut Frame, input: &Input, error: Option<&str>) {
    let lines = vec![
        title_line("first start"),
        Line::raw(""),
        Line::styled(" Welcome to Tape.", Style::new().add_modifier(Modifier::BOLD)),
        Line::raw(""),
        Line::raw(" Where should your songs be kept? Each song is a folder in here,"),
        Line::raw(" with every take as a plain WAV file."),
        Line::raw(""),
        input.line("   folder  "),
        Line::raw(""),
        match error {
            Some(e) => Line::styled(format!(" {e}"), Style::new().fg(RED)),
            None => Line::styled(
                format!(" The default is {}. You can change it later with --songs-dir.", tilde(&default_songs_dir())),
                Style::new().fg(DIM),
            ),
        },
        Line::raw(""),
        Line::styled(" enter use this folder · type to change it · ctrl-u clear · esc quit", Style::new().fg(DIM)),
    ];
    f.render_widget(Paragraph::new(lines), f.area());
}

// ---------------------------------------------------------------------------
// Song picker

enum Mode {
    Browse,
    NewSong(Input),
    ConfirmPurge(PurgeMethod),
}

struct Picker {
    root: PathBuf,
    songs: Vec<SongInfo>,
    table: TableState,
    mode: Mode,
    status: Option<(String, Color)>,
}

impl Picker {
    fn rescan(&mut self, select: Option<&Path>) {
        let previous = select.map(Path::to_path_buf).or_else(|| self.selected().map(|s| s.dir.clone()));
        match library::list_songs(&self.root) {
            Ok(songs) => self.songs = songs,
            Err(e) => {
                self.songs.clear();
                self.status = Some((format!("Can't read {}: {e}", tilde(&self.root)), RED));
            }
        }
        let index = previous.and_then(|p| self.songs.iter().position(|s| s.dir == p));
        self.table.select(if self.songs.is_empty() { None } else { Some(index.unwrap_or(0)) });
    }

    fn selected(&self) -> Option<&SongInfo> {
        self.table.selected().and_then(|i| self.songs.get(i))
    }

    fn move_by(&mut self, delta: isize) {
        if self.songs.is_empty() {
            return;
        }
        let last = self.songs.len() as isize - 1;
        let i = self.table.selected().unwrap_or(0) as isize + delta;
        self.table.select(Some(i.clamp(0, last) as usize));
    }
}

/// Let the user choose or create a song in `root`. `last` is the song that was
/// just closed, selected again; `message` is shown in the status line (for
/// example why a song failed to open).
pub fn pick(
    terminal: &mut DefaultTerminal,
    root: &Path,
    last: Option<&Path>,
    message: Option<String>,
    reload: ReloadCheck,
) -> Res<Outcome<PathBuf>> {
    let mut p = Picker {
        root: root.to_path_buf(),
        songs: Vec::new(),
        table: TableState::default(),
        mode: Mode::Browse,
        status: message.map(|m| (m, RED)),
    };
    p.rescan(last);
    loop {
        terminal.draw(|f| draw_picker(f, &mut p)).map_err(|e| e.to_string())?;
        let Some(key) = read_key(reload)? else { return Ok(Outcome::Reload) };
        if is_ctrl_c(&key) {
            return Ok(Outcome::Quit);
        }
        let mode = std::mem::replace(&mut p.mode, Mode::Browse);
        match mode {
            Mode::Browse => {
                p.status = None;
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(Outcome::Quit),
                    KeyCode::Up | KeyCode::Char('k') => p.move_by(-1),
                    KeyCode::Down | KeyCode::Char('j') => p.move_by(1),
                    KeyCode::PageUp => p.move_by(-10),
                    KeyCode::PageDown => p.move_by(10),
                    KeyCode::Home => p.move_by(-(p.songs.len() as isize)),
                    KeyCode::End => p.move_by(p.songs.len() as isize),
                    KeyCode::Enter => {
                        if let Some(song) = p.selected() {
                            return Ok(Outcome::Done(song.dir.clone()));
                        }
                    }
                    KeyCode::Char('n') => p.mode = Mode::NewSong(Input::default()),
                    KeyCode::Char('p') => match p.selected() {
                        Some(song) if song.unused.is_empty() => {
                            p.status = Some((format!("{} has no unused takes", song.name), DIM));
                        }
                        Some(song) => p.mode = Mode::ConfirmPurge(library::purge_method(&song.dir)),
                        None => {}
                    },
                    KeyCode::Char('r') => {
                        p.rescan(None);
                        p.status = Some(("Sizes updated".into(), DIM));
                    }
                    _ => {}
                }
            }
            Mode::NewSong(mut input) => match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter => match new_song_dir(root, &input.0) {
                    Ok(dir) => return Ok(Outcome::Done(dir)),
                    Err(e) => {
                        p.status = Some((e, RED));
                        p.mode = Mode::NewSong(input);
                    }
                },
                _ => {
                    if input.edit(&key) {
                        p.status = None;
                    }
                    p.mode = Mode::NewSong(input);
                }
            },
            Mode::ConfirmPurge(method) => {
                if key.code == KeyCode::Char('y')
                    && let Some(song) = p.selected().cloned()
                {
                    let verb = if method == PurgeMethod::Trash { "Moved" } else { "Deleted" };
                    let place = if method == PurgeMethod::Trash { " to the Trash" } else { "" };
                    p.status = Some(match library::purge(&song, method) {
                        Ok((n, bytes)) => (
                            format!("{verb} {} ({}){place} from {}", takes(n), format_size(bytes), song.name),
                            GREEN,
                        ),
                        Err(e) => (format!("Purge of {} stopped: {e}", song.name), RED),
                    });
                    p.rescan(None);
                } else {
                    p.status = Some(("Nothing purged".into(), DIM));
                }
            }
        }
    }
}

fn takes(n: usize) -> String {
    if n == 1 { "1 unused take".into() } else { format!("{n} unused takes") }
}

/// Check a new song name and return its folder.
fn new_song_dir(root: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name for the song".into());
    }
    if name.contains('/') || name.contains(':') || name.starts_with('.') {
        return Err("A song name can't contain / or : or start with a dot".into());
    }
    let dir = root.join(name);
    if dir.exists() {
        return Err(format!("There is already a {name} in {}", tilde(root)));
    }
    Ok(dir)
}

/// "just now", "5 min ago", "3 h ago", "2 days ago", "4 months ago".
fn age(time: Option<SystemTime>) -> String {
    let Some(secs) = time.and_then(|t| SystemTime::now().duration_since(t).ok()).map(|d| d.as_secs()) else {
        return "—".into();
    };
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        86_400..172_800 => "yesterday".into(),
        172_800..5_184_000 => format!("{} days ago", secs / 86_400),
        5_184_000..63_072_000 => format!("{} months ago", secs / 2_592_000),
        _ => format!("{} years ago", secs / 31_536_000),
    }
}

/// Song length as MM:SS (hours added past an hour).
fn length(song: &SongInfo) -> String {
    let (m, s, _) = counter_parts(song.length_frames, song.sample_rate);
    if m >= 60 { format!("{}:{:02}:{s:02}", m / 60, m % 60) } else { format!("{m:02}:{s:02}") }
}

const SIZE_W: u16 = 9;

fn draw_picker(f: &mut Frame, p: &mut Picker) {
    let [title, _, list, _, totals, status, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(f.area());

    f.render_widget(Paragraph::new(title_line(&format!("songs in {}", tilde(&p.root)))), title);
    draw_list(f, list, p);

    let total: u64 = p.songs.iter().map(|s| s.total_bytes).sum();
    let unused: u64 = p.songs.iter().map(|s| s.unused_bytes).sum();
    let count = match p.songs.len() {
        1 => "1 song".to_string(),
        n => format!("{n} songs"),
    };
    let mut parts = vec![Span::styled(format!(" {count} · {}", format_size(total)), Style::new().fg(DIM))];
    if unused > 0 {
        parts.push(Span::styled(" · ", Style::new().fg(DIM)));
        parts.push(Span::styled(format!("{} unused", format_size(unused)), Style::new().fg(YELLOW)));
    }
    f.render_widget(Paragraph::new(Line::from(parts)), totals);

    let status_line = match &p.mode {
        Mode::NewSong(input) => input.line(" new song name  "),
        Mode::ConfirmPurge(method) => {
            let song = p.selected().expect("purge needs a song");
            let what = format!("{} ({})", takes(song.unused.len()), format_size(song.unused_bytes));
            let text = match method {
                PurgeMethod::Trash => format!(" Move {what} from {} to the Trash?", song.name),
                PurgeMethod::Delete => {
                    format!(" Delete {what} from {} for good? This drive has no Trash Tape can use.", song.name)
                }
            };
            Line::from(vec![
                Span::styled(text, Style::new().fg(YELLOW).add_modifier(Modifier::BOLD)),
                Span::styled("  y / n", Style::new().fg(Color::White)),
            ])
        }
        Mode::Browse => match &p.status {
            Some((text, color)) => Line::styled(format!(" {text}"), Style::new().fg(*color)),
            None => Line::raw(""),
        },
    };
    f.render_widget(Paragraph::new(status_line), status);

    let hint = match p.mode {
        Mode::Browse if p.songs.is_empty() => " n new song · q quit",
        Mode::Browse => " ↑↓ choose · enter open · n new song · p purge unused takes · r refresh · q quit",
        Mode::NewSong(_) => " enter create and open · esc cancel",
        Mode::ConfirmPurge(_) => " y purge · any other key cancels",
    };
    f.render_widget(Paragraph::new(Line::styled(hint, Style::new().fg(DIM))), keys);
}

fn draw_list(f: &mut Frame, area: Rect, p: &mut Picker) {
    if p.songs.is_empty() {
        let lines = vec![
            Line::raw(""),
            Line::styled("   No songs here yet.", Style::new().fg(DIM)),
            Line::styled("   Press n to start one.", Style::new().fg(DIM)),
        ];
        f.render_widget(Paragraph::new(lines), area);
        return;
    }
    let header = Row::new(["SONG", "LENGTH", "CHANGED", "SIZE", "UNUSED"].map(|h| {
        let cell = Cell::from(h);
        cell.style(Style::new().fg(FAINT).add_modifier(Modifier::BOLD))
    }));
    let right = |text: String, style: Style| Cell::from(Line::from(text).right_aligned()).style(style);
    let selected = p.table.selected();
    let rows = p.songs.iter().enumerate().map(|(i, s)| {
        // The selected row is white on blue as a whole, like a selected track.
        let on = selected == Some(i);
        let tint = |color: Color| if on { Style::default() } else { Style::new().fg(color) };
        let unused = if s.unused.is_empty() {
            right("—".into(), tint(FAINT))
        } else {
            right(format_size(s.unused_bytes), tint(YELLOW))
        };
        Row::new(vec![
            Cell::from(s.name.clone()),
            right(length(s), tint(DIM)),
            Cell::from(age(s.modified)).style(tint(DIM)),
            right(format_size(s.total_bytes), Style::default()),
            unused,
        ])
    });
    let widths = [
        Constraint::Fill(1),
        Constraint::Length(8),
        Constraint::Length(14),
        Constraint::Length(SIZE_W),
        Constraint::Length(SIZE_W),
    ];
    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(2)
        .highlight_symbol(" ▸ ")
        .highlight_spacing(ratatui::widgets::HighlightSpacing::Always)
        .row_highlight_style(Style::new().fg(Color::White).bg(BLUE).add_modifier(Modifier::BOLD));
    let area = Rect { width: area.width.min(100), ..area };
    f.render_stateful_widget(table, area, &mut p.table);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::time::Duration;

    fn song(name: &str, total: u64, unused: u64) -> SongInfo {
        SongInfo {
            name: name.into(),
            dir: PathBuf::from("/songs").join(name),
            total_bytes: total,
            unused: if unused > 0 { vec![PathBuf::from("x.wav")] } else { vec![] },
            unused_bytes: unused,
            length_frames: 48_000 * 222,
            sample_rate: 48_000,
            modified: Some(SystemTime::now() - Duration::from_secs(7200)),
        }
    }

    #[test]
    fn picker_shows_sizes_and_totals() {
        let mut p = Picker {
            root: PathBuf::from("/songs"),
            songs: vec![song("first-takes", 12_400_000, 3_400_000), song("demo", 98_000_000, 0)],
            table: TableState::default().with_selected(Some(0)),
            mode: Mode::Browse,
            status: None,
        };
        let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        for want in ["first-takes", "03:42", "2 h ago", "12 MB", "3.4 MB", "98 MB", "2 songs · 110 MB", "unused"] {
            assert!(text.contains(want), "missing {want:?}");
        }
        p.mode = Mode::ConfirmPurge(PurgeMethod::Trash);
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Move 1 unused take (3.4 MB) from first-takes to the Trash?"));
        // The selected song is a blue bar across the whole row.
        let buf = term.backend().buffer();
        let y = (0..buf.area.height).find(|&y| (0..buf.area.width).any(|x| buf[(x, y)].symbol() == "▸")).unwrap();
        let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        assert!(row.contains("first-takes"));
        assert!([1, 20, 60].iter().all(|&x| buf[(x, y)].bg == BLUE));
    }

    #[test]
    fn new_song_names_are_checked() {
        let root = std::env::temp_dir();
        assert!(new_song_dir(&root, "  ").is_err());
        assert!(new_song_dir(&root, "a/b").is_err());
        assert!(new_song_dir(&root, ".hidden").is_err());
        assert_eq!(new_song_dir(&root, " my song ").unwrap(), root.join("my song"));
    }
}
