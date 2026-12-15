//! The terminal Tejp draws on, without needless writes.
//!
//! ratatui writes something on every frame even when nothing on screen
//! changed: the cursor is hidden again and the colors reset. Each write wakes
//! the terminal app up to repaint its window, which costs far more than
//! anything Tejp itself does. `Quiet` passes on only what changes the screen,
//! so a still screen costs the terminal nothing.

use std::io::{Stdout, stdout};

use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};

pub type Screen = Terminal<Quiet<CrosstermBackend<Stdout>>>;

/// Raw mode and the alternate screen (as `ratatui::init`), on a quiet backend.
/// Undo with `ratatui::restore`.
pub fn init() -> Screen {
    // ratatui::init also sets up a panic hook that restores the terminal.
    drop(ratatui::init());
    Terminal::new(Quiet::new(CrosstermBackend::new(stdout()))).expect("terminal")
}

/// A backend that drops writes that change nothing.
pub struct Quiet<B: Backend> {
    inner: B,
    /// Whether the cursor is shown, as far as we know (None: unknown).
    cursor_shown: Option<bool>,
    /// Something was written since the last flush.
    dirty: bool,
}

impl<B: Backend> Quiet<B> {
    pub fn new(inner: B) -> Self {
        Self { inner, cursor_shown: None, dirty: false }
    }

    #[cfg(test)]
    pub fn inner(&self) -> &B {
        &self.inner
    }
}

impl<B: Backend> Backend for Quiet<B> {
    type Error = B::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut content = content.peekable();
        if content.peek().is_none() {
            return Ok(());
        }
        self.dirty = true;
        self.inner.draw(content)
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        if self.cursor_shown == Some(false) {
            return Ok(());
        }
        self.cursor_shown = Some(false);
        self.dirty = true;
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        if self.cursor_shown == Some(true) {
            return Ok(());
        }
        self.cursor_shown = Some(true);
        self.dirty = true;
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        self.dirty = true;
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.dirty = true;
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        self.dirty = true;
        self.inner.clear_region(clear_type)
    }

    fn append_lines(&mut self, n: u16) -> Result<(), Self::Error> {
        self.dirty = true;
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
    }

    struct Counting(TestBackend, Count);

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
    }

    type Screenish = Terminal<Quiet<Counting>>;
}
