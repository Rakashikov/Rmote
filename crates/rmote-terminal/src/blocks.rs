//! Which lines belong to which command.
//!
//! Lines are counted from the first one that the terminal ever had, so a number stays what it is while
//! the lines move up and the oldest ones are thrown away. Only another width moves lines against each
//! other. Then the places are marked in the text itself and looked for afterwards.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant, SystemTime},
};

use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    index::{Column, Line},
    term::{Term, TermMode, cell::Hyperlink},
};

use crate::line;

/// Lines that are kept above the screen.
pub const HISTORY: usize = 10_000;
/// Room for what one piece adds, before the oldest lines are counted and thrown away.
pub const SPARE: usize = 4_096;
/// Where the private links lead to. A program that writes the same cannot guess the word behind it.
const PRIVATE: &str = "rmote-block:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockState {
    Runs,
    /// Also when nobody told the code.
    Done,
    Failed(i32),
}

/// One command: its prompt, what was typed and what came out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub id: u64,
    /// The line where its prompt begins.
    pub prompt: i64,
    /// The first line of what it printed.
    pub output: i64,
    /// The line after the last one, as soon as it is over.
    pub end: Option<i64>,
    pub command: String,
    /// Where the shell was when it began.
    pub folder: Option<Vec<u8>>,
    pub state: BlockState,
    pub began: SystemTime,
    pub lasted: Option<Duration>,
    pub is_folded: bool,
}

/// What is seen of a block, in rows of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub id: u64,
    pub first: u16,
    /// The last one that belongs to it.
    pub last: u16,
    /// Whether the line of its prompt is among them.
    pub has_head: bool,
}

/// How a block came to its end.
#[derive(Debug, PartialEq, Eq)]
pub struct Over {
    pub id: u64,
    pub command: String,
    pub code: Option<i32>,
    pub lasted: Duration,
}

/// A line and a column in it.
pub type Place = (i64, usize);

#[derive(Default)]
pub struct Blocks {
    /// The secret of this shell. Without it no sign counts.
    word: Option<String>,
    /// Lines that were thrown away.
    dropped: i64,
    all: Vec<Block>,
    next: u64,
    /// When the last one began, if it still runs.
    runs_since: Option<Instant>,
    /// Where the prompt began that is waiting now.
    prompt: Option<i64>,
    /// Where typing began.
    typing: Option<Place>,
    /// This shell has marked a prompt.
    is_heard: bool,
    /// The places that are marked while another screen hides them.
    marked: Vec<Place>,
    /// Lines above the usual screen when another one came before it.
    hidden: usize,
}

impl Blocks {
    pub fn listen_for(&mut self, word: String, line: i64) {
        self.word = Some(word);
        self.is_heard = false;
        self.leave(line);
        (self.prompt, self.typing) = (None, None);
    }

    pub fn is_heard(&self) -> bool {
        self.is_heard
    }

    /// What runs is a shell of its own, or was lost together with its shell. Nobody will tell how it
    /// ended.
    fn leave(&mut self, line: i64) {
        if self.runs_since.take().is_some()
            && let Some(block) = self.all.last_mut()
        {
            block.state = BlockState::Done;
            block.end = Some(line.max(block.output));
        }
    }

    pub fn all(&self) -> &[Block] {
        &self.all
    }

    pub fn get(&self, id: u64) -> Option<&Block> {
        self.all.iter().rev().find(|block| block.id == id)
    }

    /// The number of the first line of the screen, however far one has scrolled.
    pub fn top<T>(&self, term: &Term<T>) -> i64 {
        self.dropped + whole(term.grid().history_size())
    }

    /// `None` when it was thrown away.
    pub fn line<T>(&self, term: &Term<T>, line: i64) -> Option<Line> {
        let line = Line(i32::try_from(line - self.top(term)).ok()?);
        (line >= term.topmost_line() && line <= term.bottommost_line()).then_some(line)
    }

    /// Whether this shell said it, and no program.
    pub fn is_mine(&self, said: &str) -> bool {
        let sign = self
            .word
            .as_deref()
            .and_then(|word| said.strip_suffix(word));
        sign.is_some_and(|sign| sign.ends_with(';'))
    }

