//! The terminal Tejp draws on, without needless writes.
//!
//! ratatui writes something on every frame even when nothing on screen
//! changed: the cursor is hidden again and the colors reset. Each write wakes
//! the terminal app up to repaint its window, which costs far more than
//! anything Tejp itself does. `Quiet` passes on only what changes the screen,
//! so a still screen costs the terminal nothing.
//!
//! And what does change is sent as one frame, between "begin" and "end
//! synchronized update" (DEC mode 2026): terminals that know it (Ghostty,
//! iTerm2, kitty, WezTerm, Alacritty) paint the finished frame once, rather
//! than as the bytes come in; the others ignore it.

use std::io::Write;

use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};

/// Where the frames go and the keys come from: the terminal.
#[cfg(not(feature = "window"))]
mod target {
    use std::io::{Stdout, stdout};

    use super::*;
    pub use ratatui::crossterm::event::{poll, read};

    pub type Screen = Terminal<Quiet<CrosstermBackend<Stdout>>>;

    /// Raw mode and the alternate screen (as `ratatui::init`), on a quiet
    /// backend. Undo with `restore`.
    pub fn init() -> Screen {
        // ratatui::init also sets up a panic hook that restores the terminal.
        drop(ratatui::init());
        Terminal::new(Quiet::new(CrosstermBackend::new(stdout()))).expect("terminal")
    }

    pub fn restore() {
        ratatui::restore();
    }
}

/// Where the frames go and the keys come from: Tejp's own window.
#[cfg(feature = "window")]
mod target {
    use super::*;
    pub use crate::window::{poll, read};

    pub type Screen = Terminal<Quiet<crate::window::Window>>;

    pub fn init() -> Screen {
        Terminal::new(Quiet::new(crate::window::Window::new())).expect("window")
    }

    pub fn restore() {}
}

pub use target::*;

/// A backend that can mark where a frame begins and ends.
pub trait Frames: Backend {
    fn begin_frame(&mut self) -> Result<(), Self::Error>;
    fn end_frame(&mut self) -> Result<(), Self::Error>;
}

impl<W: Write> Frames for CrosstermBackend<W> {
    fn begin_frame(&mut self) -> std::io::Result<()> {
        ratatui::crossterm::queue!(self, ratatui::crossterm::terminal::BeginSynchronizedUpdate)
    }
    fn end_frame(&mut self) -> std::io::Result<()> {
        ratatui::crossterm::queue!(self, ratatui::crossterm::terminal::EndSynchronizedUpdate)
    }
}

/// A backend that drops writes that change nothing, and sends the rest as
/// one synchronized frame.
pub struct Quiet<B: Frames> {
    inner: B,
    /// Whether the cursor is shown, as far as we know (None: unknown).
    cursor_shown: Option<bool>,
    /// Something was written since the last flush.
    dirty: bool,
}

impl<B: Frames> Quiet<B> {
    pub fn new(inner: B) -> Self {
        Self { inner, cursor_shown: None, dirty: false }
    }

    #[cfg(test)]
    pub fn inner(&self) -> &B {
        &self.inner
    }

    /// About to write: the frame begins with the first write since a flush.
    fn write(&mut self) -> Result<(), B::Error> {
        if !std::mem::replace(&mut self.dirty, true) {
            self.inner.begin_frame()?;
        }
        Ok(())
    }
}

/// A frame left open (ratatui shows the cursor again when it lets go of the
/// terminal, with no flush after) is ended: a terminal waiting for the end of
/// an update keeps showing Tejp's last screen after it quits.
impl<B: Frames> Drop for Quiet<B> {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

impl<B: Frames> Backend for Quiet<B> {
    type Error = B::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut content = content.peekable();
        if content.peek().is_none() {
            return Ok(());
        }
        self.write()?;
        self.inner.draw(content)
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        if self.cursor_shown == Some(false) {
            return Ok(());
        }
        self.cursor_shown = Some(false);
        self.write()?;
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        if self.cursor_shown == Some(true) {
            return Ok(());
        }
        self.cursor_shown = Some(true);
        self.write()?;
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        self.write()?;
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.write()?;
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        self.write()?;
        self.inner.clear_region(clear_type)
    }

    fn append_lines(&mut self, n: u16) -> Result<(), Self::Error> {
        self.write()?;
        self.inner.append_lines(n)
    }

    fn size(&self) -> Result<Size, Self::Error> {
        self.inner.size()
    }

    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        if !std::mem::take(&mut self.dirty) {
            return Ok(());
        }
        self.inner.end_frame()?;
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::widgets::Paragraph;

