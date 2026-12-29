//! What a command line may go on with, in grey letters after the cursor.

use std::time::Duration;

use rmote_core::History;
use rmote_terminal::Line;

/// Nothing is suggested while somebody types.
pub(crate) const PAUSE: Duration = Duration::from_millis(500);

/// The line of the shell as it was seen last, and what the user has typed since. A server far away
/// needs its time to show a letter.
#[derive(Default)]
pub(crate) struct Ghost {
    /// `None` when the cursor is not at the end of a command line.
    seen: Option<String>,
    ahead: String,
    /// So many keys were pressed of which nobody knows yet what they do to the line.
    unsure: usize,
    /// The shell suggests something itself.
    is_quiet: bool,
    /// The whole command that is suggested.
    full: Option<String>,
}

impl Ghost {
    /// Whether the line is another one now, so that the pause begins again.
    pub fn see(&mut self, line: Option<&Line>) -> bool {
        let line = line.filter(|line| line.is_at_end());
        self.is_quiet = line.is_some_and(|line| line.has_suggestion);
        if self.is_quiet {
            self.full = None;
        }
        let now = line.map(|line| line.text.clone());
        if now == self.seen {
            return false;
        }
        let added = match (&self.seen, &now) {
            (Some(before), Some(now)) => now.strip_prefix(before.as_str()),
            _ => None,
        };
        let ahead = added.and_then(|added| self.ahead.strip_prefix(added));
        self.ahead = ahead.unwrap_or_default().to_owned();
        self.unsure = self.unsure.saturating_sub(1);
        self.seen = now;
        self.keep_what_fits();
        true
    }

    /// Letters are on their way to the shell.
    pub fn type_letters(&mut self, letters: &str) {
        self.ahead.push_str(letters);
        self.keep_what_fits();
    }

    /// Another key is.
    pub fn press(&mut self) {
        self.unsure += 1;
    }

    /// Nothing is on its way to the line.
    pub fn is_settled(&self) -> bool {
        self.ahead.is_empty() && self.unsure == 0
    }

    /// The line with everything that is on its way.
    fn begun(&self) -> Option<String> {
        Some(self.seen.clone()? + &self.ahead)
    }

    fn keep_what_fits(&mut self) {
        let begun = self.begun();
        self.full.take_if(|full| {
            begun.is_none_or(|begun| !full.starts_with(&begun) || full.len() <= begun.len())
        });
    }

    /// Nothing came for a while. A letter that never came was not one for the line.
    pub fn settle(&mut self) {
        self.unsure = 0;
        self.ahead.clear();
    }

    /// The pause is over. Whether there is something to draw now, or no longer.
    pub fn offer(&mut self, history: &History, folder: Option<&str>) -> bool {
        self.settle();
        let before = self.full.take();
        if self.is_quiet {
            return before.is_some();
        }
        let seen = self.seen.as_deref().unwrap_or_default();
        self.full = history.suggest(seen, folder).map(str::to_owned);
        self.full != before
    }

    pub fn hide(&mut self) {
        self.full = None;
    }

    /// What stands after the cursor.
    pub fn shown(&self) -> Option<&str> {
        self.full.as_deref()?.strip_prefix(self.seen.as_deref()?)
    }

    /// What has to be typed for it, or for the next word of it. `None` when the key is not for it.
    pub fn take(&mut self, is_word: bool) -> Option<String> {
        if self.unsure > 0 {
            return None;
        }
        let begun = self.begun()?;
        let rest = self.full.as_deref()?.strip_prefix(&begun)?;
        let end = if is_word { next_word(rest) } else { rest.len() };
        let taken = rest[..end].to_owned();
        self.ahead.push_str(&taken);
        Some(taken).filter(|taken| !taken.is_empty())
    }
}

/// Up to the end of the next word, with the spaces before it.
fn next_word(text: &str) -> usize {
    let word = text.trim_start();
    let spaces = text.len() - word.len();
    spaces + word.find(char::is_whitespace).unwrap_or(word.len())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use rmote_core::Done;

    use super::*;

    fn line(text: &str, cursor: usize) -> Line {
        Line {
            text: text.to_owned(),
            cursor,
            row: 0,
            column: 2,
            columns: 80,
            has_suggestion: false,
        }
    }

    fn history() -> History {
        let mut history = History::default();
        for command in ["systemctl status nginx", "make all"] {
            history.add(Done {
                command: command.to_owned(),
                ..Done::default()
            });
        }
        history
    }

    fn begun(text: &str) -> Ghost {
        let mut ghost = Ghost::default();
        assert!(ghost.see(Some(&line(text, text.len()))));
        ghost.offer(&history(), None);
        ghost
    }

    #[test]
    fn it_stays_while_the_letters_agree() {
        let mut ghost = begun("sys");
        assert_eq!(ghost.shown(), Some("temctl status nginx"));
        assert!(!ghost.see(Some(&line("sys", 3))));
        assert!(ghost.see(Some(&line("syst", 4))));
        assert_eq!(ghost.shown(), Some("emctl status nginx"));
        ghost.see(Some(&line("syst ", 5)));
        assert_eq!(ghost.shown(), None);
    }

    #[test]
    fn no_ghost_inside_a_line() {
        let mut ghost = begun("sys");
        ghost.see(Some(&line("sys", 1)));
        assert_eq!(ghost.shown(), None);
        assert_eq!(ghost.take(false), None);
        ghost.offer(&history(), None);
        assert_eq!(ghost.shown(), None);
        ghost.see(None);
        assert!(!ghost.offer(&history(), None));
    }

    #[test]
    fn a_word_can_be_taken() {
        let mut ghost = begun("sys");
        assert_eq!(ghost.take(true).as_deref(), Some("temctl"));
        // The server has not shown the first one yet.
        assert_eq!(ghost.take(true).as_deref(), Some(" status"));
        assert_eq!(ghost.shown(), Some("temctl status nginx"));
        ghost.see(Some(&line("systemctl", 9)));
        assert_eq!(ghost.take(true).as_deref(), Some(" nginx"));
        assert_eq!(ghost.take(true), None);
    }

    #[test]
    fn letters_on_their_way_are_not_typed_twice() {
        let mut ghost = begun("sys");
        ghost.type_letters("te");
        assert_eq!(ghost.take(false).as_deref(), Some("mctl status nginx"));
        assert_eq!(ghost.take(false), None);
        let mut ghost = begun("sys");
        ghost.type_letters("x");
        assert_eq!(ghost.take(false), None);
        // Nobody knows what another key makes of the line.
        let mut ghost = begun("sys");
        ghost.press();
        assert_eq!(ghost.take(false), None);
        ghost.see(Some(&line("syst", 4)));
        assert_eq!(ghost.take(false).as_deref(), Some("emctl status nginx"));
    }
}
