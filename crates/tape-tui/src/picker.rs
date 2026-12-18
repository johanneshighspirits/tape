//! Screens shown before a song is open: the first-run question about where songs
//! live, and the song picker (open, create, import, purge unused takes).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Cell, Clear, Padding, Paragraph, Row, Table, TableState, Wrap};

use crate::screen::Screen;
use tape_core::NUM_TRACKS;
use tape_core::time::counter_parts;
use tape_engine::import::{self, ImportTrack};
use tape_engine::library::{self, PurgeMethod, SongInfo, format_size};

use crate::config::{default_songs_dir, expand_tilde, tilde};
use crate::ui::{GREEN, RED, YELLOW, accent, dim, highlight, keyed_line, keyed_width, lit};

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
        Span::styled(" TEJP ", lit(highlight())),
        Span::raw("  "),
        Span::styled(right.to_string(), Style::new().fg(accent())),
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
            Span::styled(prompt.to_string(), dim()),
            Span::styled(self.0.clone(), Style::new().add_modifier(Modifier::BOLD)),
            Span::styled("▏", Style::new().fg(accent())),
        ])
    }
}

// ---------------------------------------------------------------------------
// First run

/// Ask where songs should live and create the folder.
pub fn setup(terminal: &mut Screen, reload: ReloadCheck) -> Res<Outcome<PathBuf>> {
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
                error = Some("Back to the default folder: press `enter` to use it".into());
                input = Input(tilde(&default_songs_dir()));
                continue;
            }
            let dir = expand_tilde(text);
            let dir =
                if dir.is_relative() { std::env::current_dir().map(|c| c.join(&dir)).unwrap_or(dir) } else { dir };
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
        Line::styled(" Welcome to Tejp.", Style::new().add_modifier(Modifier::BOLD)),
        Line::raw(""),
        Line::raw(" Where should your songs be kept? Each song is a folder in here,"),
        Line::raw(" with every take as a plain WAV file."),
        Line::raw(""),
        input.line("   folder  "),
        Line::raw(""),
        match error {
            Some(e) => keyed_line(&format!(" {e}"), Style::new().fg(RED)),
            None => Line::styled(
                format!(" The default is {}. You can change it later with --songs-dir.", tilde(&default_songs_dir())),
                dim(),
            ),
        },
        Line::raw(""),
        keyed_line(" `enter` use this folder · type to change it · `ctrl-u` clear · `esc` quit", dim()),
    ];
    f.render_widget(Paragraph::new(lines), crate::ui::app_area(f.area()));
}

// ---------------------------------------------------------------------------
// Song picker

enum Mode {
    Browse,
    NewSong(Input),
    /// The selected song's new name.
    Rename(Input),
    /// Files chosen for import, shown with their track names; the input is the
    /// new song's name.
    Import(Vec<ImportTrack>, Input),
    ConfirmPurge(PurgeMethod),
    ConfirmDelete(PurgeMethod),
    /// A shared song was just deleted here: delete it from the share server
    /// too? Its name, and its link as it was.
    ConfirmUnshare(String, crate::share::ShareRecord),
}

