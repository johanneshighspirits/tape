//! Screens shown before a song is open: the first-run question about where songs
//! live, and the song picker (open, create, import, purge unused takes).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ratatui::Frame;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Cell, Clear, Padding, Paragraph, Row, Table, TableState, Wrap};

use crate::hints::{Group, columns};
use crate::screen::{self as event, Screen};
use crate::share::ShareRecord;
use crate::song_share::{Counting, SongShare};
use tape_core::NUM_TRACKS;
use tape_core::time::counter_parts;
use tape_engine::album;
use tape_engine::import::{self, ImportTrack};
use tape_engine::library::{self, PurgeMethod, SongInfo, format_size};

use crate::config::{Config, default_songs_dir, expand_tilde, tilde};
use crate::ui::{GREEN, RED, YELLOW, accent, dim, highlight, keyed_line, lit};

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

/// ctrl-w: erase the last word, or the song after its album ("revolver/tax"
/// to "revolver/"), then the album.
pub fn erase_word(text: &mut String) {
    let kept = text.trim_end_matches([' ', '/']);
    let at = kept.rfind([' ', '/']).map_or(0, |i| i + 1);
    text.truncate(at);
}

/// A one-line text field. The cursor is always at the end.
#[derive(Default)]
struct Input(String);

impl Input {
    /// Returns true if the key edited the text.
    fn edit(&mut self, key: &KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => self.0.clear(),
            KeyCode::Char('w') if key.modifiers.contains(KeyModifiers::CONTROL) => erase_word(&mut self.0),
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => self.0.push(c),
            KeyCode::Backspace => {
                self.0.pop();
            }
            _ => return false,
        }
        true
    }

    /// As `edit`, for a song's name: tab completes the album.
    fn edit_name(&mut self, key: &KeyEvent, albums: &[String]) -> bool {
        if key.code != KeyCode::Tab {
            return self.edit(key);
        }
        let done = album::complete(&self.0, albums);
        let changed = done.is_some();
        self.0 = done.unwrap_or(std::mem::take(&mut self.0));
        changed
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
    ];
    let mut lines = lines;
    let area = crate::ui::app_area(f.area());
    let keys =
        vec![vec![("type", "to change it"), ("ctrl-u", "clear")], vec![("enter", "use this folder"), ("esc", "quit")]];
    lines.extend(columns(keys, 1, area.width as usize, dim()));
    f.render_widget(Paragraph::new(lines), area);
}

// ---------------------------------------------------------------------------
// Song picker

#[derive(Default)]
enum Mode {
    #[default]
    Browse,
    /// `/`: only the songs whose name has these words, until esc.
    Filter(Input),
    /// The selected song's new name, with its album ("album/song").
    Rename(Input),
    /// The selected album's new name.
    RenameAlbum(Input),
    /// Moving the selected song: the album typed so far, and the chosen line
    /// of [`Picker::targets`].
    Move(Input, usize),
    /// Files chosen for import, shown with their track names; the input is the
    /// new song's name.
    Import(Vec<ImportTrack>, Input),
    ConfirmPurge(PurgeMethod),
    ConfirmDelete(PurgeMethod),
    /// A shared song was just deleted here: delete it from the share server
    /// too? Its name, and its link as it was.
    ConfirmUnshare(String, ShareRecord),
}

/// A line of the song list.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Album(String),
    /// A song, by its place in `songs`; in an open album, whether it is the
    /// last one there.
    Song(usize, Option<bool>),
}

/// Where a song can be moved.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    Album(String),
    NewAlbum(String),
    /// The songs folder itself.
    NoAlbum,
}

#[derive(Default)]
struct Picker {
    root: PathBuf,
    songs: Vec<SongInfo>,
    /// The albums shown with their songs.
    open: HashSet<String>,
    /// What is on the lines, for the albums open now or the words after `/`.
    items: Vec<Item>,
    table: TableState,
    mode: Mode,
    status: Option<(String, Color)>,
    /// The Mac's file window is open for an import.
    choosing: bool,
    /// The shared songs' links, by song folder.
    shared: HashMap<PathBuf, ShareRecord>,
    /// Their mixes being counted on the share server.
    counting: Option<Counting>,
    /// The share panel, while open.
    share: Option<SongShare>,
}

impl Picker {
    fn new(root: &Path, open: HashSet<String>) -> Self {
        Picker { root: root.to_path_buf(), open, ..Default::default() }
    }

    /// Read the songs folder again. `select` is the song to put the cursor on
    /// (its album opens); without one the cursor stays.
    fn rescan(&mut self, select: Option<&Path>) {
        let kept = self.selected().map(|s| s.dir.clone());
        let album = self.selected_album().map(str::to_string);
        match library::list_songs(&self.root) {
            Ok(songs) => self.songs = songs,
            Err(e) => {
                self.songs.clear();
                self.status = Some((format!("Can't read {}: {e}", tilde(&self.root)), RED));
            }
        }
        self.read_shared();
        let at = self.table.selected().unwrap_or(0);
        if let Some(album) = select.and_then(|dir| album::album_of(&self.root, dir)) {
            self.open.insert(album);
        }
        self.lay_out("");
        let found = match (select.or(kept.as_deref()), album) {
            (Some(dir), _) => self.line_of(dir),
            (None, Some(album)) => self.items.iter().position(|i| *i == Item::Album(album.clone())),
            (None, None) => None,
        };
        // A deleted song leaves the cursor where it was.
        self.put_cursor(found.unwrap_or(if select.is_some() { 0 } else { at }));
    }

    fn read_shared(&mut self) {
        self.shared = self.songs.iter().filter_map(|s| Some((s.dir.clone(), ShareRecord::load(&s.dir)?))).collect();
    }

    /// Ask the share server how many mixes the shared songs have.
    fn count_mixes(&mut self, cfg: &Config) {
        self.counting = cfg.share.as_ref().and_then(|server| Counting::start(server, self.shared.values()));
    }

    /// Something is under way that a key press doesn't bring on.
    fn waiting(&self) -> bool {
        self.share.is_some() || self.counting.is_some()
    }

    /// See to what is under way: the share panel's mix and upload, the count.
    fn poll(&mut self, cfg: &mut Config) {
        if self.share.as_mut().is_some_and(|s| s.poll(cfg)) {
            // The link, and the size: the mix is kept in the song's folder.
            self.rescan(None);
        }
        match self.counting.as_ref().map(Counting::poll) {
            Some(Ok(Some(counts))) => {
                self.counting = None;
                self.counted(&counts);
            }
            Some(Err(())) => self.counting = None,
            Some(Ok(None)) | None => {}
        }
    }