    /// What follows `133;`. Returns what began or ended.
    pub fn sign<T: EventListener>(
        &mut self,
        term: &Term<T>,
        said: &str,
        folder: Option<&[u8]>,
    ) -> Option<Result<u64, Over>> {
        let word = self.word.as_deref()?;
        let sign = said.strip_suffix(word)?.strip_suffix(';')?;
        let is_hidden = term.mode().contains(TermMode::ALT_SCREEN);
        let cursor = term.grid().cursor.point;
        let line = self.top(term) + i64::from(cursor.line.0);
        match sign.split_once(';').unwrap_or((sign, "")) {
            ("A", _) => {
                self.is_heard = true;
                // A prompt inside of a command: such as after `sudo -i`.
                self.leave(line);
                self.typing = None;
                self.prompt = (!is_hidden).then_some(line);
                None
            }
            ("B", _) => {
                let column = cursor.column.0;
                self.typing = (!is_hidden).then_some((line, column));
                None
            }
            ("C", _) => {
                let typing = self.typing.take()?;
                let prompt = self.prompt.take().unwrap_or(typing.0).min(typing.0);
                let command = self.typed(term, typing);
                let id = self.next;
                self.next += 1;
                self.runs_since = Some(Instant::now());
                self.all.push(Block {
                    id,
                    prompt,
                    output: line,
                    end: None,
                    command,
                    folder: folder.map(<[u8]>::to_vec),
                    state: BlockState::Runs,
                    began: SystemTime::now(),
                    lasted: None,
                    is_folded: false,
                });
                Some(Ok(id))
            }
            ("D", code) => {
                self.typing = None;
                let lasted = self.runs_since.take()?.elapsed();
                let code = code.parse().ok();
                let is_in_line = cursor.column.0 > 0;
                let block = self.all.last_mut()?;
                block.lasted = Some(lasted);
                block.state = match code {
                    None | Some(0) => BlockState::Done,
                    Some(code) => BlockState::Failed(code),
                };
                // A program that left its own screen behind: nobody knows the line.
                let end = if is_hidden {
                    block.output
                } else {
                    line + i64::from(is_in_line)
                };
                block.end = Some(end.max(block.output));
                let over = Over {
                    id: block.id,
                    command: block.command.clone(),
                    code,
                    lasted,
                };
                self.prune();
                Some(Err(over))
            }
            _ => None,
        }
    }

    /// What was typed since the prompt.
    fn typed<T>(&self, term: &Term<T>, from: Place) -> String {
        let cursor = term.grid().cursor.point;
        self.line(term, from.0).map_or_else(String::new, |first| {
            // The shell has gone to the next line before it runs anything.
            line::typed(term, first, from.1, cursor.line.max(first + 1))
        })
    }

    /// What stands on the line now.
    pub fn on_line<T>(&self, term: &Term<T>) -> Option<line::Line> {
        let (row, column) = self.typing?;
        let row = self.line(term, row)?;
        line::read(term, row, column)
    }

    /// Throws away the oldest lines above what is kept, and counts them.
    pub fn trim<T>(&mut self, term: &mut Term<T>) {
        self.cut(term, false);
    }

    fn cut<T>(&mut self, term: &mut Term<T>, is_counted: bool) {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let history = term.grid().history_size();
        if history <= HISTORY {
            return;
        }
        if history >= HISTORY + SPARE && !is_counted {
            // More may be gone than anybody has seen.
            self.dropped += whole(history) + whole(term.screen_lines());
            self.prompt = None;
            self.typing = None;
        } else {
            self.dropped += whole(history - HISTORY);
        }
        term.grid_mut().update_history(HISTORY);
        term.grid_mut().update_history(HISTORY + SPARE);
        self.prune();
    }

    /// The lines above the screen are about to go.
    pub fn before_history_goes<T>(&mut self, term: &Term<T>) {
        if !term.mode().contains(TermMode::ALT_SCREEN) {
            self.dropped += whole(term.grid().history_size());
            self.prune();
        }
    }

    /// Everything is about to go, the screen too.
    pub fn before_reset<T>(&mut self, term: &Term<T>) {
        let history = if term.mode().contains(TermMode::ALT_SCREEN) {
            self.hidden
        } else {
            term.grid().history_size()
        };
        self.dropped += whole(history) + whole(term.screen_lines());
        self.marked.clear();
        self.typing = None;
        self.prune();
    }

