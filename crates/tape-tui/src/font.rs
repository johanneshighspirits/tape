//! Big block digits for the tape counter (3×5 cells per digit).

pub const HEIGHT: usize = 5;

fn glyph(c: char) -> [&'static str; HEIGHT] {
    match c {
        '0' => ["███", "█ █", "█ █", "█ █", "███"],
        '1' => [" ▄█", "  █", "  █", "  █", "  █"],
        '2' => ["███", "  █", "███", "█  ", "███"],
        '3' => ["███", "  █", "███", "  █", "███"],
        '4' => ["█ █", "█ █", "███", "  █", "  █"],
        '5' => ["███", "█  ", "███", "  █", "███"],
        '6' => ["███", "█  ", "███", "█ █", "███"],
        '7' => ["███", "  █", "  █", "  █", "  █"],
        '8' => ["███", "█ █", "███", "█ █", "███"],
        '9' => ["███", "█ █", "███", "  █", "███"],
        ':' => [" ", "▀", " ", "▀", " "],
        _ => ["   ", "   ", "   ", "   ", "   "],
    }
}

/// Render text as rows of block characters, one string per row, with the
/// character index each glyph came from (so callers can color parts).
pub fn render(text: &str) -> Vec<Vec<(usize, String)>> {
    let mut rows = vec![Vec::new(); HEIGHT];
    for (i, c) in text.chars().enumerate() {
        let g = glyph(c);
        for (row, part) in rows.iter_mut().zip(g) {
            row.push((i, format!("{part} ")));
        }
    }
    rows
}

/// Width in cells of `text` when rendered.
pub fn width(text: &str) -> usize {
    text.chars().map(|c| if c == ':' { 2 } else { 4 }).sum()
}
