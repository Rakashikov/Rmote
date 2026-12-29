//! Lends a colour to words that somebody looks for in a long output.

use crate::{Ink, Row, Run};

const RED: u8 = 1;
const GREEN: u8 = 2;
const YELLOW: u8 = 3;

const WORDS: [(&str, u8); 12] = [
    ("error", RED),
    ("errors", RED),
    ("failed", RED),
    ("failure", RED),
    ("fatal", RED),
    ("denied", RED),
    ("warning", YELLOW),
    ("warnings", YELLOW),
    ("warn", YELLOW),
    ("ok", GREEN),
    ("success", GREEN),
    ("successful", GREEN),
];

fn is_word(letter: char) -> bool {
    letter.is_alphanumeric() || letter == '_'
}

/// Only what the program left without a colour. Words may go on in the next run, which then has
/// another look, so they are not whole here.
pub fn color(row: &mut Row) {
    let runs = std::mem::take(&mut row.runs);
    let mut edge = false;
    let mut runs = runs.into_iter().peekable();
    while let Some(run) = runs.next() {
        let next = runs.peek().and_then(|next| next.text.chars().next());
        let last = run.text.chars().next_back();
        let is_even = run.text.chars().count() == usize::from(run.width);
        if is_even && (run.style.ink, run.style.paper) == (Ink::Foreground, Ink::Background) {
            split(run, edge, next.is_some_and(is_word), &mut row.runs);
        } else {
            row.runs.push(run);
        }
        edge = last.is_some_and(is_word);
    }
}

/// `before` and `after` tell whether a word goes on beyond the run.
fn split(run: Run, before: bool, after: bool, into: &mut Vec<Run>) {
    let letters: Vec<char> = run.text.chars().collect();
    let mut fine = 0;
    let mut at = 0;
    let mut push = |from: usize, to: usize, ink: Ink| {
        if from < to {
            let mut style = run.style;
            style.ink = ink;
            into.push(Run {
                column: run.column + short(from),
                width: short(to - from),
                text: letters[from..to].iter().collect(),
                style,
            });
        }
    };
    while at < letters.len() {
        let rest = letters[at..].iter();
        let end = at + rest.take_while(|letter| is_word(**letter)).count();
        if end == at {
            at += 1;
            continue;
        }
        let is_whole = !(at == 0 && before || end == letters.len() && after);
        let word: String = letters[at..end].iter().collect();
        let known = WORDS
            .iter()
            .find(|(one, _)| one.eq_ignore_ascii_case(&word));
        if let Some((_, color)) = known.filter(|_| is_whole) {
            push(fine, at, run.style.ink);
            push(at, end, Ink::Palette(*color));
            fine = end;
        }
        at = end;
    }
    push(fine, letters.len(), run.style.ink);
}

/// A row is never longer than its size, which has these numbers.
fn short(count: usize) -> u16 {
    u16::try_from(count).unwrap_or(u16::MAX)
}
