//! A screen that was away for a while catches up with what a program has written meanwhile.
//!
//! Somebody else has kept all lines. Those that are here already stay, with their commands. Only what
//! comes after them is added, so that at the end every row stands where the program thinks it is.

use alacritty_terminal::{grid::Dimensions, index::Line as GridLine};

use super::Screen;

/// What the one who was there all the time has. Lines have their colours in them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Back {
    /// From the oldest to the last row of the screen, each as long as it was written. Without the
    /// screen while something fills it.
    pub lines: Vec<Vec<u8>>,
    /// The rows of the usual screen.
    pub rows: Vec<Vec<u8>>,
    /// Those of a program that fills the screen.
    pub full: Option<Vec<Vec<u8>>>,
    /// Column and row.
    pub cursor: (u16, u16),
    /// What brings a terminal into the same state.
    pub modes: Vec<u8>,
}

/// So many lines are compared. More would find nothing better.
const COMPARED: usize = 200;
/// Ends whatever was cut in the middle, and forgets its colours.
const CALM: &[u8] = b"\x1b\\\x18\x0f\x1b(B\x1b[0m";
/// The whole screen can be written on. This moves the cursor.
const WHOLE: &[u8] = b"\x1b[?6l\x1b[?7h\x1b[4l\x1b[r";

impl Screen {
    /// In which row of the screen the cursor stands.
    pub fn row(&self) -> u16 {
        u16::try_from(self.term.grid().cursor.point.line.0).unwrap_or(0)
    }

    /// How many rows it has.
    pub fn lines(&self) -> u16 {
        self.size.lines
    }

    /// Returns how many lines are new here. A screen that has shown nothing yet has missed nothing.
    pub fn come_back(&mut self, back: &Back) -> usize {
        self.show_held_back();
        self.feed(CALM);
        let was_full = self.modes().alt_screen;
        if was_full {
            self.feed(b"\x1b[?1049l");
        }
        let lines = match &back.full {
            // Nobody says any more which of these rows belong together.
            Some(_) => {
                let rows = joined(&back.rows, self.size.columns);
                back.lines.iter().cloned().chain(rows).collect()
            }
            None => back.lines.clone(),
        };
        // The line with the cursor. Behind it there are only empty ones, or those of a program.
        let last = match &back.full {
            Some(_) => lines.iter().rposition(|line| !plain(line).is_empty()),
            None => (lines.len() + usize::from(back.cursor.1)).checked_sub(back.rows.len()),
        };
        let last = last.unwrap_or(0);
        let mine = self.whole_lines();
        let first = self.first_of(self.term.grid().cursor.point.line.0);
        let is_fresh = mine.is_empty() && self.text_from(first).is_empty();
        self.feed(WHOLE);
        let missed = match place_of(&mine, &lines) {
            Some(at) => {
                self.feed(format!("\x1b[{};1H\x1b[J", first.max(0) + 1).as_bytes());
                self.add(&lines[at..]);
                last.saturating_sub(at)
            }
            // Its own screen says enough, and nobody knows what else there was.
            None if was_full && back.full.is_some() => 0,
            None => {
                let end = i32::from(self.size.lines);
                self.feed(format!("\x1b[{end};1H\r\n").as_bytes());
                self.add(&lines);
                last + 1
            }
        };
        if missed > 0 {
            self.blocks.forget_line();
        }
        if let Some(full) = &back.full {
            self.feed(b"\x1b[?1049h");
            self.feed(WHOLE);
            self.paint(full);
        } else if self.row() + 1 < self.size.lines {
            // The two do not agree about the top. What is in sight has to be right.
            self.paint(&back.rows);
        }
        self.feed(&back.modes);
        if is_fresh && back.full.is_none() {
            // Every shell of today wants it while it waits, and nobody can be asked.
            self.feed(b"\x1b[?2004h");
        }
        let (column, row) = back.cursor;
        let (column, row) = (column.saturating_add(1), row.saturating_add(1));
        self.feed(format!("\x1b[0m\x1b[{row};{column}H").as_bytes());
        if is_fresh { 0 } else { missed }
    }

    fn add(&mut self, lines: &[Vec<u8>]) {
        for (ix, line) in lines.iter().enumerate() {
            if ix > 0 {
                self.feed(b"\r\n");
            }
            self.feed(line);
            self.feed(b"\x1b[0m");
        }
    }

    fn paint(&mut self, rows: &[Vec<u8>]) {
        for (row, text) in (1..=self.size.lines).zip(rows) {
            self.feed(format!("\x1b[{row};1H\x1b[0m\x1b[2K").as_bytes());
            self.feed(text);
        }
        self.feed(b"\x1b[0m");
    }

    /// The row in which a line begins that goes over several.
    fn first_of(&self, line: i32) -> i32 {
        let places = self.line_within(line, i32::MAX).1;
        places.first().map_or(line, |place| place.0)
    }

