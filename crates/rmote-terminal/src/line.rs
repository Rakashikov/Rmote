//! What stands on the command line, and which words it has.

use std::{iter, ops::Range};

use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line as Row},
    term::{
        Term,
        cell::{Cell, Flags},
    },
    vte::ansi::{Color, NamedColor},
};
use unicode_width::UnicodeWidthChar;

/// What the user is typing, without the prompt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// So many letters stand before the cursor.
    pub cursor: usize,
    /// Where the first letter is on the screen.
    pub row: u16,
    pub column: u16,
    /// How many columns the screen has.
    pub columns: u16,
    /// The shell suggests in grey how to go on. That is not part of the text.
    pub has_suggestion: bool,
}

impl Line {
    /// The row and the column of a letter.
    pub fn place(&self, letter: usize) -> (u16, u16) {
        let (mut row, mut column) = (self.row, self.column);
        for letter in self.text.chars().take(letter) {
            let width = u16::try_from(letter.width().unwrap_or(0)).unwrap_or(0);
            // A wide one does not stand half in the next row.
            if column + width > self.columns {
                (row, column) = (row + 1, 0);
            }
            column += width;
        }
        if column >= self.columns {
            (row, column) = (row + 1, 0);
        }
        (row, column)
    }

    pub fn is_at_end(&self) -> bool {
        self.cursor >= self.text.chars().count()
    }
}

/// A part of a command line. Places are counted in letters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub range: Range<usize>,
    /// Without its quotes.
    pub text: String,
    /// The name of a program or of something in the shell.
    pub begins_command: bool,
}

/// Options of `sudo` that take the next word.
const OF_SUDO: &[&str] = &[
    "-u", "-g", "-h", "-p", "-C", "-r", "-t", "-T", "-U", "-D", "-R",
];

/// The last one is empty when the next word is still to come.
pub fn words(text: &str) -> Vec<Word> {
    let letters: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    // Whether the next word is the name of a command, and whether an option of `sudo` wants it.
    let (mut is_next, mut is_sudo, mut is_wanted) = (true, false, false);
    let mut at = 0;
    loop {
        while letters.get(at).is_some_and(|letter| letter.is_whitespace()) {
            at += 1;
        }
        let start = at;
        if matches!(letters.get(at), Some('|' | '&' | ';' | '\n' | '(')) {
            while matches!(letters.get(at), Some('|' | '&' | ';' | '(')) {
                at += 1;
            }
            (is_next, is_sudo, is_wanted) = (true, false, false);
            if at < letters.len() {
                continue;
            }
        }
        let start = start.max(at);
        let mut word = String::new();
        let mut quote = None;
        while let Some(letter) = letters.get(at).copied() {
            match (quote, letter) {
                (Some(open), _) if open == letter => quote = None,
                (None, '\'' | '"') => quote = Some(letter),
                (None | Some('"'), '\\') if at + 1 < letters.len() => {
                    at += 1;
                    word.push(letters[at]);
                }
                (None, '|' | '&' | ';') => break,
                (None, _) if letter.is_whitespace() => break,
                _ => word.push(letter),
            }
            at += 1;
        }
        let is_name = is_next && !is_wanted;
        let is_setting = is_name && is_assignment(&word);
        let is_option = is_sudo && word.starts_with('-');
        let begins_command = is_name && !is_setting && !is_option;
        if is_wanted {
            is_wanted = false;
        } else if is_option {
            is_wanted = OF_SUDO.contains(&word.as_str());
        } else if begins_command {
            is_sudo = word == "sudo";
            is_next = is_sudo;
        }
        words.push(Word {
            range: start..at,
            text: word,
            begins_command,
        });
        if at >= letters.len() {
            return words;
        }
    }
}

/// `NAME=value` before a command.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|letter: char| letter.is_ascii_digit())
            && name
                .chars()
                .all(|letter| letter == '_' || letter.is_ascii_alphanumeric())
    })
}

/// Whether nothing in it would be run while somebody only looks at it.
pub fn is_only_data(text: &str) -> bool {
    ["$(", "`", "<(", ">("]
        .iter()
        .all(|sign| !text.contains(sign))
}

/// The letters of one line, however many rows it takes, and where each of them stands.
struct Letters {
    all: Vec<Letter>,
    last: i32,
}

struct Letter {
    sign: char,
    line: i32,
    column: usize,
    is_grey: bool,
}