struct Picker {
    root: PathBuf,
    songs: Vec<SongInfo>,
    table: TableState,
    mode: Mode,
    status: Option<(String, Color)>,
    /// The Mac's file window is open for an import.
    choosing: bool,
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
/// example why a song failed to open). `rate` is the sample rate for new songs.
pub fn pick(
    terminal: &mut Screen,
    root: &Path,
    last: Option<&Path>,
    message: Option<String>,
    rate: u32,
    reload: ReloadCheck,
) -> Res<Outcome<PathBuf>> {
    // The songs folder gets Tejp's icon too (on its own thread).
    tape_engine::folder_icon::mark(root);
    let mut p = Picker {
        root: root.to_path_buf(),
        songs: Vec::new(),
        table: TableState::default(),
        mode: Mode::Browse,
        status: message.map(|m| (m, RED)),
        choosing: false,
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
                    KeyCode::Char('N') => {
                        if let Some(song) = p.selected() {
                            p.mode = Mode::Rename(Input(song.name.clone()));
                        }
                    }
                    KeyCode::Char('i') => {
                        p.choosing = true;
                        terminal.draw(|f| draw_picker(f, &mut p)).map_err(|e| e.to_string())?;
                        let chosen = choose_import(root);
                        p.choosing = false;
                        match chosen {
                            Ok(Some((tracks, name))) => {
                                p.status = None;
                                p.mode = Mode::Import(tracks, Input(name));
                            }
                            Ok(None) => p.status = Some(("Nothing imported".into(), Color::Reset)),
                            Err(e) => p.status = Some((e, RED)),
                        }
                        // Keys typed while the window was open are not for the picker.
                        while event::poll(std::time::Duration::ZERO).unwrap_or(false) {
                            let _ = event::read();
                        }
                    }
                    KeyCode::Char('p') => match p.selected() {
                        Some(song) if song.unused.is_empty() => {
                            p.status = Some((format!("{} has no unused takes", song.name), Color::Reset));
                        }
                        Some(song) => p.mode = Mode::ConfirmPurge(library::purge_method(&song.dir)),
                        None => {}
                    },
                    KeyCode::Char('d') | KeyCode::Delete | KeyCode::Backspace => {
                        if let Some(song) = p.selected() {
                            p.mode = Mode::ConfirmDelete(library::purge_method(&song.dir));
                        }
                    }
                    KeyCode::Char('r') => {
                        p.rescan(None);
                        p.status = Some(("Sizes updated".into(), Color::Reset));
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
            Mode::Rename(mut input) => match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter => {
                    let Some(song) = p.selected().cloned() else { continue };
                    match rename_song(&song.dir, &input.0) {
                        Ok(Some(dir)) => {
                            p.rescan(Some(&dir));
                            p.status = Some((format!("Renamed {} to {}", song.name, input.0.trim()), GREEN));
                        }
                        Ok(None) => {}
                        Err(e) => {
                            p.status = Some((e, RED));
                            p.mode = Mode::Rename(input);
                        }
                    }
                }
                _ => {
                    if input.edit(&key) {
                        p.status = None;
                    }
                    p.mode = Mode::Rename(input);
                }
            },
            Mode::Import(tracks, mut input) => match key.code {
                KeyCode::Esc => p.status = Some(("Nothing imported".into(), Color::Reset)),
                KeyCode::Enter => match new_song_dir(root, &input.0) {
                    Ok(dir) => {
                        let song_rate = import::song_rate(&tracks, rate);
                        let result = import::import_song(&dir, &tracks, song_rate, |i| {
                            let name = file_name(&tracks[i].file);
                            p.status = Some((format!("Importing {}/{}: {name}…", i + 1, tracks.len()), Color::Reset));
                            let _ = terminal.draw(|f| draw_picker(f, &mut p));
                        });
                        match result {
                            Ok(()) => return Ok(Outcome::Done(dir)),
                            Err(e) => {
                                p.status = Some((format!("Import stopped: {e}"), RED));
                                p.mode = Mode::Import(tracks, input);
                            }
                        }
                    }
                    Err(e) => {
                        p.status = Some((e, RED));
                        p.mode = Mode::Import(tracks, input);
                    }
                },
                _ => {
                    if input.edit(&key) {
                        p.status = None;
                    }
                    p.mode = Mode::Import(tracks, input);
                }
            },
            Mode::ConfirmPurge(method) => {
                if key.code == KeyCode::Char('y')
                    && let Some(song) = p.selected().cloned()
                {
                    let verb = if method == PurgeMethod::Trash { "Moved" } else { "Deleted" };
                    let place = if method == PurgeMethod::Trash { " to the Trash" } else { "" };
                    p.status = Some(match library::purge(&song, method) {
                        Ok((n, bytes)) => {
                            (format!("{verb} {} ({}){place} from {}", takes(n), format_size(bytes), song.name), GREEN)
                        }
                        Err(e) => (format!("Purge of {} stopped: {e}", song.name), RED),
                    });
                    p.rescan(None);
                } else {
                    p.status = Some(("Nothing purged".into(), Color::Reset));
                }
            }
            Mode::ConfirmDelete(method) => {
                if key.code == KeyCode::Char('y')
                    && let Some(song) = p.selected().cloned()
                {
                    // Read before the folder goes: the link is kept in it.
                    let record = crate::share::ShareRecord::load(&song.dir);
                    let deleted = library::delete_song(&song, method);
                    p.status = Some(match &deleted {
                        Ok(()) if method == PurgeMethod::Trash => (format!("Moved {} to the Trash", song.name), GREEN),
                        Ok(()) => (format!("Deleted {}", song.name), GREEN),
                        Err(e) => (format!("Couldn't delete {}: {e}", song.name), RED),
                    });
                    p.rescan(None);
                    if let (Ok(()), Some(record)) = (deleted, record) {
                        p.mode = Mode::ConfirmUnshare(song.name.clone(), record);
                    }
                } else {
                    p.status = Some(("Nothing deleted".into(), Color::Reset));
                }
            }
            Mode::ConfirmUnshare(name, record) => {
                if key.code == KeyCode::Char('y') {
                    p.status = Some((format!("Deleting {name} from the share server…"), Color::Reset));
                    terminal.draw(|f| draw_picker(f, &mut p)).map_err(|e| e.to_string())?;
                    let done = match crate::config::Config::load().share {
                        Some(server) => crate::share::unshare(&server, &record),
                        None => Err("sharing isn't set up on this Mac any more".into()),
                    };
                    p.status = Some(match done {
                        Ok(()) => (format!("Deleted {name} from the share server too"), GREEN),
                        Err(e) => (format!("{name} is still on the share server: {e}"), RED),
                    });
                } else {
                    p.status = Some((format!("{name}'s shared link stays online"), Color::Reset));
                }
            }
        }
    }
}