    /// The server's counts, by song id. They are kept with the songs' links,
    /// to show at once next time.
    fn counted(&mut self, counts: &HashMap<String, u32>) {
        for (dir, record) in &mut self.shared {
            // As it is now: it may have been shared again since the question.
            let now = ShareRecord::load(dir).filter(|r| r.id == record.id);
            if let (Some(mut now), Some(&n)) = (now, counts.get(&record.id))
                && now.mixes != Some(n)
            {
                now.mixes = Some(n);
                let _ = now.save(dir);
                *record = now;
            }
        }
    }

    /// Work out the lines: albums and songs, last changed first, an album
    /// where its last changed song would be; or only the songs that have
    /// every word of `filter` in their whole name.
    fn lay_out(&mut self, filter: &str) {
        let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
        self.items.clear();
        if !words.is_empty() {
            let fits = |s: &SongInfo| {
                let name = whole_name(s).to_lowercase();
                words.iter().all(|w| name.contains(w))
            };
            self.items = (0..self.songs.len()).filter(|&i| fits(&self.songs[i])).map(|i| Item::Song(i, None)).collect();
            return;
        }
        let mut seen = HashSet::new();
        for (i, song) in self.songs.iter().enumerate() {
            let Some(album) = &song.album else {
                self.items.push(Item::Song(i, None));
                continue;
            };
            if !seen.insert(album) {
                continue;
            }
            self.items.push(Item::Album(album.clone()));
            if self.open.contains(album) {
                let inside: Vec<usize> =
                    (0..self.songs.len()).filter(|&j| self.songs[j].album.as_ref() == Some(album)).collect();
                self.items.extend(inside.iter().map(|&j| Item::Song(j, Some(Some(&j) == inside.last()))));
            }
        }
    }

    fn put_cursor(&mut self, line: usize) {
        self.table.select((!self.items.is_empty()).then(|| line.min(self.items.len() - 1)));
    }

    fn line_of(&self, dir: &Path) -> Option<usize> {
        self.items.iter().position(|i| matches!(i, Item::Song(s, _) if self.songs[*s].dir == dir))
    }

    fn item(&self) -> Option<&Item> {
        self.table.selected().and_then(|i| self.items.get(i))
    }

    fn selected(&self) -> Option<&SongInfo> {
        match self.item()? {
            Item::Song(i, _) => self.songs.get(*i),
            Item::Album(_) => None,
        }
    }

    fn selected_album(&self) -> Option<&str> {
        match self.item()? {
            Item::Album(name) => Some(name),
            Item::Song(..) => None,
        }
    }

    /// The album the cursor is on or in: where a new song goes.
    fn here(&self) -> Option<&str> {
        self.selected_album().or_else(|| self.selected()?.album.as_deref())
    }

    fn songs_in<'a>(&'a self, album: &'a str) -> impl Iterator<Item = &'a SongInfo> {
        self.songs.iter().filter(move |s| s.album.as_deref() == Some(album))
    }

    /// The albums, last changed first.
    fn albums(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.songs.iter().filter_map(|s| s.album.clone()).filter(|a| seen.insert(a.clone())).collect()
    }

    /// Open or close an album and put the cursor on it.
    fn set_open(&mut self, album: &str, open: bool) {
        if open {
            self.open.insert(album.to_string());
        } else {
            self.open.remove(album);
        }
        self.lay_out("");
        let line = self.items.iter().position(|i| *i == Item::Album(album.to_string()));
        self.put_cursor(line.unwrap_or(0));
    }

    /// Show only the songs with these words, the cursor on the first.
    fn filter(&mut self, words: &str) {
        self.lay_out(words);
        self.put_cursor(0);
    }

    /// Back to the whole list, the cursor on the song it was on.
    fn end_filter(&mut self) {
        let dir = self.selected().map(|s| s.dir.clone());
        if let Some(album) = self.selected().and_then(|s| s.album.clone()) {
            self.open.insert(album);
        }
        self.lay_out("");
        self.put_cursor(dir.and_then(|d| self.line_of(&d)).unwrap_or(0));
    }

    /// Where the selected song can go, for the album typed so far: the albums
    /// that fit, a new one, and out of the one it is in.
    fn targets(&self, typed: &str) -> Vec<Target> {
        let typed = typed.trim().trim_end_matches('/').trim_end();
        let lower = typed.to_lowercase();
        let current = self.selected().and_then(|s| s.album.clone());
        let albums = self.albums();
        let mut out: Vec<Target> = albums
            .iter()
            .filter(|a| Some(*a) != current.as_ref() && a.to_lowercase().contains(&lower))
            .map(|a| Target::Album(a.clone()))
            .collect();
        if !typed.is_empty() && !albums.iter().any(|a| a.to_lowercase() == lower) {
            out.push(Target::NewAlbum(typed.to_string()));
        }
        if typed.is_empty() && current.is_some() {
            out.push(Target::NoAlbum);
        }
        out
    }

    fn move_by(&mut self, delta: isize) {
        if self.items.is_empty() {
            return;
        }
        let last = self.items.len() as isize - 1;
        let i = self.table.selected().unwrap_or(0) as isize + delta;
        self.table.select(Some(i.clamp(0, last) as usize));
    }

    /// The keys that move the cursor, as in vim and less. True if `key` did.
    fn navigate(&mut self, key: &KeyEvent) -> bool {
        let all = self.items.len() as isize;
        match key.code {
            KeyCode::Char('d') if ctrl(key) => self.move_by(10),
            KeyCode::Char('u') if ctrl(key) => self.move_by(-10),
            KeyCode::Char('n') if ctrl(key) => self.move_by(1),
            KeyCode::Char('p') if ctrl(key) => self.move_by(-1),
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::PageUp => self.move_by(-10),
            KeyCode::PageDown => self.move_by(10),
            KeyCode::Home | KeyCode::Char('g') => self.move_by(-all),
            KeyCode::End | KeyCode::Char('G') => self.move_by(all),
            // → opens an album, then goes in; ← goes up to it, then closes it.
            KeyCode::Right | KeyCode::Char('l') => match self.selected_album().map(str::to_string) {
                Some(album) if self.open.contains(&album) => self.move_by(1),
                Some(album) => self.set_open(&album, true),
                None => {}
            },
            KeyCode::Left | KeyCode::Char('h') => {
                if let Some(album) = self.selected_album().map(str::to_string) {
                    self.set_open(&album, false);
                } else if let Some(album) = self.here().map(str::to_string) {
                    let line = self.items.iter().position(|i| *i == Item::Album(album.clone()));
                    self.put_cursor(line.unwrap_or(0));
                }
            }
            _ => return false,
        }
        true
    }