/// As zsh and fish write what they suggest.
fn is_grey(cell: &Cell) -> bool {
    cell.flags.contains(Flags::DIM)
        || match cell.fg {
            Color::Named(color) => color == NamedColor::BrightBlack,
            Color::Indexed(number) => number == 8 || (232..=246).contains(&number),
            Color::Spec(color) => {
                let most = color.r.max(color.g).max(color.b);
                let least = color.r.min(color.g).min(color.b);
                most - least <= 16 && most <= 160
            }
        }
}

fn letters<T>(term: &Term<T>, row: Row, column: usize) -> Letters {
    let spacers = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
    let mut letters = Letters {
        all: Vec::new(),
        last: row.0,
    };
    for line in row.0..=term.bottommost_line().0 {
        let cells = &term.grid()[Row(line)];
        letters.last = line;
        let from = if line == row.0 { column } else { 0 };
        for place in from..term.columns() {
            let cell = &cells[Column(place)];
            if !cell.flags.intersects(spacers) {
                let marks = cell.zerowidth().unwrap_or_default().iter().copied();
                let all = iter::once(cell.c).chain(marks);
                let is_grey = is_grey(cell);
                letters.all.extend(all.map(|sign| Letter {
                    sign,
                    line,
                    column: place,
                    is_grey,
                }));
            }
        }
        if !cells[term.last_column()].flags.contains(Flags::WRAPLINE) {
            break;
        }
    }
    letters
}

/// How many letters are left without what stands at the right edge, far from everything else.
fn length(all: &[Letter], from: usize, columns: usize, has_right_prompt: bool) -> usize {
    let end = all.iter().rposition(|letter| letter.sign != ' ');
    let Some(end) = end.filter(|end| *end >= from) else {
        return from.min(all.len());
    };
    // Shells leave a column free there, or none.
    if !has_right_prompt || all[end].column + 2 < columns {
        return end + 1;
    }
    let mut gap = 0;
    for (ix, letter) in all.iter().enumerate().take(end).skip(from) {
        if letter.sign == ' ' {
            gap += 1;
        } else {
            if gap >= 2 {
                return ix - gap;
            }
            gap = 0;
        }
    }
    // The gap may end right before a prompt of one letter.
    if gap >= 2 { end - gap } else { end + 1 }
}

/// What stands on the line that begins there, while the cursor is on it.
pub fn read<T>(term: &Term<T>, row: Row, column: usize, has_right_prompt: bool) -> Option<Line> {
    let letters = letters(term, row, column);
    let cursor = term.grid().cursor.point;
    if row.0 < 0 || !(row.0..=letters.last).contains(&cursor.line.0) {
        return None;
    }
    let before = |letter: &Letter| {
        (letter.line, letter.column) < (cursor.line.0, cursor.column.0) || {
            // Behind the last column: the next letter goes to the next row.
            letter.line == cursor.line.0 && term.grid().cursor.input_needs_wrap
        }
    };
    let at = letters
        .all
        .iter()
        .take_while(|letter| before(letter))
        .count();
    if cursor.line == row && cursor.column.0 < column {
        return None;
    }
    let end = length(&letters.all, at, term.columns(), has_right_prompt).max(at);
    let mut rest = letters.all[at..end].iter().filter(|it| it.sign != ' ');
    let mut typed = letters.all[..at].iter().filter(|it| it.sign != ' ');
    let has_suggestion = end > at && rest.all(|it| it.is_grey) && typed.any(|it| !it.is_grey);
    let end = if has_suggestion { at } else { end };
    let narrow = |count: usize| u16::try_from(count).unwrap_or(u16::MAX);
    Some(Line {
        text: letters.all[..end].iter().map(|it| it.sign).collect(),
        cursor: at,
        row: u16::try_from(row.0).ok()?,
        column: narrow(column),
        columns: narrow(term.columns()),
        has_suggestion,
    })
}