    /// Counts what reaches the real terminal.
    #[derive(Default)]
    struct Count {
        draws: usize,
        cursor: usize,
        flushes: usize,
        /// Frame marks, in order: true begins, false ends.
        frames: Vec<bool>,
    }

    struct Counting(TestBackend, Count);

    impl Frames for Counting {
        fn begin_frame(&mut self) -> Result<(), Self::Error> {
            self.1.frames.push(true);
            Ok(())
        }
        fn end_frame(&mut self) -> Result<(), Self::Error> {
            self.1.frames.push(false);
            Ok(())
        }
    }

    impl Backend for Counting {
        type Error = <TestBackend as Backend>::Error;
        fn draw<'a, I: Iterator<Item = (u16, u16, &'a Cell)>>(&mut self, c: I) -> Result<(), Self::Error> {
            self.1.draws += 1;
            self.0.draw(c)
        }
        fn hide_cursor(&mut self) -> Result<(), Self::Error> {
            self.1.cursor += 1;
            self.0.hide_cursor()
        }
        fn show_cursor(&mut self) -> Result<(), Self::Error> {
            self.1.cursor += 1;
            self.0.show_cursor()
        }
        fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
            self.0.get_cursor_position()
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, p: P) -> Result<(), Self::Error> {
            self.0.set_cursor_position(p)
        }
        fn clear(&mut self) -> Result<(), Self::Error> {
            self.0.clear()
        }
        fn clear_region(&mut self, t: ClearType) -> Result<(), Self::Error> {
            self.0.clear_region(t)
        }
        fn size(&self) -> Result<Size, Self::Error> {
            self.0.size()
        }
        fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
            self.0.window_size()
        }
        fn flush(&mut self) -> Result<(), Self::Error> {
            self.1.flushes += 1;
            self.0.flush()
        }
    }

    #[test]
    fn an_unchanged_frame_writes_nothing() {
        let mut term = Terminal::new(Quiet::new(Counting(TestBackend::new(20, 2), Count::default()))).unwrap();
        let frame = |text: &'static str| move |f: &mut ratatui::Frame| f.render_widget(Paragraph::new(text), f.area());
        term.draw(frame("00:01")).unwrap();
        let count =
            |t: &Screenish| (t.backend().inner().1.draws, t.backend().inner().1.cursor, t.backend().inner().1.flushes);
        let first = count(&term);
        assert_eq!(first, (1, 1, 1), "the first frame is drawn, the cursor hidden");
        for _ in 0..10 {
            term.draw(frame("00:01")).unwrap();
        }
        assert_eq!(count(&term), first, "ten still frames: not one write");
        term.draw(frame("00:02")).unwrap();
        assert_eq!(count(&term), (2, 1, 2), "a change is drawn (the cursor stays hidden)");
        assert!(term.backend().inner().0.buffer().content().iter().any(|c| c.symbol() == "2"));
        assert_eq!(term.backend().inner().1.frames, [true, false, true, false], "each written frame is one update");
    }

    #[test]
    fn a_frame_is_one_synchronized_update() {
        let mut out = Vec::new();
        {
            let mut quiet = Quiet::new(CrosstermBackend::new(&mut out));
            quiet.hide_cursor().unwrap();
            quiet.set_cursor_position((1, 1)).unwrap();
            quiet.flush().unwrap();
            quiet.flush().unwrap();
        }
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("\x1b[?2026h"), "{text:?}");
        assert!(text.ends_with("\x1b[?2026l"), "{text:?}");
        assert_eq!(text.matches("2026").count(), 2, "one begin and one end: {text:?}");
    }

    #[test]
    fn quitting_ends_the_last_frame() {
        // As at quit: ratatui's terminal, let go of, shows the cursor again
        // with no flush after; then the backend goes.
        let mut out = Vec::new();
        {
            let mut quiet = Quiet::new(CrosstermBackend::new(&mut out));
            quiet.hide_cursor().unwrap();
            quiet.flush().unwrap();
            quiet.show_cursor().unwrap();
        }
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.matches("\x1b[?2026h").count(), text.matches("\x1b[?2026l").count(), "{text:?}");
        assert!(text.ends_with("\x1b[?2026l"), "{text:?}");
        assert!(text.contains("\x1b[?25h"), "the cursor is shown again: {text:?}");
    }

    type Screenish = Terminal<Quiet<Counting>>;
}