    /// Give the selected song the name `typed`, which may move it to another
    /// album. Err says why not.
    fn rename_selected(&mut self, typed: &str) -> Result<(), String> {
        let Some(song) = self.selected().cloned() else { return Ok(()) };
        let Some(dir) = album::renamed_song_dir(&self.root, &song.dir, typed)? else { return Ok(()) };
        album::move_song(&self.root, &song.dir, &dir).map_err(|e| format!("Couldn't rename the song: {e}"))?;
        let to = album::album_of(&self.root, &dir);
        let name = album::full_name(&self.root, &dir);
        self.status = Some((
            match to {
                _ if to == song.album => format!("Renamed {} to {}", song.name, file_name(&dir)),
                Some(_) => format!("Moved {} to {name}", whole_name(&song)),
                None => format!("Moved {} out of its album: {name}", whole_name(&song)),
            },
            GREEN,
        ));
        self.rescan(Some(&dir));
        Ok(())
    }
}

fn ctrl(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
}

/// "revolver/taxman", or "taxman" outside albums.
fn whole_name(song: &SongInfo) -> String {
    match &song.album {
        Some(album) => format!("{album}/{}", song.name),
        None => song.name.clone(),
    }
}

/// Let the user choose or create a song in `root`. `last` is the song that was
/// just closed, selected again; `message` is shown in the status line (for
/// example why a song failed to open). `rate` is the sample rate for new songs.
/// `open_albums` are the albums shown open, kept from one time to the next.
#[allow(clippy::too_many_arguments)]
pub fn pick(
    terminal: &mut Screen,
    root: &Path,
    last: Option<&Path>,
    message: Option<String>,
    rate: u32,
    reload: ReloadCheck,
    open_albums: &mut HashSet<String>,
    cfg: &mut Config,
) -> Res<Outcome<PathBuf>> {
    let mut p = Picker::new(root, std::mem::take(open_albums));
    p.status = message.map(|m| (m, RED));
    let outcome = run(terminal, &mut p, last, rate, reload, cfg);
    *open_albums = p.open;
    outcome
}