/// Ask for files to import and check them. Returns the tracks and a name for
/// the song, or None if the user cancelled.
fn choose_import(root: &Path) -> Res<Option<(Vec<ImportTrack>, String)>> {
    let chosen = import::choose_files()?;
    if chosen.is_empty() {
        return Ok(None);
    }
    let files = import::audio_files(&chosen);
    if files.is_empty() {
        return Err("No audio files there (WAV, AIFF, CAF, MP3, M4A or FLAC)".into());
    }
    if files.len() > 2 * NUM_TRACKS {
        return Err(format!("That is {} audio files, and a song has {NUM_TRACKS} tracks", files.len()));
    }
    let tracks = import::prepare(files, crate::app::NAME_MAX)?;
    import::placement(&tracks)?;
    // Named after the folder the stems came from, like "My Song Stems".
    let folder = match chosen.as_slice() {
        [dir] if dir.is_dir() => dir.clone(),
        _ => tracks[0].file.parent().map(Path::to_path_buf).unwrap_or_default(),
    };
    let base = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let base = base.trim_start_matches('.').replace([':', '/'], " ");
    let base = if base.trim().is_empty() { "Imported".to_string() } else { base };
    let name = (1..)
        .map(|n| if n == 1 { base.clone() } else { format!("{base} {n}") })
        .find(|n| !root.join(n).exists())
        .expect("some name is free");
    Ok(Some((tracks, name)))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// What deleting a song does, in words: the folder goes, audio included.
fn delete_question(song: &SongInfo, method: PurgeMethod) -> Vec<Line<'static>> {
    let files = match library::audio_file_count(&song.dir) {
        0 => "no takes recorded yet".to_string(),
        1 => "its 1 audio file".to_string(),
        n => format!("all {n} of its audio files"),
    };
    let size = format_size(song.total_bytes);
    let (question, what, after, color) = match method {
        PurgeMethod::Trash => (
            format!("Move {} to the Trash?", song.name),
            format!("The whole song folder goes, audio included: {files}, mixdowns and exports ({size})."),
            "You can put it back from the Trash in Finder until you empty it.".to_string(),
            YELLOW,
        ),
        PurgeMethod::Delete => (
            format!("Delete {} for good?", song.name),
            format!("The whole song folder is deleted, audio included: {files}, mixdowns and exports ({size})."),
            "This drive has no Trash Tejp can use, so this can't be undone.".to_string(),
            RED,
        ),
    };
    let mut lines = vec![
        Line::styled(question, Style::new().fg(color).add_modifier(Modifier::BOLD)),
        Line::raw(""),
        Line::raw(what),
        Line::styled(after, dim()),
    ];
    if crate::share::ShareRecord::load(&song.dir).is_some() {
        lines.push(Line::styled("It's shared too: Tejp asks about that next.", dim()));
    }
    lines.push(Line::raw(""));
    lines.push(keyed_line("`y` / `n`", Style::new()));
    lines
}