    fn text_from(&self, line: i32) -> String {
        let letters: String = self.line_within(line, i32::MAX).0.into_iter().collect();
        letters.trim_end().to_owned()
    }

    /// The lines before the one with the cursor, the last one first. Those are complete.
    fn whole_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let mut first = self.first_of(self.term.grid().cursor.point.line.0);
        while lines.len() < COMPARED && GridLine(first) > self.term.topmost_line() {
            lines.push(self.text_from(first - 1));
            first = self.first_of(first - 1);
        }
        lines
    }
}

/// Where in `theirs` the first line is that comes after `mine`, of which the last one is first. `None`
/// when they have nothing in common.
fn place_of(mine: &[String], theirs: &[Vec<u8>]) -> Option<usize> {
    if mine.is_empty() {
        return Some(0);
    }
    let mine: Vec<_> = mine.iter().map(|line| bare(line)).collect();
    let theirs: Vec<_> = theirs.iter().map(|line| bare(&plain(line))).collect();
    // Something else stood in the rows above the first line of the shell, and only here.
    let above = theirs.iter().take_while(|line| line.is_empty()).count();
    let mut best = None;
    for after in 1..=theirs.len() {
        let mut has_text = false;
        let pairs = theirs[..after].iter().enumerate().rev().zip(&mine);
        let same = pairs.take_while(|((ix, their), mine)| {
            let is_same = their == mine;
            has_text |= is_same && !mine.is_empty() || *ix < above;
            is_same || *ix < above
        });
        let count = same.count();
        // Of equal ones the first: rather a line twice than one that is missing.
        if has_text && best.is_none_or(|(most, _)| count > most) {
            best = Some((count, after));
        }
    }
    best.map(|(_, after)| after)
}

/// Without what lies between the words: tmux has spaces where a program wrote a tab.
fn bare(line: &str) -> String {
    line.split_whitespace().collect()
}

/// Only the letters, without colours, links and the empty end.
fn plain(line: &[u8]) -> String {
    let mut text = Vec::with_capacity(line.len());
    let mut bytes = line.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            0x1b => match bytes.next() {
                Some(b'[') => {
                    while bytes
                        .next()
                        .is_some_and(|byte| !(0x40..0x7f).contains(&byte))
                    {}
                }
                Some(b']') => {
                    while let Some(byte) = bytes.next() {
                        if byte == 0x07 || byte == 0x1b && bytes.next_if_eq(&b'\\').is_some() {
                            break;
                        }
                    }
                }
                Some(b'(' | b')') => {
                    bytes.next();
                }
                _ => {}
            },
            0..0x20 => {}
            _ => text.push(byte),
        }
    }
    String::from_utf8_lossy(&text).trim_end().to_owned()
}