/// What was typed there before Enter, down to the row before `end`.
pub fn typed<T>(
    term: &Term<T>,
    row: Row,
    column: usize,
    end: Row,
    has_right_prompt: bool,
) -> String {
    let mut text = String::new();
    let (mut row, mut column) = (row, column);
    loop {
        let letters = letters(term, row, column);
        let count = length(&letters.all, 0, term.columns(), has_right_prompt);
        let part: String = letters.all[..count].iter().map(|it| it.sign).collect();
        if text.is_empty() {
            text = part;
        } else {
            // The shell has asked for more with a sign of its own.
            text.push('\n');
            text.push_str(part.strip_prefix("> ").unwrap_or(&part));
        }
        (row, column) = (Row(letters.last + 1), 0);
        if row >= end {
            return text.trim_end().to_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Colors, Screen, Size};

    const A: &str = "\x1b]133;A;w\x07";
    const B: &str = "\x1b]133;B;w\x07";

    fn line(text: &str) -> Option<Line> {
        let mut screen = Screen::new(Size::new(20, 6), Colors::default());
        screen.listen_for("w".to_owned());
        screen.feed(text.as_bytes());
        screen.line()
    }

    /// As in zsh and fish.
    fn read_with_right_prompt(text: &str) -> (String, usize) {
        let mut screen = Screen::new(Size::new(20, 6), Colors::default());
        screen.listen_for("w".to_owned());
        screen.feed(text.replace("133;A;w", "133;A;r;w").as_bytes());
        let line = screen.line().unwrap();
        (line.text, line.cursor)
    }

    #[test]
    fn a_suggestion_of_the_shell_is_not_typed() {
        for grey in ["90", "2", "38;5;8", "38;5;242", "38;2;85;85;85"] {
            let text = format!("{A}$ {B}git ch\x1b[{grey}meckout main\x1b[0m\r\x1b[8C");
            let line = line(&text).unwrap();
            assert_eq!((line.text.as_str(), line.cursor), ("git ch", 6), "{grey}");
            assert!(line.has_suggestion && line.is_at_end());
        }
        // Typed letters with the cursor among them, coloured or all in grey.
        for color in ["0", "32", "38;5;208"] {
            let text = format!("{A}$ {B}git \x1b[{color}mcheckout\x1b[0m\x1b[4D");
            let line = line(&text).unwrap();
            assert_eq!((line.text.as_str(), line.cursor), ("git checkout", 8));
            assert!(!line.has_suggestion);
        }
        let grey = format!("{A}$ {B}\x1b[90mgit checkout\x1b[0m\x1b[4D");
        assert_eq!(read(&grey), ("git checkout".to_owned(), 8));
    }

    #[test]
    fn two_spaces_do_not_cut_a_command_of_bash() {
        let command = "rm /one  /two/three";
        let shown = format!("{A}$ {B}rm /one  /two/thr\x1b[2D");
        assert_eq!(read(&shown).0, "rm /one  /two/thr");
        assert_eq!(read(&format!("{A}$ {B}{command}")).0, command);
    }

    fn read(text: &str) -> (String, usize) {
        let line = line(text).unwrap();
        (line.text, line.cursor)
    }

    #[test]
    fn the_line_is_read_without_the_prompt() {
        assert_eq!(read(&format!("{A}$ {B}")), (String::new(), 0));
        assert_eq!(read(&format!("{A}$ {B}ls -l")), ("ls -l".to_owned(), 5));
        // What is typed belongs to the line, also a space at its end.
        assert_eq!(read(&format!("{A}$ {B}ls ")), ("ls ".to_owned(), 3));
        assert_eq!(
            read(&format!("{A}$ {B}ls -l\x1b[3D")),
            ("ls -l".to_owned(), 2)
        );
    }

    #[test]
    fn two_lines_of_prompt_do_not_matter() {
        let line = line(&format!("{A}me@web ~\r\n> {B}ls")).unwrap();
        assert_eq!((line.text.as_str(), line.row, line.column), ("ls", 1, 2));
    }

    #[test]
    fn a_line_over_several_rows_is_one() {
        let long = "echo one two three four five six seven";
        let line = line(&format!("{A}$ {B}{long}")).unwrap();
        assert_eq!((line.text.as_str(), line.cursor), (long, 38));
        assert_eq!(line.place(0), (0, 2));
        assert_eq!(line.place(17), (0, 19));
        assert_eq!(line.place(18), (1, 0));
        assert_eq!(line.place(38), (2, 0));
        let back = format!("{A}$ {B}{long}\x1b[A\x1b[5D");
        assert_eq!(read(&back).0, long);
        // Full to the last column: the cursor waits behind it.
        let full = "x".repeat(18);
        assert_eq!(read(&format!("{A}$ {B}{full}")), (full, 18));
    }

    #[test]
    fn a_right_prompt_is_left_out() {
        for (right, back) in [("main", 13), ("main ", 13), ("x", 10)] {
            let gap = " ".repeat(20 - 4 - right.len());
            let text = format!("{A}$ {B}ls{gap}{right}\r\x1b[4C");
            assert_eq!(
                read_with_right_prompt(&text),
                ("ls".to_owned(), 2),
                "{right:?} {back}"
            );
        }
        // One space is no gap, and the text of a program is far from the edge.
        let text = format!("{A}$ {B}echo a b c d e f g\x1b[5D");
        assert_eq!(read(&text).0, "echo a b c d e f g");
        assert_eq!(read(&format!("{A}$ {B}a   b\x1b[4D")).0, "a   b");
    }

    #[test]
    fn the_cursor_is_counted_in_letters() {
        assert_eq!(
            read(&format!("{A}$ {B}ls папка\x1b[2D")),
            ("ls папка".to_owned(), 6)
        );
        let line = line(&format!("{A}$ {B}ls 漢字\x1b[2D")).unwrap();
        assert_eq!((line.text.as_str(), line.cursor), ("ls 漢字", 4));
        assert_eq!(line.place(4), (0, 7));
    }

    #[test]
    fn there_is_no_line_while_a_command_runs() {
        assert_eq!(line(""), None);
        assert_eq!(line(&format!("{A}$ ")), None);
        assert_eq!(line(&format!("{A}$ {B}top\r\n\x1b]133;C;w\x07")), None);
        assert_eq!(line(&format!("{A}$ {B}ls\x1b[?1049h")), None);
        // Something else moved the cursor away.
        assert_eq!(line(&format!("{A}$ {B}ls\r\n> more")), None);
    }

    #[test]
    fn a_command_is_read_whole() {
        let command = |typed: &str| {
            let mut screen = Screen::new(Size::new(20, 6), Colors::default());
            screen.listen_for("w".to_owned());
            screen.feed(format!("{A}$ {B}{typed}\r\n\x1b]133;C;w\x07").as_bytes());
            screen.blocks()[0].command.clone()
        };
        assert_eq!(command("ls            main "), "ls            main");
        assert_eq!(
            command("for i in 1 2; do\r\n> echo\r\n> done"),
            "for i in 1 2; do\necho\ndone"
        );
        assert_eq!(
            command("echo one two three four five"),
            "echo one two three four five"
        );
    }

    #[test]
    fn a_right_prompt_is_no_part_of_a_command() {
        let mut screen = Screen::new(Size::new(20, 6), Colors::default());
        screen.listen_for("w".to_owned());
        let begin = "\x1b]133;A;r;w\x07";
        screen.feed(format!("{begin}$ {B}ls            main \r\n\x1b]133;C;w\x07").as_bytes());
        assert_eq!(screen.blocks()[0].command, "ls");
    }

    fn split(text: &str) -> Vec<(String, bool)> {
        words(text)
            .into_iter()
            .map(|word| (word.text, word.begins_command))
            .collect()
    }

    fn names(text: &str) -> Vec<String> {
        split(text)
            .into_iter()
            .filter(|word| word.1)
            .map(|word| word.0)
            .collect()
    }

    #[test]
    fn words_know_where_a_command_begins() {
        assert_eq!(
            names("ls -l | grep x && cd /tmp; make||true"),
            ["ls", "grep", "cd", "make", "true"]
        );
        assert_eq!(
            names("sudo -u www-data -E systemctl restart nginx"),
            ["sudo", "systemctl"]
        );
        assert_eq!(names("LANG=C A_1=2 ls a=b"), ["ls"]);
        assert_eq!(names(""), [""]);
        assert_eq!(names("ls | "), ["ls", ""]);
        assert_eq!(names("ls;"), ["ls", ""]);
        assert_eq!(names("sudo "), ["sudo", ""]);
        assert_eq!(names("(cd /tmp"), ["cd"]);
    }

    #[test]
    fn words_know_where_they_stand() {
        let ranges = |text| {
            words(text)
                .into_iter()
                .map(|word| word.range)
                .collect::<Vec<_>>()
        };
        assert_eq!(ranges("ls  папка x"), [0..2, 4..9, 10..11]);
        assert_eq!(ranges("ls "), [0..2, 3..3]);
        assert_eq!(ranges("").first(), Some(&(0..0)));
        assert_eq!(ranges("a|b"), [0..1, 2..3]);
    }

    #[test]
    fn quotes_keep_a_word_together() {
        let texts = |text| {
            words(text)
                .into_iter()
                .map(|word| word.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            texts(r#"cat "my file" it\'s a\ b 'x|y; "z'"#),
            ["cat", "my file", "it's", "a b", "x|y; \"z"]
        );
        // It is still being typed.
        assert_eq!(texts("cat 'my fi"), ["cat", "my fi"]);
        assert_eq!(texts(r"cat my\"), ["cat", r"my\"]);
    }

    #[test]
    fn a_line_that_would_run_something_is_no_data() {
        for text in [
            "ls $(rm x)",
            "ls `rm x`",
            "cat <(ls)",
            "tee >(ls)",
            "ls ${x:-$(y)}",
        ] {
            assert!(!is_only_data(text), "{text}");
        }
        for text in ["ls $HOME", "a > b", "ls (x)", ""] {
            assert!(is_only_data(text), "{text}");
        }
    }
}