fn takes(n: usize) -> String {
    if n == 1 { "1 unused take".into() } else { format!("{n} unused takes") }
}

/// Check a new song name and return its folder.
pub fn new_song_dir(root: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    check_name(name)?;
    let dir = root.join(name);
    if dir.exists() {
        return Err(format!("There is already a {name} in {}", tilde(root)));
    }
    Ok(dir)
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Type a name for the song".into());
    }
    if name.contains('/') || name.contains(':') || name.starts_with('.') {
        return Err("A song name can't contain / or : or start with a dot".into());
    }
    Ok(())
}

/// Check a new name for the song in `dir` and return its new folder, or
/// None if the name is the same. Only the case may change too ("sun rise" to
/// "Sun Rise"), though the Mac sees those as the same folder.
pub fn renamed_song_dir(dir: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let name = name.trim();
    check_name(name)?;
    let old = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if name == old {
        return Ok(None);
    }
    let root = dir.parent().unwrap_or(dir);
    let new = root.join(name);
    if new.exists() && name.to_lowercase() != old.to_lowercase() {
        return Err(format!("There is already a {name} in {}", tilde(root)));
    }
    Ok(Some(new))
}

/// Rename the song in `dir` to `name`; its new folder, or None if unchanged.
pub fn rename_song(dir: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let Some(new) = renamed_song_dir(dir, name)? else { return Ok(None) };
    std::fs::rename(dir, &new).map_err(|e| format!("Couldn't rename the song: {e}"))?;
    Ok(Some(new))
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
    let hint = match p.mode {
        Mode::Browse if p.songs.is_empty() => " `n` new song · `i` import · `q` quit",
        Mode::Browse => {
            " `↑↓` choose · `enter` open · `n` new song · `N` rename · `i` import · `d` delete · `p` purge unused takes · `r` refresh · `q` quit"
        }
        Mode::NewSong(_) => " `enter` create and open · `esc` cancel",
        Mode::Rename(_) => " `enter` rename · `esc` cancel",
        Mode::Import(..) => " type the song's name · `enter` import and open · `esc` cancel",
        Mode::ConfirmPurge(_) => " `y` purge · any other key cancels",
        Mode::ConfirmDelete(PurgeMethod::Trash) => " `y` move to the Trash · any other key cancels",
        Mode::ConfirmDelete(PurgeMethod::Delete) => " `y` delete for good · any other key cancels",
        Mode::ConfirmUnshare(..) => " `y` delete it from the share server · any other key keeps it online",
    };
    let area = crate::ui::app_area(f.area());
    let hint = wrap_keys(hint, area.width as usize);
    // Questions and text fields go in a box in the middle; the status line is
    // for messages while browsing.
    let status_line = match (&p.mode, &p.status) {
        (Mode::Browse, Some((text, color))) => Line::styled(format!(" {text}"), Style::new().fg(*color)),
        // Nothing else to say: a newer Tejp, if the daily check found one.
        (Mode::Browse, None) => match crate::upgrade::available() {
            Some(v) => keyed_line(
                &format!(" Tejp {v} is out (this is {}): quit and run `tejp upgrade`", crate::upgrade::CURRENT),
                Style::new().fg(GREEN),
            ),
            None => Line::raw(""),
        },
        _ => Line::raw(""),
    };
    let status_rows = (status_line.width() as u16).div_ceil(area.width.max(1)).max(1);
    let [title, _, list, _, totals, status, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(status_rows),
        Constraint::Length(hint.len() as u16),
    ])
    .areas(area);

    f.render_widget(Paragraph::new(title_line(&format!("songs in {}", tilde(&p.root)))), title);
    let box_area = match &p.mode {
        Mode::Import(tracks, _) => draw_import(f, list, tracks, &p.root),
        _ => {
            draw_list(f, list, p);
            list
        }
    };

    let total: u64 = p.songs.iter().map(|s| s.total_bytes).sum();
    let unused: u64 = p.songs.iter().map(|s| s.unused_bytes).sum();
    let count = match p.songs.len() {
        1 => "1 song".to_string(),
        n => format!("{n} songs"),
    };
    let mut parts = vec![Span::styled(format!(" {count} · {}", format_size(total)), dim())];
    if unused > 0 {
        parts.push(Span::styled(" · ", dim()));
        parts.push(Span::styled(format!("{} unused", format_size(unused)), Style::new().fg(YELLOW)));
    }
    f.render_widget(Paragraph::new(Line::from(parts)), totals);

    f.render_widget(Paragraph::new(status_line).wrap(Wrap { trim: false }), status);

    let lines: Vec<Line> = hint.into_iter().map(|l| keyed_line(&l, dim())).collect();
    f.render_widget(Paragraph::new(lines), keys);
    // An error or progress, under the question in the box.
    let note = p.status.as_ref().map(|(text, color)| Line::styled(text.clone(), Style::new().fg(*color)));
    if p.choosing {
        draw_choosing(f, area);
        return;
    }
    match &p.mode {
        Mode::Browse => {}
        Mode::NewSong(input) => {
            let mut lines = vec![input.line("Name  ")];
            lines.extend(note.into_iter().flat_map(|n| [Line::raw(""), n]));
            draw_box(f, box_area, " NEW SONG ", lines, false);
        }
        Mode::Rename(input) => {
            let mut lines = vec![input.line("Name  ")];
            lines.extend(note.into_iter().flat_map(|n| [Line::raw(""), n]));
            draw_box(f, box_area, " RENAME SONG ", lines, false);
        }
        Mode::Import(_, input) => {
            let mut lines = vec![input.line("Song name  ")];
            lines.extend(note.into_iter().flat_map(|n| [Line::raw(""), n]));
            draw_box(f, box_area, " IMPORT ", lines, false);
        }
        Mode::ConfirmPurge(method) => {
            let song = p.selected().expect("purge needs a song");
            let what = format!("{} ({})", takes(song.unused.len()), format_size(song.unused_bytes));
            let question = match method {
                PurgeMethod::Trash => format!("Move {what} from {} to the Trash?", song.name),
                PurgeMethod::Delete => {
                    format!("Delete {what} from {} for good? This drive has no Trash Tejp can use.", song.name)
                }
            };
            let lines = vec![
                Line::styled(question, Style::new().fg(YELLOW).add_modifier(Modifier::BOLD)),
                Line::raw(""),
                keyed_line("`y` / `n`", Style::new()),
            ];
            draw_box(f, box_area, " PURGE ", lines, true);
        }
        Mode::ConfirmDelete(method) => {
            let song = p.selected().expect("delete needs a song");
            draw_box(f, box_area, " DELETE SONG ", delete_question(song, *method), true);
        }
        Mode::ConfirmUnshare(name, record) => {
            let lines = vec![
                Line::styled(
                    format!("Delete {name} from the share server too?"),
                    Style::new().fg(YELLOW).add_modifier(Modifier::BOLD),
                ),
                Line::raw(""),
                Line::raw("Its link stops working, every mix of it there goes,"),
                Line::raw("and it leaves the band page."),
                Line::styled(record.link.clone(), dim()),
                Line::raw(""),
                keyed_line("`y` / `n`", Style::new()),
            ];
            draw_box(f, box_area, " SHARED SONG ", lines, true);
        }
    }
}