/// A row that is full to the last column goes on in the next one.
fn joined(rows: &[Vec<u8>], columns: u16) -> Vec<Vec<u8>> {
    let mut lines: Vec<Vec<u8>> = Vec::new();
    let mut goes_on = false;
    for row in rows {
        match lines.last_mut() {
            Some(line) if goes_on => line.extend_from_slice(row),
            _ => lines.push(row.clone()),
        }
        goes_on = plain(row).chars().count() >= usize::from(columns);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockState, Colors, Row, Size};

    const LINES: u16 = 5;

    fn screen(text: &str) -> Screen {
        let mut screen = Screen::new(Size::new(20, LINES), Colors::default());
        screen.listen_for("w".to_owned());
        screen.feed(text.as_bytes());
        screen
    }

    /// What tmux would have after this text. It uses the same rules, so another screen can play it.
    fn back(text: &str) -> Back {
        let there = screen(text);
        let (first, last) = (there.term.topmost_line().0, i32::from(LINES) - 1);
        let mut lines = Vec::new();
        let mut line = first;
        while line <= last {
            lines.push(there.text_from(line).into_bytes());
            line = there.line_within(line, i32::MAX).1.last().unwrap().0 + 1;
        }
        let row = |line| {
            let text = there.text_of(there.blocks.top(&there.term) + i64::from(line));
            text.unwrap().into_bytes()
        };
        let cursor = there.term.grid().cursor.point;
        Back {
            lines,
            rows: (0..=last).map(row).collect(),
            full: None,
            cursor: (u16::try_from(cursor.column.0).unwrap(), there.row()),
            modes: b"\x1b[?25h".to_vec(),
        }
    }

    fn all(screen: &Screen) -> Vec<String> {
        let top = screen.blocks.top(&screen.term);
        let lines = screen.term.topmost_line().0..i32::from(LINES);
        lines
            .map(|line| screen.text_of(top + i64::from(line)).unwrap())
            .collect()
    }

    fn rows(screen: &Screen) -> Vec<String> {
        screen.snapshot().rows.iter().map(Row::text).collect()
    }

    /// The same lines, rows and cursor as if nothing had happened.
    fn agrees(before: &str, after: &str) -> usize {
        let mut here = screen(before);
        let whole = format!("{before}{after}");
        let count = here.come_back(&back(&whole));
        let there = screen(&whole);
        assert_eq!(all(&here), all(&there), "{before:?} and {after:?}");
        assert_eq!(
            here.term.grid().cursor.point,
            there.term.grid().cursor.point,
            "{before:?} and {after:?}"
        );
        count
    }

    #[test]
    fn only_what_is_missing_is_added() {
        assert_eq!(
            agrees("$ a\r\n1\r\n2\r\n", "3\r\n4\r\n5\r\n6\r\n7\r\n$ "),
            5
        );
        assert_eq!(agrees("one\r\n", "two\r\n$ "), 1);
        let long: String = (0..300).map(|it| format!("line {it}\r\n")).collect();
        assert_eq!(agrees(&long, &long.replace("line", "more")), 300);
    }

    #[test]
    fn a_half_line_is_finished() {
        assert_eq!(agrees("a\r\nb\r\n12", "34\r\n$ "), 1);
        // In the middle of a colour, of a letter and of a line that is wrapped.
        let mut here = screen("a\r\nb\r\n12\x1b[3");
        here.come_back(&back("a\r\nb\r\n1234\r\n"));
        assert_eq!(rows(&here)[2], "1234");
        let mut here = screen("a\r\nb\r\n12");
        here.feed(b"\xd0");
        here.come_back(&back("a\r\nb\r\n12\u{43f}\r\n"));
        assert_eq!(rows(&here)[2], "12\u{43f}");
        let long = "x".repeat(30);
        assert_eq!(agrees(&format!("a\r\n{long}"), &format!("{long}\r\n$ ")), 1);
    }

    #[test]
    fn nothing_new_changes_nothing() {
        for text in [
            "",
            "$ ",
            "$ ls\r\na\r\n$ ",
            "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n$ vi",
        ] {
            assert_eq!(agrees(text, ""), 0, "{text:?}");
        }
    }

    #[test]
    fn the_same_line_many_times_loses_none() {
        let before = "y\r\n".repeat(30);
        let mut here = screen(&before);
        here.come_back(&back(&"y\r\n".repeat(50)));
        assert!(all(&here).iter().filter(|line| *line == "y").count() >= 50);
        assert_eq!(rows(&here), rows(&screen(&before)));
    }

    #[test]
    fn a_fresh_screen_gets_everything() {
        let text: String = (0..40).map(|it| format!("line {it}\r\n")).collect();
        let mut here = screen("");
        assert_eq!(here.come_back(&back(&(text.clone() + "$ "))), 0);
        assert_eq!(all(&here), all(&screen(&(text + "$ "))));
        assert!(here.modes().bracketed_paste);
    }

    #[test]
    fn a_greeting_above_stays() {
        // The shell began in the fourth row, and only here something stands above it.
        let mut here = screen("Hello\r\nweb-01\r\n\r\n\x1b[H\r\n\r\n\r\n$ ls\r\n");
        let count = here.come_back(&back("\r\n\r\n\r\n$ ls\r\na\r\nb\r\n$ "));
        assert_eq!(count, 2);
        assert_eq!(all(&here)[..2], ["Hello", "web-01"]);
        assert_eq!(rows(&here), ["", "$ ls", "a", "b", "$"]);
    }

    #[test]
    fn a_cleared_screen_is_taken_over() {
        let mut here = screen("old 1\r\nold 2\r\n$ ");
        let count = here.come_back(&back("new 1\r\nnew 2\r\n$ "));
        assert_eq!(count, 3);
        assert_eq!(rows(&here), ["new 1", "new 2", "$", "", ""]);
        assert!(all(&here).contains(&"old 2".to_owned()));
        assert_eq!(here.row(), 2);
    }

    #[test]
    fn a_window_that_has_grown_is_painted_right() {
        let mut here = screen("1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n$ ");
        here.feed(b"\x1b[H\x1b[2J$ ");
        let there = back("1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n$ ls\r\na\r\n$ ");
        here.come_back(&there);
        assert_eq!(rows(&here), ["6", "7", "$ ls", "a", "$"]);
        assert_eq!(here.row(), 4);
    }

    #[test]
    fn blocks_before_the_loss_stay() {
        let sign = |sign: &str| format!("\x1b]133;{sign};w\x07");
        let (a, b, c) = (sign("A"), sign("B"), sign("C"));
        let done = sign("D;0");
        let before = format!("{a}$ {b}ls\r\n{c}x\r\n{done}{a}$ {b}make\r\n{c}one\r\n");
        let mut here = screen(&before);
        assert_eq!(
            here.come_back(&back("$ ls\r\nx\r\n$ make\r\none\r\ntwo\r\n$ ")),
            1
        );
        let ids: Vec<_> = here.blocks().iter().map(|it| it.command.clone()).collect();
        assert_eq!(ids, ["ls", "make"]);
        assert_eq!(here.blocks()[1].state, BlockState::Runs);
        // The shell draws its prompt once more.
        here.feed(format!("\r\x1b[K\r{a}$ {b}").as_bytes());
        assert_eq!(here.blocks()[1].state, BlockState::Done);
        let make = here.blocks()[1].id;
        assert_eq!(here.output(make).as_deref(), Some("one\ntwo"));
        assert!(here.line().is_some());
    }

    #[test]
    fn a_line_that_was_being_typed_is_not_taken_for_a_new_one() {
        let sign = |sign: &str| format!("\x1b]133;{sign};w\x07");
        let mut here = screen(&format!("{}$ {}", sign("A"), sign("B")));
        here.come_back(&back("$ ls\r\na\r\n$ "));
        assert!(here.line().is_none());
    }

    #[test]
    fn colours_come_with_the_lines() {
        let mut here = screen("a\r\n");
        let mut there = back("a\r\nred\r\n");
        there.lines[1] = b"\x1b[31mred\x1b[0m".to_vec();
        here.come_back(&there);
        let snapshot = here.snapshot();
        assert_eq!(snapshot.rows[1].runs[0].style.ink, crate::Ink::Palette(1));
        // And what is here already is found again.
        assert_eq!(here.come_back(&there), 0);
        assert_eq!(rows(&here)[..3], ["a", "red", ""]);
    }

    fn vim(before: &str) -> Back {
        let back = back(before);
        let above = back.lines.len() - usize::from(LINES);
        Back {
            lines: back.lines[..above].to_vec(),
            full: Some(vec![b"text".to_vec(), b"~".to_vec()]),
            cursor: (2, 0),
            modes: b"\x1b[?25h\x1b[?1h".to_vec(),
            ..back
        }
    }

    #[test]
    fn vim_before_and_after() {
        let text = "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n$ vi a/very/long/path/of/a/file\r\n";
        let mut here = screen(&format!("{text}\x1b[?1049h\x1b[Hold text"));
        assert_eq!(here.come_back(&vim(text)), 0);
        assert!(here.modes().alt_screen && here.modes().app_cursor);
        assert_eq!(rows(&here)[..2], ["text", "~"]);
        assert_eq!(here.snapshot().cursor.unwrap().column, 2);
        here.feed(b"\x1b[?1049l");
        assert_eq!(all(&here), all(&screen(text)));
    }

    #[test]
    fn vim_that_came_or_went_meanwhile() {
        let text = "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n$ ";
        let mut here = screen(text);
        here.come_back(&vim(&format!("{text}vi\r\n")));
        assert!(here.modes().alt_screen);
        here.feed(b"\x1b[?1049l");
        assert_eq!(all(&here), all(&screen(&format!("{text}vi\r\n"))));

        let mut here = screen(&format!("{text}vi\r\n\x1b[?1049h\x1b[Hold text"));
        assert_eq!(here.come_back(&back(&format!("{text}vi\r\nbye\r\n$ "))), 1);
        assert!(!here.modes().alt_screen);
        assert_eq!(rows(&here)[3..], ["bye", "$"]);
    }

    #[test]
    fn ten_thousand_lines_come_at_once() {
        let text: String = (0..10_000)
            .map(|it| format!("line {}\r\n", it % 7))
            .collect();
        let there = back(&text);
        let mut here = screen(&text[..40_000]);
        let start = std::time::Instant::now();
        here.come_back(&there);
        assert!(start.elapsed().as_millis() < 1500, "{:?}", start.elapsed());
    }
    #[test]
    fn tabs_do_not_make_a_line_another_one() {
        // tmux has spaces where a program wrote a tab.
        let text = "$ ls\r\na\tb\tc\r\n$ ";
        let mut there = back(text);
        for line in there.lines.iter_mut().chain(&mut there.rows) {
            if line.starts_with(b"a") {
                *line = b"a       b       c".to_vec();
            }
        }
        let mut here = screen(text);
        assert_eq!(here.come_back(&there), 0);
        assert_eq!(rows(&here), ["$ ls", "a       b       c", "$", "", ""]);
    }

    #[test]
    fn a_very_long_line_is_found_again() {
        let long = "x".repeat(20 * 30);
        let text = format!("a\r\nb\r\n$ curl\r\n{long}\r\n$ ");
        assert_eq!(agrees(&text, ""), 0);
        assert_eq!(agrees(&text, "more\r\n$ "), 1);
    }
}
