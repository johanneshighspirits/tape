//! Key hints in columns: each column holds the keys for one kind of thing,
//! in a natural order (make, look, change, delete). The columns are as wide
//! as they need, and go below each other where they don't fit side by side.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// Keys that belong together: each a key and what it does. Empty ones are
/// left out, so a hint can be there or not.
pub type Group<'a> = Vec<(&'a str, &'a str)>;

/// Between two columns.
const GAP: usize = 3;

fn chars(text: &str) -> usize {
    text.chars().count()
}

/// The hints as lines of at most `width` characters, `indent` spaces in. The
/// keys are bold, the rest is in `style`.
pub fn columns(groups: Vec<Group>, indent: usize, width: usize, style: Style) -> Vec<Line<'static>> {
    let groups: Vec<Group> = groups
        .into_iter()
        .map(|g| g.into_iter().filter(|(k, d)| !k.is_empty() || !d.is_empty()).collect::<Group>())
        .filter(|g| !g.is_empty())
        .collect();
    // Key and text widths of column `i` when there are `n` side by side.
    let sizes = |n: usize| -> Vec<(usize, usize)> {
        (0..n)
            .map(|i| {
                let hints = || groups.iter().skip(i).step_by(n).flatten();
                (hints().map(|h| chars(h.0)).max().unwrap_or(0), hints().map(|h| chars(h.1)).max().unwrap_or(0))
            })
            .collect()
    };
    let total = |s: &[(usize, usize)]| {
        indent + s.iter().map(|(k, d)| k + 1 + d).sum::<usize>() + GAP * s.len().saturating_sub(1)
    };
    let sizes = (1..=groups.len()).rev().map(sizes).find(|s| s.len() == 1 || total(s) <= width).unwrap_or_default();
    let key = style.remove_modifier(Modifier::DIM).add_modifier(Modifier::BOLD);
    let mut lines = Vec::new();
    for (band, side_by_side) in groups.chunks(sizes.len().max(1)).enumerate() {
        if band > 0 {
            lines.push(Line::default());
        }
        for row in 0..side_by_side.iter().map(Vec::len).max().unwrap_or(0) {
            let mut spans = vec![Span::raw(" ".repeat(indent))];
            let last = side_by_side.iter().rposition(|g| g.len() > row).unwrap_or(0);
            for (i, (group, (k, d))) in side_by_side.iter().zip(&sizes).enumerate().take(last + 1) {
                let (hint_key, does) = group.get(row).copied().unwrap_or_default();
                spans.push(Span::styled(format!("{hint_key:<k$} "), key));
                spans.push(match i == last {
                    true => Span::styled(does.to_string(), style),
                    false => Span::styled(format!("{does:<w$}", w = d + GAP), style),
                });
            }
            lines.push(Line::from(spans));
        }
    }
    lines
}

/// The widest of `lines`.
pub fn widest(lines: &[Line]) -> usize {
    lines.iter().map(Line::width).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn related_keys_share_a_column() {
        let groups = || {
            vec![
                vec![("tab", "show password"), ("p", "change password")],
                vec![("c", "copy link")],
                vec![],
                vec![("", ""), ("d", "delete"), ("esc", "close")],
            ]
        };
        let text = |width| columns(groups(), 1, width, Style::new()).iter().map(Line::to_string).collect::<Vec<_>>();
        assert_eq!(
            text(60),
            [" tab show password     c copy link   d   delete", " p   change password                 esc close"]
        );
        // Too narrow for three: the third goes below, in line with the first.
        assert_eq!(
            text(40),
            [" tab show password     c copy link", " p   change password", "", " d   delete", " esc close"]
        );
        for width in 24..80 {
            assert!(text(width).iter().all(|l| chars(l) <= width), "{width}: {:?}", text(width));
        }
    }
}