/// While the file window is open: a box in the middle saying where to look.
fn draw_choosing(f: &mut Frame, area: Rect) {
    let lines = vec![
        Line::styled("Choose audio files or a folder", Style::new().add_modifier(Modifier::BOLD)),
        Line::raw("in the window that opened."),
        Line::raw(""),
        Line::styled(format!("Up to {NUM_TRACKS} tracks; a stereo file takes two."), dim()),
        Line::styled("Cancel there to come back.", dim()),
    ];
    draw_box(f, area, " IMPORT ", lines, true);
}

/// A box in the middle of `area` with a rounded border like the counter's,
/// for a question or a text field. Long lines wrap.
pub fn draw_box(f: &mut Frame, area: Rect, title: &str, lines: Vec<Line>, centered: bool) {
    const PAD_X: u16 = 3;
    let widest = lines.iter().map(|l| l.width() as u16).max().unwrap_or(0);
    let width = (widest + 2 * PAD_X + 2).clamp(46, 72).min(area.width);
    let inner = width.saturating_sub(2 * PAD_X + 2).max(1);
    let rows: u16 = lines.iter().map(|l| (l.width() as u16).div_ceil(inner).max(1)).sum();
    // Padding above and below only when there is room for it.
    let pad_y = if area.height >= rows + 4 { 1 } else { 0 };
    let height = (rows + 2 + 2 * pad_y).min(area.height);
    let rect = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(highlight()))
        .title(Line::styled(title.to_string(), Style::new().fg(accent())).centered())
        .padding(Padding::new(PAD_X, PAD_X, pad_y, pad_y));
    let mut text = Paragraph::new(lines).wrap(Wrap { trim: false }).block(block);
    if centered {
        text = text.centered();
    }
    f.render_widget(Clear, rect);
    f.render_widget(text, rect);
}