    /// Forgets those of which no line is left. One that runs may still print some.
    fn prune(&mut self) {
        let dropped = self.dropped;
        if self.all.first().is_none_or(|block| block.prompt >= dropped) {
            return;
        }
        self.all
            .retain(|block| block.end.is_none_or(|end| end > dropped));
    }

    fn link(&self, ix: usize) -> Hyperlink {
        let word = self.word.as_deref().unwrap_or_default();
        Hyperlink::new(Some(ix), format!("{PRIVATE}{word}"))
    }

    /// Marks every place in the text, before the lines move against each other.
    pub fn mark<T>(&mut self, term: &mut Term<T>) {
        self.hidden = term.grid().history_size();
        let mut places: Vec<_> = self
            .all
            .iter()
            .flat_map(|block| [Some(block.prompt), Some(block.output), block.end])
            .chain([self.prompt])
            .flatten()
            .map(|line| (line, 0))
            .chain(self.typing)
            .collect();
        places.sort_unstable();
        places.dedup();
        for (ix, (line, column)) in places.iter().enumerate() {
            if let Some(line) = self.line(term, *line) {
                let column = Column(*column).min(term.last_column());
                let link = self.link(ix);
                term.grid_mut()[line][column].set_hyperlink(Some(link));
            }
        }
        self.marked = places;
    }

    /// Takes the marks out again and corrects the numbers.
    pub fn find_again<T>(&mut self, term: &mut Term<T>) {
        let marked = std::mem::take(&mut self.marked);
        if marked.is_empty() {
            return;
        }
        let private = self.link(0).uri().to_owned();
        let (top, columns) = (self.top(term), term.columns());
        let mut found = BTreeMap::new();
        for line in term.topmost_line().0..=term.bottommost_line().0 {
            let row = &mut term.grid_mut()[Line(line)];
            for column in 0..columns {
                // Looking does not change a cell, and nearly none has a link.
                let Some(link) = row[Column(column)].hyperlink() else {
                    continue;
                };
                if link.uri() != private {
                    continue;
                }
                row[Column(column)].set_hyperlink(None);
                if let Some(old) = link.id().parse().ok().and_then(|ix: usize| marked.get(ix)) {
                    found.insert(*old, (top + i64::from(line), column));
                }
            }
        }
        // Whatever is not found was thrown away at the top.
        let gone = self.dropped - 1;
        let moved = |line: i64| found.get(&(line, 0)).map(|place| place.0);
        for block in &mut self.all {
            block.prompt = moved(block.prompt).unwrap_or(gone);
            block.output = moved(block.output).unwrap_or(gone).max(block.prompt);
            let least = block.output;
            block.end = block.end.map(|end| moved(end).unwrap_or(gone).max(least));
        }
        self.prompt = self.prompt.and_then(moved);
        self.typing = self.typing.and_then(|place| found.get(&place).copied());
        self.prune();
        // Every place was just looked up, however many lines another width has made.
        self.cut(term, true);
    }

    /// The rows that belong to each block.
    pub fn seen<T>(&self, term: &Term<T>) -> Vec<Seen> {
        if term.mode().contains(TermMode::ALT_SCREEN) || self.all.is_empty() {
            return Vec::new();
        }
        let first = self.top(term) - whole(term.grid().display_offset());
        let after = first + whole(term.screen_lines());
        // One that runs reaches down to where it prints.
        let now = self.top(term) + i64::from(term.grid().cursor.point.line.0) + 1;
        let mut seen = Vec::new();
        for (ix, block) in self.all.iter().enumerate().rev() {
            let next = self.all.get(ix + 1).map_or(after, |next| next.prompt);
            let end = block.end.unwrap_or(now).max(block.prompt + 1).min(next);
            if end <= first {
                break;
            }
            let from = block.prompt.max(first);
            let to = end.min(after);
            if from >= to {
                continue;
            }
            let row = |line: i64| u16::try_from(line - first).unwrap_or(0);
            seen.push(Seen {
                id: block.id,
                first: row(from),
                last: row(to - 1),
                has_head: block.prompt >= first,
            });
        }
        seen.reverse();
        seen
    }
}

fn whole(count: usize) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests;
