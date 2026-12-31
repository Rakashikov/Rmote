//! A frame that RMote has drawn itself, and that stays whole when the terminal becomes narrower.

use alacritty_terminal::{
    Term,
    grid::Dimensions as _,
    index::{Column, Line},
    term::cell::Cell,
};

use crate::blocks::Blocks;

const RULE: char = '\u{2500}';
const SIDE: char = '\u{2502}';
/// Less is no frame any more.
const LEAST: usize = 12;

/// Where it stands.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Counted like the lines of the blocks.
    pub first: i64,
    pub lines: usize,
    /// The column of its right side.
    right: usize,
}

impl Frame {
    /// The first of these lines ends with its corner.
    pub fn find<T>(term: &Term<T>, blocks: &Blocks, lines: std::ops::Range<i64>) -> Option<Self> {
        let is_free = |line: Line, column: usize| term.grid()[line][Column(column)].c == ' ';
        let end = |line: Line| (0..term.columns()).rev().find(|ix| !is_free(line, *ix));
        let right = blocks.line(term, lines.start).and_then(end)?;
        let all = lines.clone().map_while(|line| blocks.line(term, line));
        let lines_of_it = all.take_while(|line| end(*line) == Some(right)).count();
        (lines_of_it > 1).then_some(Self {
            first: lines.start,
            lines: lines_of_it,
            right,
        })
    }

    /// After the lines have moved against each other.
    pub fn at(self, first: i64) -> Self {
        Self { first, ..self }
    }

    /// Moves its right side in, before the lines would break. What stood there is cut.
    pub fn squeeze<T>(&mut self, term: &mut Term<T>, blocks: &Blocks, columns: usize) {
        if columns >= self.right + 2 || columns < LEAST {
            return;
        }
        let right = columns - 2;
        for ix in 0..self.lines {
            let line = i64::try_from(ix).ok().map(|ix| self.first + ix);
            let Some(line) = line.and_then(|line| blocks.line(term, line)) else {
                continue;
            };
            let row = &mut term.grid_mut()[line];
            let side = row[Column(self.right)].clone();
            let is_cut = (right - 1..self.right).any(|at| row[Column(at)].c != ' ');
            if side.c == SIDE {
                if is_cut {
                    row[Column(right - 1)].c = '\u{2026}';
                }
            } else {
                // Half a word is worse than none.
                let words = (LEAST / 2..right).rev();
                let words = words.take_while(|at| row[Column(*at)].c != RULE);
                let words: Vec<_> = words.collect();
                for at in words {
                    let mut rule = side.clone();
                    rule.c = RULE;
                    row[Column(at)] = rule;
                }
            }
            row[Column(right)] = side.clone();
            for at in right + 1..=self.right {
                row[Column(at)] = Cell::default();
            }
        }
        self.right = right;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

    use crate::{Colors, Screen, Size};

    const FRAME: &str = "  \u{250c}\u{2500} web-01 \u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500} RMote 1 \u{2500}\u{2510}\r\n\
                         \x20 \u{2502}  me@10.0.0.5, port 2222  \u{2502}\r\n\
                         \x20 \u{2502}  Up                      \u{2502}\r\n\
                         \x20 \u{2514}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2518}\r\n\r\n";

    fn size(columns: u16) -> Size {
        Size { columns, lines: 12 }
    }

    fn rows(screen: &Screen) -> Vec<String> {
        let rows = screen.snapshot().rows.into_iter();
        let rows = rows.map(|row| row.text().trim_end().to_owned());
        rows.filter(|row| !row.is_empty()).collect()
    }

    #[test]
    fn it_stays_whole_in_a_narrow_pane() {
        let mut screen = Screen::new(size(60), Colors::default());
        screen.feed(b"old words that go over the whole line of the terminal, and on\r\n");
        screen.feed_frame(FRAME.as_bytes());
        screen.feed(b"$ ls");
        let before = rows(&screen);
        // Wider, or nearly as narrow as it is: nothing happens to it.
        screen.resize(size(80));
        screen.resize(size(40));
        let same = rows(&screen);
        assert_eq!(same[same.len() - 5..], before[before.len() - 5..]);
        screen.resize(size(24));
        let rows = rows(&screen);
        let rows = &rows[rows.len() - 5..];
        assert!(
            rows[0].starts_with("  \u{250c}\u{2500} web-01 "),
            "{rows:?}"
        );
        assert!(rows[0].ends_with("\u{2500}\u{2510}"), "{rows:?}");
        assert!(rows[1].starts_with("  \u{2502}  me@10.0.0.5"), "{rows:?}");
        assert!(rows[1].ends_with("\u{2026}\u{2502}"), "{rows:?}");
        assert!(rows[2].ends_with(" \u{2502}"), "{rows:?}");
        assert!(rows[3].ends_with("\u{2500}\u{2518}"), "{rows:?}");
        assert!(rows[..4].iter().all(|row| row.chars().count() == 23));
        assert_eq!(rows[4], "$ ls");
    }
}