/// Key hints ("`enter` open · `n` new song · …", keys marked as for
/// [`keyed_line`]) as lines of at most `width` characters on screen, broken
/// between hints so a key stays with what it does.
fn wrap_keys(hint: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for part in hint.trim_start().split(" · ") {
        match lines.last_mut() {
            Some(line) if keyed_width(line) + 3 + keyed_width(part) <= width => {
                line.push_str(" · ");
                line.push_str(part);
            }
            _ => lines.push(format!(" {part}")),
        }
    }
    lines
}

/// The files about to be imported: which track each goes on, and how.
/// Returns the space under the table.
fn draw_import(f: &mut Frame, area: Rect, tracks: &[ImportTrack], root: &Path) -> Rect {
    let rate = import::song_rate(tracks, 0);
    let header = Row::new(["TRACK", "NAME", "FILE", "LENGTH", ""].map(|h| {
        let cell = Cell::from(h);
        cell.style(dim().add_modifier(Modifier::BOLD))
    }));
    let at = import::placement(tracks).unwrap_or_default();
    let rows = tracks.iter().enumerate().map(|(i, t)| {
        let secs = t.info.frames / t.info.sample_rate.max(1) as u64;
        let mut notes = Vec::new();
        if t.right.is_some() {
            notes.push("stereo, from two files".to_string());
        } else if t.info.channels == 2 {
            notes.push("stereo".to_string());
        } else if t.info.channels > 2 {
            notes.push(format!("{} channels → mono", t.info.channels));
        }
        if rate == 0 {
            notes.push(format!("{} kHz", t.info.sample_rate as f32 / 1000.0));
        }
        if t.pan != 0.0 {
            notes.push(if t.pan < 0.0 { "panned left" } else { "panned right" }.to_string());
        }
        Row::new(vec![
            Cell::from(
                Line::from(match at.get(i) {
                    Some(&n) if t.stereo() => format!("{} + {}", n + 1, n + 2),
                    Some(&n) => format!("{}", n + 1),
                    None => "–".into(),
                })
                .right_aligned(),
            ),
            Cell::from(t.name.clone()).style(Style::new().add_modifier(Modifier::BOLD)),
            Cell::from(match &t.right {
                Some(r) => format!("{} + {}", file_name(&t.file), file_name(r)),
                None => file_name(&t.file),
            }),
            Cell::from(Line::from(format!("{:02}:{:02}", secs / 60, secs % 60)).right_aligned()).style(dim()),
            Cell::from(notes.join(", ")).style(Style::new().fg(YELLOW)),
        ])
    });
    let widths = [
        Constraint::Length(5),
        Constraint::Length(crate::app::NAME_MAX as u16 + 1),
        Constraint::Fill(1),
        Constraint::Length(6),
        Constraint::Fill(1),
    ];
    let [intro, _, table, below] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(tracks.len() as u16 + 1),
        Constraint::Fill(1),
    ])
    .areas(area);
    let what = if tracks.len() == 1 { "1 file".to_string() } else { format!("{} files", tracks.len()) };
    let how = if rate == 0 { "converted to the new-song rate" } else { "kept at their own rate" };
    let text = format!("Import {what} as a new song in {} ({how}).", tilde(root));
    let intro = Rect { x: intro.x + 3, width: intro.width.min(100).saturating_sub(3), ..intro };
    f.render_widget(Paragraph::new(Line::styled(text, dim())).wrap(Wrap { trim: true }), intro);
    let table_area = Rect { x: table.x + 1, width: table.width.min(100).saturating_sub(1), ..table };
    f.render_widget(Table::new(rows, widths).header(header).column_spacing(2), table_area);
    below
}