fn run(
    terminal: &mut Screen,
    p: &mut Picker,
    last: Option<&Path>,
    rate: u32,
    reload: ReloadCheck,
    cfg: &mut Config,
) -> Res<Outcome<PathBuf>> {
    let root = &p.root.clone();
    // The songs folder gets Tejp's icon too (on its own thread).
    tape_engine::folder_icon::mark(root);
    p.rescan(last);
    p.count_mixes(cfg);
    loop {
        terminal.draw(|f| draw_picker(f, p)).map_err(|e| e.to_string())?;
        let mut pressed = None;
        while p.waiting() && pressed.is_none() {
            if event::poll(Duration::from_millis(100)).map_err(|e| e.to_string())?
                && let Event::Key(key) = event::read().map_err(|e| e.to_string())?
                && key.kind == KeyEventKind::Press
            {
                pressed = Some(key);
            }
            p.poll(cfg);
            terminal.draw(|f| draw_picker(f, p)).map_err(|e| e.to_string())?;
            // No restart for a dev rebuild in the middle of an upload.
            if p.share.is_none() && reload() {
                return Ok(Outcome::Reload);
            }
        }
        let key = match pressed {
            Some(key) => Some(key),
            None => read_key(reload)?,
        };
        let Some(key) = key else { return Ok(Outcome::Reload) };
        if is_ctrl_c(&key) {
            return Ok(Outcome::Quit);
        }
        if let Some(share) = &mut p.share {
            match &cfg.share {
                Some(server) => share.key(key, server),
                None => share.view = None,
            }
            if share.view.is_none() {
                p.share = None;
            }
            continue;
        }
        let mode = std::mem::replace(&mut p.mode, Mode::Browse);
        match mode {
            Mode::Browse => {
                p.status = None;
                if p.navigate(&key) || ctrl(&key) {
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(Outcome::Quit),
                    KeyCode::Enter => {
                        if let Some(song) = p.selected() {
                            return Ok(Outcome::Done(song.dir.clone()));
                        }
                        if let Some(album) = p.selected_album().map(str::to_string) {
                            let open = !p.open.contains(&album);
                            p.set_open(&album, open);
                        }
                    }
                    KeyCode::Char('/') => p.mode = Mode::Filter(Input::default()),
                    // Straight to the tape, in the album the cursor is in: it
                    // is named after its first take.
                    KeyCode::Char('n') => {
                        let dir = p.here().map_or(root.clone(), |a| root.join(a));
                        return Ok(Outcome::Done(crate::untitled_dir(&dir)));
                    }
                    KeyCode::Char('N') => {
                        if let Some(song) = p.selected() {
                            p.mode = Mode::Rename(Input(whole_name(song)));
                        } else if let Some(album) = p.selected_album() {
                            p.mode = Mode::RenameAlbum(Input(album.to_string()));
                        }
                    }
                    KeyCode::Char('m') => match p.item() {
                        Some(Item::Song(..)) => p.mode = Mode::Move(Input::default(), 0),
                        Some(Item::Album(_)) => {
                            p.status = Some(("Songs move, not albums: choose a song".into(), Color::Reset))
                        }
                        None => {}
                    },
                    KeyCode::Char('p' | 'd' | 's') | KeyCode::Delete | KeyCode::Backspace
                        if p.selected_album().is_some() =>
                    {
                        p.status = Some((
                            "That's for one song at a time: open the album and choose a song".into(),
                            Color::Reset,
                        ));
                    }
                    KeyCode::Char('i') => {
                        p.choosing = true;
                        terminal.draw(|f| draw_picker(f, p)).map_err(|e| e.to_string())?;
                        let chosen = choose_import(root, p.here());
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
                    // The share panel, as e s in the song.
                    KeyCode::Char('s') => match (p.selected(), &cfg.share) {
                        (Some(song), Some(server)) => {
                            p.share = Some(SongShare::new(song.dir.clone(), song.name.clone(), server));
                        }
                        (Some(_), None) => {
                            p.status = Some((
                                "Set up sharing first: run tejp --share-server <your server's address>".into(),
                                Color::Reset,
                            ));
                        }
                        (None, _) => {}
                    },
                    KeyCode::Char('r') => {
                        p.rescan(None);
                        p.count_mixes(cfg);
                        p.status = Some(("Sizes updated".into(), Color::Reset));
                    }
                    _ => {}
                }
            }
            Mode::Filter(mut input) => match key.code {
                KeyCode::Esc => p.end_filter(),
                KeyCode::Enter => match p.selected() {
                    Some(song) => return Ok(Outcome::Done(song.dir.clone())),
                    None => p.mode = Mode::Filter(input),
                },
                // Every letter is typed; the arrows, and ctrl-n and ctrl-p, move.
                _ => {
                    if input.edit(&key) {
                        p.filter(&input.0);
                    } else if !matches!(key.code, KeyCode::Left | KeyCode::Right) {
                        p.navigate(&key);
                    }
                    p.mode = Mode::Filter(input);
                }
            },
            Mode::Rename(mut input) => match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter => {
                    if let Err(e) = p.rename_selected(&input.0) {
                        p.status = Some((e, RED));
                        p.mode = Mode::Rename(input);
                    }
                }
                _ => {
                    if input.edit_name(&key, &p.albums()) {
                        p.status = None;
                    }
                    p.mode = Mode::Rename(input);
                }
            },
            Mode::RenameAlbum(mut input) => match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter => {
                    let Some(old) = p.selected_album().map(str::to_string) else { continue };
                    match album::rename_album(root, &old, &input.0) {
                        Ok(Some(new)) => {
                            let was_open = p.open.remove(&old);
                            p.rescan(None);
                            p.set_open(&new, was_open);
                            p.status = Some((format!("Renamed {old} to {new}"), GREEN));
                        }
                        Ok(None) => {}
                        Err(e) => {
                            p.status = Some((e, RED));
                            p.mode = Mode::RenameAlbum(input);
                        }
                    }
                }
                _ => {
                    if input.edit(&key) {
                        p.status = None;
                    }
                    p.mode = Mode::RenameAlbum(input);
                }
            },
            Mode::Move(mut input, at) => {
                let targets = p.targets(&input.0);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Enter => {
                        let name = p.selected().map(|s| s.name.clone()).unwrap_or_default();
                        let typed = match targets.get(at) {
                            Some(Target::Album(album) | Target::NewAlbum(album)) => format!("{album}/{name}"),
                            Some(Target::NoAlbum) => name,
                            None => {
                                p.mode = Mode::Move(input, at);
                                continue;
                            }
                        };
                        if let Err(e) = p.rename_selected(&typed) {
                            p.status = Some((e, RED));
                            p.mode = Mode::Move(input, at);
                        }
                    }
                    KeyCode::Up => p.mode = Mode::Move(input, at.saturating_sub(1)),
                    KeyCode::Down => p.mode = Mode::Move(input, (at + 1).min(targets.len().saturating_sub(1))),
                    KeyCode::Char('p') if ctrl(&key) => p.mode = Mode::Move(input, at.saturating_sub(1)),
                    KeyCode::Char('n') if ctrl(&key) => {
                        p.mode = Mode::Move(input, (at + 1).min(targets.len().saturating_sub(1)))
                    }
                    _ => {
                        let edited = input.edit_name(&key, &p.albums());
                        if edited {
                            p.status = None;
                        }
                        p.mode = Mode::Move(input, if edited { 0 } else { at });
                    }
                }
            }
            Mode::Import(tracks, mut input) => match key.code {
                KeyCode::Esc => p.status = Some(("Nothing imported".into(), Color::Reset)),
                KeyCode::Enter => match album::new_song_dir(root, &input.0) {
                    Ok(dir) => {
                        let song_rate = import::song_rate(&tracks, rate);
                        let result = import::import_song(&dir, &tracks, song_rate, |i| {
                            let name = file_name(&tracks[i].file);
                            p.status = Some((format!("Importing {}/{}: {name}…", i + 1, tracks.len()), Color::Reset));
                            let _ = terminal.draw(|f| draw_picker(f, p));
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
                    if input.edit_name(&key, &p.albums()) {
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
                    let record = ShareRecord::load(&song.dir);
                    let deleted = library::delete_song(&song, method);
                    if deleted.is_ok() {
                        // An album goes with its last song.
                        album::remove_if_empty(root, song.dir.parent());
                    }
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
                    terminal.draw(|f| draw_picker(f, p)).map_err(|e| e.to_string())?;
                    let done = match Config::load().share {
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
/// the song (in `album`, if any), or None if the user cancelled.
fn choose_import(root: &Path, album: Option<&str>) -> Res<Option<(Vec<ImportTrack>, String)>> {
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
    let base = album.map(|a| format!("{a}/")).unwrap_or_default() + &import_name(&chosen);
    let name = (1..)
        .map(|n| if n == 1 { base.clone() } else { format!("{base} {n}") })
        .find(|n| !root.join(n).exists())
        .expect("some name is free");
    Ok(Some((tracks, name)))
}

/// What an imported song is called at first: one file gives its own name;
/// several (stems) the name of the folder they are in, and a folder its own.
fn import_name(chosen: &[PathBuf]) -> String {
    let name = match chosen {
        [dir] if dir.is_dir() => dir.file_name(),
        [file] => file.file_stem(),
        _ => chosen.first().and_then(|f| f.parent()).and_then(Path::file_name),
    };
    let name = name.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = name.trim_start_matches('.').replace([':', '/'], " ").trim().to_string();
    if name.is_empty() { "Imported".to_string() } else { name }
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
    if ShareRecord::load(&song.dir).is_some() {
        lines.push(Line::styled("It's shared too: Tejp asks about that next.", dim()));
    }
    lines.push(Line::raw(""));
    lines.push(keyed_line("`y` / `n`", Style::new()));
    lines
}

fn takes(n: usize) -> String {
    if n == 1 { "1 unused take".into() } else { format!("{n} unused takes") }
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
    clock(u64::from(m) * 60 + u64::from(s))
}

fn clock(seconds: u64) -> String {
    let (m, s) = (seconds / 60, seconds % 60);
    if m >= 60 { format!("{}:{:02}:{s:02}", m / 60, m % 60) } else { format!("{m:02}:{s:02}") }
}

const SIZE_W: u16 = 9;

/// What the keys do on the line the cursor is on, or in the open question.
fn picker_keys(p: &Picker) -> Vec<Group<'static>> {
    let app = vec![("r", "refresh"), ("q", "quit")];
    let typing = vec![("tab", "complete album"), ("ctrl-u", "clear")];
    match &p.mode {
        Mode::Browse if p.songs.is_empty() => vec![vec![("n", "new song"), ("i", "import")], vec![("q", "quit")]],
        Mode::Browse => match p.item() {
            // The list, the album, what goes in it, the app.
            Some(Item::Album(a)) => vec![
                vec![("↑↓", "choose"), ("/", "find")],
                vec![
                    if p.open.contains(a) { ("←", "close album") } else { ("→", "open album") },
                    ("N", "rename album"),
                ],
                vec![("n", "new song in it"), ("i", "import into it")],
                app,
            ],
            // The list, the song (new, open, rename, delete), its files and
            // where they are, the app.
            item => {
                let inside = matches!(item, Some(Item::Song(_, Some(_))));
                let shared = p.selected().and_then(|s| p.shared.get(&s.dir));
                vec![
                    vec![("↑↓", "choose"), if inside { ("←", "to album") } else { ("", "") }, ("/", "find")],
                    vec![
                        ("n", if inside { "new song in album" } else { "new song" }),
                        ("enter", "open"),
                        ("N", "rename"),
                        ("d", "delete"),
                    ],
                    vec![
                        ("i", "import"),
                        ("s", if shared.is_some_and(|r| r.mixes != Some(0)) { "shared link" } else { "share" }),
                        ("m", if inside { "move" } else { "move to album" }),
                        ("p", "purge unused takes"),
                    ],
                    app,
                ]
            }
        },
        Mode::Filter(_) => {
            vec![vec![("type", "words to find"), ("↑↓", "choose")], vec![("enter", "open"), ("esc", "all songs")]]
        }
        Mode::Rename(_) => vec![typing, vec![("enter", "rename"), ("esc", "cancel")]],
        Mode::RenameAlbum(_) => vec![vec![("ctrl-u", "clear")], vec![("enter", "rename"), ("esc", "cancel")]],
        Mode::Move(..) => vec![
            vec![("type", "an album, new or not"), ("↑↓", "choose album")],
            typing,
            vec![("enter", "move"), ("esc", "cancel")],
        ],
        Mode::Import(..) => vec![
            vec![("type", "the song's name, or album/song")],
            typing,
            vec![("enter", "import and open"), ("esc", "cancel")],
        ],
        Mode::ConfirmPurge(_) => vec![vec![("y", "purge")], vec![("any other key", "cancel")]],
        Mode::ConfirmDelete(PurgeMethod::Trash) => {
            vec![vec![("y", "move to the Trash")], vec![("any other key", "cancel")]]
        }
        Mode::ConfirmDelete(PurgeMethod::Delete) => {
            vec![vec![("y", "delete for good")], vec![("any other key", "cancel")]]
        }
        Mode::ConfirmUnshare(..) => {
            vec![vec![("y", "delete from the share server")], vec![("any other key", "keep it online")]]
        }
    }
}

fn draw_picker(f: &mut Frame, p: &mut Picker) {
    let area = crate::ui::app_area(f.area());
    let mut keys = columns(picker_keys(p), 1, area.width as usize, dim());
    // The same height on every line and in every question: the list stays put.
    // (An import shows its files instead, and needs the room.)
    if !matches!(p.mode, Mode::Import(..)) {
        keys.resize(keys.len().max(4), Line::default());
    }
    // Questions and text fields go in a box in the middle; the status line is
    // for messages while browsing.
    let status_line = match (&p.mode, &p.status) {
        // The words to find, at the bottom as in less.
        (Mode::Filter(input), _) => {
            let mut line = input.line(" /");
            if p.items.is_empty() {
                line.push_span(Span::styled("  no song like that", dim()));
            }
            line
        }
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
    let [title, _, list, _, totals, status, keys_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(status_rows),
        Constraint::Length(keys.len() as u16),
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
    let count = match p.albums().len() {
        0 => count,
        1 => format!("{count}, 1 album"),
        n => format!("{count}, {n} albums"),
    };
    let mut parts = vec![Span::styled(format!(" {count} · {}", format_size(total)), dim())];
    if unused > 0 {
        parts.push(Span::styled(" · ", dim()));
        parts.push(Span::styled(format!("{} unused", format_size(unused)), Style::new().fg(YELLOW)));
    }
    f.render_widget(Paragraph::new(Line::from(parts)), totals);

    f.render_widget(Paragraph::new(status_line).wrap(Wrap { trim: false }), status);

    f.render_widget(Paragraph::new(keys), keys_area);
    // An error or progress, under the question in the box.
    let note = p.status.as_ref().map(|(text, color)| Line::styled(text.clone(), Style::new().fg(*color)));
    if p.choosing {
        draw_choosing(f, area);
        return;
    }
    if let Some(share) = &p.share {
        if let Some(view) = &share.view {
            crate::ui::draw_share(f, view, share.progress(), Some(share.title()));
        }
        return;
    }
    match &p.mode {
        Mode::Browse | Mode::Filter(_) => {}
        Mode::Rename(input) => {
            let mut lines = vec![input.line("Name  ")];
            lines.extend(note.into_iter().flat_map(|n| [Line::raw(""), n]));
            lines.push(Line::raw(""));
            lines.push(Line::styled("album/song puts it in an album", dim()));
            draw_box(f, box_area, " RENAME SONG ", lines, false);
        }
        Mode::RenameAlbum(input) => {
            let mut lines = vec![input.line("Name  ")];
            lines.extend(note.into_iter().flat_map(|n| [Line::raw(""), n]));
            draw_box(f, box_area, " RENAME ALBUM ", lines, false);
        }
        Mode::Move(input, at) => {
            let mut lines = vec![input.line("Album  "), Line::raw("")];
            let targets = p.targets(&input.0);
            if targets.is_empty() {
                let current = p.selected().and_then(|s| s.album.clone());
                lines.push(Line::styled(
                    match current {
                        Some(a) if !input.0.is_empty() => format!("It is in {a} already"),
                        _ => "No other albums yet: type a name to make one".to_string(),
                    },
                    dim(),
                ));
            }
            // As many as fit, around the chosen one.
            let room = (box_area.height as usize).saturating_sub(8).clamp(1, 8);
            let from = at.saturating_sub(room - 1);
            for (i, target) in targets.iter().enumerate().skip(from).take(room) {
                let text = match target {
                    Target::Album(a) => format!(" {a}/ "),
                    Target::NewAlbum(a) => format!(" new album {a}/ "),
                    Target::NoAlbum => " no album: with the other songs ".to_string(),
                };
                lines.push(Line::from(Span::styled(text, if i == *at { lit(highlight()) } else { Style::new() })));
            }
            lines.extend(note.into_iter().flat_map(|n| [Line::raw(""), n]));
            let song = p.selected().map(|s| s.name.to_uppercase()).unwrap_or_default();
            draw_box(f, box_area, &format!(" MOVE {song} "), lines, false);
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
    let area = Rect { width: area.width.min(100), ..area };
    // Which songs are shared, if any is; fewer words where there is less room.
    let wide = area.width >= 90;
    let shared_w = match p.songs.iter().any(|s| p.shared.contains_key(&s.dir)) {
        true if wide => 10,
        true => 6,
        false => 0,
    };
    let titles = ["SONG", "SHARED", "LENGTH", "CHANGED", "SIZE", "UNUSED"].into_iter();
    let header = Row::new(titles.filter(|h| *h != "SHARED" || shared_w > 0).map(|h| {
        let cell = Cell::from(h);
        cell.style(dim().add_modifier(Modifier::BOLD))
    }));
    let right = |text: String, style: Style| Cell::from(Line::from(text).right_aligned()).style(style);
    let selected = p.table.selected();
    // Songs line up with the albums' names when there are any.
    let indent = if p.items.iter().any(|i| matches!(i, Item::Album(_))) { "  " } else { "" };
    let finding = matches!(p.mode, Mode::Filter(_));
    let rows = p.items.iter().enumerate().map(|(i, item)| {
        // The selected row is white on blue as a whole, like a selected track.
        let on = selected == Some(i);
        let tint = |style: Style| if on { Style::default() } else { style };
        let row = |name: Line<'static>, shared: Option<Line<'static>>, length: String, modified, total: u64, unused| {
            let unused = if unused == 0 {
                right("—".into(), tint(dim()))
            } else {
                right(format_size(unused), tint(Style::new().fg(YELLOW)))
            };
            let mut cells = vec![Cell::from(name)];
            if shared_w > 0 {
                cells.push(Cell::from(shared.unwrap_or_default()));
            }
            cells.extend([
                right(length, tint(dim())),
                Cell::from(age(modified)).style(tint(dim())),
                right(format_size(total), Style::default()),
                unused,
            ]);
            Row::new(cells)
        };
        let dot = || Span::styled("●", tint(Style::new().fg(GREEN)));
        // "● 3 mixes"; only the dot if the server hasn't said how many.
        let shared = |s: &SongInfo| {
            Some(match p.shared.get(&s.dir)?.mixes {
                Some(0) => Line::styled("gone", tint(Style::new().fg(YELLOW))),
                None => Line::from(dot()),
                Some(n) if !wide => Line::from(vec![dot(), Span::styled(format!(" {n}"), tint(dim()))]),
                Some(1) => Line::from(vec![dot(), Span::styled(" 1 mix", tint(dim()))]),
                Some(n) => Line::from(vec![dot(), Span::styled(format!(" {n} mixes"), tint(dim()))]),
            })
        };
        match item {
            Item::Song(s, branch) => {
                let s = &p.songs[*s];
                let before = match branch {
                    Some(true) => "  └ ".to_string(),
                    Some(false) => "  ├ ".to_string(),
                    None if finding => s.album.as_ref().map(|a| format!("{a}/")).unwrap_or_default(),
                    None => indent.to_string(),
                };
                let name = Line::from(vec![Span::styled(before, tint(dim())), Span::raw(s.name.clone())]);
                row(name, shared(s), length(s), s.modified, s.total_bytes, s.unused_bytes)
            }
            Item::Album(album) => {
                let songs: Vec<&SongInfo> = p.songs_in(album).collect();
                let count = if songs.len() == 1 { "1 song".to_string() } else { format!("{} songs", songs.len()) };
                let name = Line::from(vec![
                    Span::raw(if p.open.contains(album) { "▾ " } else { "▸ " }),
                    Span::styled(format!("{album}/"), Style::new().add_modifier(Modifier::BOLD)),
                    Span::styled(format!("  {count}"), tint(dim())),
                ]);
                let seconds = songs.iter().map(|s| s.length_frames / u64::from(s.sample_rate.max(1))).sum();
                // Closed, an album says if any song in it is shared.
                let online = |s: &&SongInfo| p.shared.get(&s.dir).is_some_and(|r| r.mixes != Some(0));
                let any = !p.open.contains(album) && songs.iter().any(online);
                row(
                    name,
                    any.then(|| Line::from(dot())),
                    clock(seconds),
                    songs.iter().filter_map(|s| s.modified).max(),
                    songs.iter().map(|s| s.total_bytes).sum(),
                    songs.iter().map(|s| s.unused_bytes).sum(),
                )
            }
        }
    });
    let mut widths = vec![Constraint::Fill(1)];
    widths.extend((shared_w > 0).then_some(Constraint::Length(shared_w)));
    widths.extend([8, 14, SIZE_W, SIZE_W].map(Constraint::Length));
    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(2)
        .highlight_symbol(" › ")
        .highlight_spacing(ratatui::widgets::HighlightSpacing::Always)
        .row_highlight_style(lit(highlight()));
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
            album: None,
            total_bytes: total,
            unused: if unused > 0 { vec![PathBuf::from("x.wav")] } else { vec![] },
            unused_bytes: unused,
            length_frames: 48_000 * 222,
            sample_rate: 48_000,
            modified: Some(SystemTime::now() - Duration::from_secs(7200)),
        }
    }

    /// Lines worked out, the cursor on the first.
    fn shown(mut p: Picker) -> Picker {
        p.lay_out("");
        p.put_cursor(0);
        p
    }

    #[test]
    fn picker_shows_sizes_and_totals() {
        let mut p = shown(Picker {
            root: PathBuf::from("/songs"),
            songs: vec![song("first-takes", 12_400_000, 3_400_000), song("demo", 98_000_000, 0)],
            mode: Mode::Browse,
            ..Default::default()
        });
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
        let y = (0..buf.area.height).find(|&y| (0..buf.area.width).any(|x| buf[(x, y)].symbol() == "›")).unwrap();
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
    #[ignore = "makes the README's pictures: scripts/screenshots.py"]
    fn readme_song_list() {
        let songs = [
            ("first-takes", None, 214, 31, 222, 1),
            ("night-train", Some("winter-ep"), 388, 0, 254, 26),
            ("snowed-in", Some("winter-ep"), 301, 44, 197, 50),
            ("long-way-home", Some("winter-ep"), 276, 0, 305, 75),
            ("slow-waltz", None, 96, 0, 168, 96),
            ("riff-in-e", None, 18, 6, 41, 170),
            ("rehearsal", Some("live"), 512, 0, 1_830, 340),
        ];
        let songs = songs
            .into_iter()
            .map(|(name, album, mb, unused, secs, hours): (&str, Option<&str>, u64, u64, u64, u64)| SongInfo {
                album: album.map(Into::into),
                length_frames: 48_000 * secs,
                modified: Some(SystemTime::now() - Duration::from_secs(3600 * hours + 60)),
                ..song(name, mb * 1_000_000, unused * 1_000_000)
            })
            .collect();
        let mut p = shown(Picker { root: "~/Music/Tejp".into(), songs, mode: Mode::Browse, ..Default::default() });
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Right);
        press(&mut p, KeyCode::Down);
        crate::shots::save("songs", 100, 24, |f| draw_picker(f, &mut p));
    }

    #[test]
    fn one_imported_file_names_the_song_and_stems_take_their_folders_name() {
        let name = |files: &[&str]| import_name(&files.iter().map(PathBuf::from).collect::<Vec<_>>());
        assert_eq!(name(&["/Music/Demos/Sun rise.v2.mp3"]), "Sun rise.v2");
        assert_eq!(name(&["/Music/My Song Stems/Kick.wav", "/Music/My Song Stems/Bass.wav"]), "My Song Stems");
        assert_eq!(name(&["/Kick.wav", "/Bass.wav"]), "Imported");
        // A folder, even with a dot in its name.
        let dir = std::env::temp_dir().join(format!("Stems 1.2 {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(import_name(std::slice::from_ref(&dir)), format!("Stems 1.2 {}", std::process::id()));
        std::fs::remove_dir(&dir).unwrap();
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
        let mut p = shown(Picker {
            root: PathBuf::from("/songs"),
            songs: Vec::new(),
            mode: Mode::Import(tracks, Input("Song Stems".into())),
            ..Default::default()
        });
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
    fn delete_explains_that_the_audio_goes_too() {
        let mut p = shown(Picker {
            root: PathBuf::from("/songs"),
            songs: vec![song("demo", 98_000_000, 0)],
            mode: Mode::ConfirmDelete(PurgeMethod::Trash),
            ..Default::default()
        });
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
        let record = ShareRecord {
            server: "https://s".into(),
            id: "i".into(),
            link: "https://s/s/i".into(),
            password: "p".into(),
            band: None,
            mix: None,
            mixes: None,
        };
        let mut p = shown(Picker {
            root: PathBuf::from("/songs"),
            songs: vec![],
            mode: Mode::ConfirmUnshare("demo".into(), record),
            ..Default::default()
        });
        let mut term = Terminal::new(TestBackend::new(90, 20)).unwrap();
        term.draw(|f| draw_picker(f, &mut p)).unwrap();
        let text: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        for want in ["SHARED SONG", "Delete demo from the share server too?", "https://s/s/i", "keep it online"] {
            assert!(text.contains(want), "missing {want:?}");
        }
    }

    /// A songs folder on disk: "album/song" names, first the last changed.
    fn library(name: &str, songs: &[&str]) -> Picker {
        let root = std::env::temp_dir().join(format!("tape-picker-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (i, song) in songs.iter().enumerate() {
            let dir = root.join(song);
            std::fs::create_dir_all(dir.join("audio")).unwrap();
            let file = std::fs::File::create(dir.join("session.json")).unwrap();
            serde_json::to_writer(&file, &tape_core::Session::new(48_000)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(60 * (i as u64 + 1))).unwrap();
        }
        let mut p = Picker::new(&root, HashSet::new());
        p.rescan(None);
        p
    }

    fn lines(p: &Picker) -> Vec<String> {
        p.items
            .iter()
            .map(|i| match i {
                Item::Album(a) => format!("{a}/"),
                Item::Song(s, Some(_)) => format!("  {}", p.songs[*s].name),
                Item::Song(s, None) => whole_name(&p.songs[*s]),
            })
            .collect()
    }

    fn press(p: &mut Picker, code: KeyCode) {
        assert!(p.navigate(&KeyEvent::new(code, KeyModifiers::NONE)), "{code:?}");
    }

    fn screen(p: &mut Picker) -> String {
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        term.draw(|f| draw_picker(f, p)).unwrap();
        let buf = term.backend().buffer();
        (0..24).map(|y| (0..100).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n").collect()
    }

    const SONGS: [&str; 5] = ["havet", "revolver/taxman", "slask", "revolver/for no one", "demos/taxi"];

    #[test]
    fn albums_open_and_close_with_the_arrows() {
        let mut p = library("tree", &SONGS);
        // An album is where its last changed song would be.
        assert_eq!(lines(&p), ["havet", "revolver/", "slask", "demos/"]);
        press(&mut p, KeyCode::Down);
        assert_eq!((p.selected_album(), p.here()), (Some("revolver"), Some("revolver")));
        press(&mut p, KeyCode::Right);
        assert_eq!(lines(&p), ["havet", "revolver/", "  taxman", "  for no one", "slask", "demos/"]);
        press(&mut p, KeyCode::Char('l'));
        press(&mut p, KeyCode::Char('j'));
        assert_eq!((p.selected().unwrap().name.as_str(), p.here()), ("for no one", Some("revolver")));
        let text = screen(&mut p);
        for want in
            ["▾ revolver/  2 songs", "├ taxman", "└ for no one", "▸ demos/  1 song", "5 songs, 2 albums", "m move"]
        {
            assert!(text.contains(want), "missing {want:?} in\n{text}");
        }
        // Up to the album, then closed.
        press(&mut p, KeyCode::Left);
        assert_eq!(p.selected_album(), Some("revolver"));
        press(&mut p, KeyCode::Char('h'));
        assert_eq!(lines(&p), ["havet", "revolver/", "slask", "demos/"]);
        press(&mut p, KeyCode::Char('G'));
        assert_eq!(p.selected_album(), Some("demos"));
        press(&mut p, KeyCode::Char('g'));
        assert_eq!(p.selected().unwrap().name, "havet");
        // Back from a song in an album: it opens, with the cursor on the song.
        let taxi = p.root.join("demos/taxi");
        p.rescan(Some(&taxi));
        assert_eq!(p.selected().unwrap().dir, taxi);
        let _ = std::fs::remove_dir_all(&p.root);
    }

    #[test]
    fn songs_are_found_by_words_of_their_whole_name() {
        let mut p = library("find", &SONGS);
        p.filter("tax");
        assert_eq!(lines(&p), ["revolver/taxman", "demos/taxi"]);
        p.filter("TAX rev");
        assert_eq!(lines(&p), ["revolver/taxman"]);
        p.mode = Mode::Filter(Input("TAX rev".into()));
        let text = screen(&mut p);
        assert!(text.contains("› revolver/taxman") && text.contains("/TAX rev"), "{text}");
        p.filter("nothing");
        assert!(p.selected().is_none());
        assert!(screen(&mut p).contains("no song like that"));
        // Esc: every song again, the cursor on the one found.
        p.filter("man");
        p.end_filter();
        assert_eq!(p.selected().unwrap().name, "taxman");
        assert!(lines(&p).contains(&"slask".to_string()));
        let _ = std::fs::remove_dir_all(&p.root);
    }

    #[test]
    fn songs_move_between_albums() {
        let mut p = library("move", &SONGS);
        let album = |a: &str| Target::Album(a.into());
        // havet is in none: any album, or one typed.
        assert_eq!(p.targets(""), [album("revolver"), album("demos")]);
        assert_eq!(p.targets("de"), [album("demos"), Target::NewAlbum("de".into())]);
        assert_eq!(p.targets("Demos/"), [album("demos")]);
        p.mode = Mode::Move(Input("de".into()), 1);
        let text = screen(&mut p);
        assert!(text.contains("MOVE HAVET") && text.contains("demos/") && text.contains("new album de/"), "{text}");
        p.mode = Mode::Browse;

        p.rename_selected("demos/havet").unwrap();
        assert!(p.root.join("demos/havet/session.json").exists());
        assert_eq!(p.status.as_ref().unwrap().0, "Moved havet to demos/havet");
        assert_eq!(p.selected().unwrap().name, "havet", "the cursor goes along");
        // From an album: the others, or out.
        assert_eq!(p.targets(""), [album("revolver"), Target::NoAlbum]);
        assert_eq!(p.targets("demos"), []);
        assert!(p.rename_selected("slask").unwrap_err().contains("already"));
        p.rename_selected("havet").unwrap();
        assert_eq!(p.status.as_ref().unwrap().0, "Moved demos/havet out of its album: havet");

        // The last song out takes the album with it.
        let taxi = p.root.join("demos/taxi");
        p.rescan(Some(&taxi));
        p.rename_selected("revolver/").unwrap();
        assert_eq!(p.albums(), ["revolver"]);
        assert!(!p.root.join("demos").exists());
        p.rename_selected("revolver/cab").unwrap();
        assert_eq!(p.status.as_ref().unwrap().0, "Renamed taxi to cab");
        let _ = std::fs::remove_dir_all(&p.root);
    }

    #[test]
    fn ctrl_w_erases_the_song_then_the_album() {
        let mut text = "revolver/for no one".to_string();
        for want in ["revolver/for no ", "revolver/for ", "revolver/", ""] {
            erase_word(&mut text);
            assert_eq!(text, want);
        }
    }

    #[test]
    fn shared_songs_say_how_many_mixes_are_online() {
        let mut p = library("shared", &SONGS);
        assert!(!screen(&mut p).contains("SHARED"), "no column when nothing is shared");
        let share = |song: &str, id: &str, mixes| {
            let record = ShareRecord {
                server: "https://s".into(),
                id: id.into(),
                link: format!("https://s/s/{id}"),
                password: "garage".into(),
                band: None,
                mix: None,
                mixes,
            };
            record.save(&p.root.join(song)).unwrap();
        };
        share("havet", "a", Some(3));
        share("slask", "b", None);
        share("revolver/taxman", "c", Some(1));
        p.rescan(None);
        let row = |text: &str, name: &str| text.lines().find(|l| l.contains(name)).unwrap().to_string();
        let text = screen(&mut p);
        assert!(text.contains("SHARED") && row(&text, "havet").contains("● 3 mixes"), "{text}");
        assert!(row(&text, "slask").contains("●") && !row(&text, "slask").contains("mix"), "not known yet: {text}");
        assert!(row(&text, "revolver/").contains("●"), "a closed album with a shared song: {text}");
        assert!(!row(&text, "demos/").contains("●"), "{text}");

        assert!(text.contains("s shared link"), "the cursor is on havet: {text}");
        // s goes straight to the links of a shared song.
        let server = crate::share::ShareServer { url: "https://s".into(), key: "k".into(), last_password: None };
        p.share = Some(SongShare::new(p.root.join("havet"), "havet".into(), &server));
        let panel = screen(&mut p);
        assert!(
            panel.contains("https://s/s/a") && panel.contains("tab show password") && panel.contains("c copy link"),
            "{panel}"
        );
        p.share = None;

        // The server's counts are shown, and kept with the link.
        p.counted(&HashMap::from([("a".into(), 4), ("b".into(), 0)]));
        p.set_open("revolver", true);
        let text = screen(&mut p);
        assert!(row(&text, "havet").contains("● 4 mixes") && row(&text, "slask").contains("gone"), "{text}");
        assert!(row(&text, "taxman").contains("● 1 mix ") && !row(&text, "revolver/").contains("●"), "{text}");
        assert_eq!(ShareRecord::load(&p.root.join("havet")).unwrap().mixes, Some(4));
        let _ = std::fs::remove_dir_all(&p.root);
    }

    #[test]
    fn the_list_has_the_share_panel() {
        let mut p = library("panel", &SONGS);
        let server = crate::share::ShareServer {
            url: "https://s".into(),
            key: "k".into(),
            last_password: Some("garage".into()),
        };
        let mut share = SongShare::new(p.root.join("havet"), "havet".into(), &server);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        share.key(key(KeyCode::Char('s')), &server);
        p.share = Some(share);
        let text = screen(&mut p);
        for want in ["SHARE · havet ", "> •••••••▏", "enter mix and share", "esc cancel"] {
            assert!(text.contains(want), "missing {want:?} in {text}");
        }
        // Nothing on tape: said at once, and what tries again is the list's key.
        p.share.as_mut().unwrap().key(key(KeyCode::Enter), &server);
        let text = screen(&mut p);
        assert!(text.contains("Not shared: nothing recorded yet") && text.contains("s try again"), "{text}");
        p.share.as_mut().unwrap().key(key(KeyCode::Esc), &server);
        assert!(p.share.unwrap().view.is_none(), "closed");
        let _ = std::fs::remove_dir_all(&p.root);
    }

    #[test]
    fn the_list_shows_every_key_in_full() {
        let mut p = library("keys", &SONGS);
        p.open.insert("revolver".into());
        p.lay_out("");
        let check = |p: &mut Picker, name: &str| {
            let mut heights = Vec::new();
            for (w, h) in [(80, 24), (100, 40), (140, 50)] {
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                term.draw(|f| draw_picker(f, p)).unwrap();
                let buf = term.backend().buffer();
                let rows: Vec<String> =
                    (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>()).collect();
                let text = rows.join("\n");
                if w == 80 && std::env::var_os("SHOW_HINTS").is_some() {
                    eprintln!("--- {name}\n{}", rows[h as usize - 5..].join("\n"));
                }
                for (key, does) in picker_keys(p).into_iter().flatten().filter(|h| !h.0.is_empty()) {
                    let line = rows.iter().find(|r| r.contains(does) && r.contains(key));
                    assert!(line.is_some(), "{name} at {w}x{h}: missing {key} {does}\n{text}");
                }
                heights.push(columns(picker_keys(p), 1, w as usize, dim()).len());
            }
            assert!(heights.iter().all(|h| *h <= 4), "{name}: the list stays put {heights:?}");
        };
        for line in 0..p.items.len() {
            p.put_cursor(line);
            check(&mut p, &format!("line {line}"));
        }
        p.put_cursor(0);
        for (name, mode) in [
            ("find", Mode::Filter(Input::default())),
            ("rename", Mode::Rename(Input::default())),
            ("rename album", Mode::RenameAlbum(Input::default())),
            ("move", Mode::Move(Input::default(), 0)),
            ("purge", Mode::ConfirmPurge(PurgeMethod::Trash)),
            ("delete", Mode::ConfirmDelete(PurgeMethod::Trash)),
        ] {
            p.mode = mode;
            check(&mut p, name);
        }
        let _ = std::fs::remove_dir_all(&p.root);
    }
}