fn draw_list(f: &mut Frame, area: Rect, p: &mut Picker) {
    if p.songs.is_empty() {
        let lines = vec![
            Line::raw(""),
            Line::styled("   No songs here yet.", dim()),
            Line::styled("   Press n to start one, or i to import stems from another program.", dim()),
        ];
        f.render_widget(Paragraph::new(lines), area);
        return;
    }
    let header = Row::new(["SONG", "LENGTH", "CHANGED", "SIZE", "UNUSED"].map(|h| {
        let cell = Cell::from(h);
        cell.style(dim().add_modifier(Modifier::BOLD))
    }));
    let right = |text: String, style: Style| Cell::from(Line::from(text).right_aligned()).style(style);
    let selected = p.table.selected();
    let rows = p.songs.iter().enumerate().map(|(i, s)| {
        // The selected row is white on blue as a whole, like a selected track.
        let on = selected == Some(i);
        let tint = |style: Style| if on { Style::default() } else { style };
        let unused = if s.unused.is_empty() {
            right("—".into(), tint(dim()))
        } else {
            right(format_size(s.unused_bytes), tint(Style::new().fg(YELLOW)))
        };
        Row::new(vec![
            Cell::from(s.name.clone()),
            right(length(s), tint(dim())),
            Cell::from(age(s.modified)).style(tint(dim())),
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
        .row_highlight_style(lit(highlight()));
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
            choosing: false,
        };
        let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        for want in ["first-takes", "03:42", "2 h ago", "12 MB", "3.4 MB", "98 MB", "2 songs · 110 MB", "unused"] {
            assert!(text.contains(want), "missing {want:?}");
        }
        // Keys in the hints are bold, and their marks never show.
        assert!(!text.contains('`'));
        let buf = term.backend().buffer();
        let (w, h) = (buf.area.width, buf.area.height);
        let y =
            (0..h).find(|&y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>().contains("enter open")).unwrap();
        let row: String = (0..w).map(|x| buf[(x, y)].symbol()).collect();
        let x = row[..row.find("enter open").unwrap()].chars().count() as u16;
        assert!(buf[(x, y)].modifier.contains(Modifier::BOLD), "enter");
        assert!(!buf[(x + 6, y)].modifier.contains(Modifier::BOLD), "open");
        // The selected song is a blue bar across the whole row (reverse video,
        // so the theme's blue).
        let buf = term.backend().buffer();
        let y = (0..buf.area.height).find(|&y| (0..buf.area.width).any(|x| buf[(x, y)].symbol() == "▸")).unwrap();
        let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        assert!(row.contains("first-takes"));
        assert!(
            [1, 20, 60]
                .iter()
                .all(|&x| buf[(x, y)].fg == highlight() && buf[(x, y)].modifier.contains(Modifier::REVERSED))
        );
        p.mode = Mode::ConfirmPurge(PurgeMethod::Trash);
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Move 1 unused take (3.4 MB) from first-takes to the Trash?"));
    }

    #[test]
    fn import_shows_each_file_on_its_track() {
        use tape_engine::import::AudioInfo;
        let track = |file: &str, name: &str, channels| ImportTrack {
            file: PathBuf::from(format!("/stems/{file}")),
            right: None,
            name: name.into(),
            pan: 0.0,
            info: AudioInfo { sample_rate: 44_100, channels, frames: 44_100 * 200 },
        };
        let tracks = vec![track("Song_01_Kick.wav", "Kick", 1), track("Song_02_Lead Vocal.wav", "LdVox", 2)];
        let mut p = Picker {
            root: PathBuf::from("/songs"),
            songs: Vec::new(),
            table: TableState::default(),
            mode: Mode::Import(tracks, Input("Song Stems".into())),
            status: None,
            choosing: false,
        };
        p.choosing = true;
        let mut term = Terminal::new(TestBackend::new(100, 16)).unwrap();
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("╭─") && text.contains("Choose audio files or a folder"));
        p.choosing = false;
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        for want in [
            "Import 2 files",
            "kept at their own rate",
            "LdVox",
            "Song_02_Lead Vocal.wav",
            "03:20",
            "3 + 4",
            "stereo",
            "Song name  Song Stems",
            "IMPORT",
        ] {
            assert!(text.contains(want), "missing {want:?}");
        }
    }

    #[test]
    fn key_hints_wrap_between_hints() {
        let lines = wrap_keys(" ↑↓ choose · enter open · n new song · i import", 26);
        assert_eq!(lines, [" ↑↓ choose · enter open", " n new song · i import"]);
    }

    #[test]
    fn delete_explains_that_the_audio_goes_too() {
        let mut p = Picker {
            root: PathBuf::from("/songs"),
            songs: vec![song("demo", 98_000_000, 0)],
            table: TableState::default().with_selected(Some(0)),
            mode: Mode::ConfirmDelete(PurgeMethod::Trash),
            status: None,
            choosing: false,
        };
        let mut term = Terminal::new(TestBackend::new(90, 20)).unwrap();
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        for want in ["DELETE SONG", "Move demo to the Trash?", "audio", "98 MB", "put it back", "y / n"] {
            assert!(text.contains(want), "missing {want:?}");
        }
        p.mode = Mode::ConfirmDelete(PurgeMethod::Delete);
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        for want in ["Delete demo for good?", "can't be undone", "y delete for good"] {
            assert!(text.contains(want), "missing {want:?}");
        }
    }

    #[test]
    fn a_deleted_shared_song_asks_about_its_link() {
        let record = crate::share::ShareRecord {
            server: "https://s".into(),
            id: "i".into(),
            link: "https://s/s/i".into(),
            password: "p".into(),
            band: None,
            mix: None,
        };
        let mut p = Picker {
            root: PathBuf::from("/songs"),
            songs: vec![],
            table: TableState::default(),
            mode: Mode::ConfirmUnshare("demo".into(), record),
            status: None,
            choosing: false,
        };
        let mut term = Terminal::new(TestBackend::new(90, 20)).unwrap();
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        for want in ["SHARED SONG", "Delete demo from the share server too?", "https://s/s/i", "keeps it online"] {
            assert!(text.contains(want), "missing {want:?}");
        }
    }

    #[test]
    fn new_song_names_are_checked() {
        let root = std::env::temp_dir();
        assert!(new_song_dir(&root, "  ").is_err());
        assert!(new_song_dir(&root, "a/b").is_err());
        assert!(new_song_dir(&root, ".hidden").is_err());
        assert_eq!(new_song_dir(&root, " my song ").unwrap(), root.join("my song"));
    }

    #[test]
    fn songs_are_renamed_with_their_folder() {
        let root = std::env::temp_dir().join(format!("tape-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sun rise/audio")).unwrap();
        std::fs::create_dir_all(root.join("Taken")).unwrap();
        let song = root.join("sun rise");
        assert_eq!(renamed_song_dir(&song, " sun rise ").unwrap(), None, "the same name changes nothing");
        assert!(renamed_song_dir(&song, "Taken").unwrap_err().contains("already"));
        assert!(renamed_song_dir(&song, "a:b").is_err());

        // Only the case: the Mac's disks see the same folder, which is fine.
        let cased = rename_song(&song, "Sun Rise").unwrap().unwrap();
        assert_eq!(cased, root.join("Sun Rise"));
        let names: Vec<_> = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(names.contains(&"Sun Rise".into()), "{names:?}");

        let moved = rename_song(&cased, "Sunset").unwrap().unwrap();
        assert!(moved.join("audio").is_dir() && !cased.exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
