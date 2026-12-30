//! Types one line into a fresh shell, by which it marks its commands, and hides that line.
//!
//! Nobody has asked for it, so it has to be sure: what waits is a prompt of the shell, and the user
//! has nothing on the line. If the shell does not answer with a mark, everything is shown after all.

use std::time::{Duration, Instant};

use rmote_core::{ShellKind, hook, hook_here};

/// So long nothing new came: then the prompt is complete.
const REST: Duration = Duration::from_millis(200);
/// The shell has so long to answer.
const PATIENCE: Duration = Duration::from_secs(3);
/// Between the first mark and the end of the prompt.
const PROMPT: Duration = Duration::from_millis(200);
/// More is no echo of one line.
const HELD: usize = 64 * 1024;

/// What the user has typed since the shell is there. Shared with whoever writes to the shell, so that
/// nothing comes between a look at it and the line.
#[derive(Debug, Default)]
pub struct Typed {
    /// Letters stand on the line.
    is_begun: bool,
    /// Something was run, and nobody knows what reads the line now.
    has_run: bool,
    /// An empty line went out, and nothing came back yet.
    waits: bool,
}

impl Typed {
    pub fn note(&mut self, bytes: &[u8]) {
        for byte in bytes {
            if *byte != b'\r' && *byte != b'\n' {
                self.is_begun = true;
            } else if self.is_begun {
                self.has_run = true;
            } else {
                self.waits = true;
            }
        }
    }

    /// The user has begun to do something.
    pub fn is_used(&self) -> bool {
        self.is_begun || self.has_run
    }

    pub fn hears(&mut self) {
        self.waits = false;
    }
}

/// How the line looks on which the cursor stands.
#[derive(Clone, Debug, Default)]
pub struct Look {
    /// The letters before the cursor.
    pub before: String,
    /// The program has said that it reads lines: `ESC [ ? 2004 h`.
    pub reads_lines: bool,
    pub is_full_screen: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    Type(Vec<u8>),
    Show(Vec<u8>),
}

#[derive(Debug)]
enum Phase {
    /// `since` is when the last output came, until it was looked at.
    Listens {
        since: Option<Instant>,
    },
    Hides {
        since: Instant,
        held: Vec<u8>,
        /// Where the first mark is, and when it came.
        mark: Option<(usize, Instant)>,
    },
    Over,
}

#[derive(Debug)]
pub struct Hooking {
    word: String,
    line: Option<String>,
    /// The user wants it, whatever the line looks like.
    is_wanted: bool,
    phase: Phase,
}

impl Hooking {
    pub fn new(word: String) -> Self {
        Self {
            word,
            line: None,
            is_wanted: false,
            phase: Phase::Listens { since: None },
        }
    }

    /// Which shell it is. `None` is one that is left alone.
    pub fn knows(&mut self, kind: Option<ShellKind>, now: Instant) {
        self.line = kind.map(|kind| hook(kind, &self.word));
        match &mut self.phase {
            Phase::Listens { since } if self.line.is_some() => {
                since.get_or_insert(now);
            }
            phase => *phase = Phase::Over,
        }
    }

    /// The user has gone into another shell, and wants its commands marked as well.
    pub fn here(&mut self, now: Instant) {
        if !matches!(self.phase, Phase::Hides { .. }) {
            self.line = Some(hook_here(&self.word));
            self.is_wanted = true;
            self.phase = Phase::Listens { since: Some(now) };
        }
    }

    /// What of the output may be seen now.
    pub fn take(&mut self, bytes: Vec<u8>, now: Instant) -> Vec<u8> {
        match &mut self.phase {
            Phase::Over => bytes,
            Phase::Listens { since } => {
                *since = Some(now);
                bytes
            }
            Phase::Hides { held, mark, .. } => {
                held.extend(bytes);
                if mark.is_none() {
                    *mark = first_mark(held, &self.word).map(|at| (at, now));
                }
                let prompt = mark.and_then(|(at, _)| prompt_after(&held[at..], &self.word));
                if let (Some((at, _)), Some(prompt)) = (*mark, prompt) {
                    let lines = prompt.iter().filter(|byte| **byte == b'\n').count();
                    let shown = instead(lines, &held[at..]);
                    self.phase = Phase::Over;
                    return shown;
                }
                if held.len() > HELD {
                    return self.give_up();
                }
                Vec::new()
            }
        }
    }

    /// When to `look` again.
    pub fn due(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Listens { since } => self.line.as_ref().and(*since).map(|since| since + REST),
            Phase::Hides {
                mark: Some((_, came)),
                ..
            } => Some(*came + PROMPT),
            Phase::Hides { since, .. } => Some(*since + PATIENCE),
            Phase::Over => None,
        }
    }

    pub fn look(&mut self, now: Instant, typed: &Typed, look: &Look) -> Option<Act> {
        if self.due().is_none_or(|due| now < due) {
            return None;
        }
        if let Phase::Hides { .. } = self.phase {
            return Some(Act::Show(self.give_up()));
        }
        // The next output is looked at again.
        self.phase = Phase::Listens { since: None };
        if typed.has_run && !self.is_wanted {
            self.phase = Phase::Over;
            return None;
        }
        let is_free = self.is_wanted || !typed.is_begun && !typed.waits && is_prompt(look);
        if look.is_full_screen || !is_free {
            return None;
        }
        let line = self.line.take()?;
        self.phase = Phase::Hides {
            since: now,
            held: Vec::new(),
            mark: None,
        };
        Some(Act::Type(line.into_bytes()))
    }

    /// What was kept back until now. Nothing is any more.
    pub fn give_up(&mut self) -> Vec<u8> {
        match std::mem::replace(&mut self.phase, Phase::Over) {
            Phase::Hides {
                held,
                mark: Some((at, _)),
                ..
            } => instead(0, &held[at..]),
            Phase::Hides { held, .. } => held,
            _ => Vec::new(),
        }
    }
}

/// The new prompt in the place of the old one, which had so many line ends.
fn instead(lines: usize, bytes: &[u8]) -> Vec<u8> {
    let up = match lines {
        0 => String::new(),
        lines => format!("\x1b[{lines}A"),
    };
    [format!("\r{up}\x1b[J").as_bytes(), bytes].concat()
}

const SIGN: &[u8] = b"\x1b]133;";

fn find(bytes: &[u8], part: &[u8]) -> Option<usize> {
    bytes.windows(part.len()).position(|window| window == part)
}

/// A mark of this shell. Others have none of the word.
fn first_mark(bytes: &[u8], word: &str) -> Option<usize> {
    let end = format!(";{word}\x07");
    let mut from = 0;
    while let Some(at) = find(&bytes[from..], SIGN) {
        let start = from + at;
        let said = &bytes[start + SIGN.len()..];
        let stop = said.iter().position(|byte| matches!(byte, 0x07 | 0x1b))?;
        if said[..=stop].ends_with(end.as_bytes()) {
            return Some(start);
        }
        from = start + SIGN.len();
    }
    None
}

/// What stands between the marks of a prompt, when both are there.
fn prompt_after<'a>(bytes: &'a [u8], word: &str) -> Option<&'a [u8]> {
    let sign = |letter| format!("\x1b]133;{letter};{word}\x07").into_bytes();
    let (start, end) = (sign('A'), sign('B'));
    let from = find(bytes, &start)? + start.len();
    let rest = &bytes[from..];
    Some(&rest[..find(rest, &end)?])
}

/// Whether a shell waits here, and nobody who wants to know something.
fn is_prompt(look: &Look) -> bool {
    let text = look.before.trim_end();
    let small = text.to_lowercase();
    let asks = ["password", "passphrase", "passcode"];
    if text.is_empty() || text.ends_with([':', '?']) || asks.iter().any(|word| small.contains(word))
    {
        return false;
    }
    // Every shell of today says it. A menu does not.
    look.reads_lines
        || text.ends_with(['$', '#', '%', '❯', '➜']) && look.before.len() <= text.len() + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORD: &str = "w0rd";

    fn look(before: &str) -> Look {
        Look {
            before: before.to_owned(),
            ..Look::default()
        }
    }

    fn mark(sign: &str) -> String {
        format!("\x1b]133;{sign};{WORD}\x07")
    }

    /// One that has typed its line at this moment.
    fn hides(now: Instant) -> Hooking {
        let mut hooking = Hooking::new(WORD.to_owned());
        hooking.knows(Some(ShellKind::Bash), now);
        let act = hooking.look(now + REST, &Typed::default(), &look("$ "));
        assert_eq!(
            act,
            Some(Act::Type(hook(ShellKind::Bash, WORD).into_bytes()))
        );
        hooking
    }

    #[test]
    fn the_hidden_line_is_never_seen() {
        let now = Instant::now();
        let prompt = format!("{}{}one\r\ntwo $ {}", mark("D;0"), mark("A"), mark("B"));
        let echo = " __rmote_ended() { printf '\\e]133;D;%s;w0rd\\a' }\r\n\x1b]133;D;0\x07";
        let answer = format!("{echo}{prompt}ls").into_bytes();
        // However it is cut, the same is seen.
        for size in 1..answer.len() {
            let mut hooking = hides(now);
            let mut seen = Vec::new();
            for piece in answer.chunks(size) {
                seen.extend(hooking.take(piece.to_vec(), now));
            }
            let wanted = format!("\r\x1b[1A\x1b[J{prompt}ls");
            assert_eq!(String::from_utf8(seen).unwrap(), wanted, "{size}");
            assert_eq!(hooking.due(), None);
        }
    }

    #[test]
    fn it_waits_until_the_prompt_is_complete() {
        let now = Instant::now();
        let mut hooking = Hooking::new(WORD.to_owned());
        assert_eq!(hooking.take(b"Welcome".to_vec(), now), b"Welcome");
        assert_eq!(hooking.due(), None);
        hooking.knows(Some(ShellKind::Bash), now);
        let later = now + REST / 2;
        hooking.take(b"\r\n$ ".to_vec(), later);
        assert_eq!(hooking.due(), Some(later + REST));
        let free = Typed::default();
        assert_eq!(hooking.look(now + REST, &free, &look("$ ")), None);
        assert!(hooking.look(later + REST, &free, &look("$ ")).is_some());
    }

    #[test]
    fn nothing_is_sent_where_no_shell_waits() {
        let ready = |before| Look {
            reads_lines: true,
            ..look(before)
        };
        let full = Look {
            is_full_screen: true,
            ..look("$ ")
        };
        for other in [
            look("Password: "),
            look("Enter passphrase $ "),
            look("(current) UNIX password:"),
            look("Choose 1-3> "),
            look("Your choice: "),
            look("Continue?"),
            look("Last login: today"),
            look("$   "),
            look(""),
            ready("New password: "),
            ready(""),
            full,
        ] {
            let now = Instant::now();
            let mut hooking = Hooking::new(WORD.to_owned());
            hooking.knows(Some(ShellKind::Bash), now);
            let act = hooking.look(now + REST, &Typed::default(), &other);
            assert_eq!(act, None, "{other:?}");
            // It looks again only when something new has come.
            assert_eq!(hooking.due(), None);
            hooking.take(b"$ ".to_vec(), now + REST);
            let act = hooking.look(now + 2 * REST, &Typed::default(), &look("$ "));
            assert!(act.is_some(), "{other:?}");
        }
        for prompt in ["me@web:~$ ", "#", "web% ", "~ ❯ "] {
            assert!(is_prompt(&look(prompt)), "{prompt}");
        }
        assert!(is_prompt(&ready("➜  shop git:(main) ✗ ")));
        assert!(is_prompt(&ready("C> ")));
    }

    #[test]
    fn nothing_is_put_into_a_line_that_the_user_has_begun() {
        let now = Instant::now();
        let act = |typed: &[u8], hears: bool| {
            let mut noted = Typed::default();
            noted.note(typed);
            if hears {
                noted.hears();
            }
            let mut hooking = Hooking::new(WORD.to_owned());
            hooking.knows(Some(ShellKind::Bash), now);
            let act = hooking.look(now + REST, &noted, &look("$ "));
            (act.is_some(), matches!(hooking.phase, Phase::Over))
        };
        assert_eq!(act(b"", false), (true, false));
        assert_eq!(act(b"l", true), (false, false));
        // It may be a program of its own that waits now.
        assert_eq!(act(b"python\r", true), (false, true));
        // An empty line does nothing, as soon as the next prompt is there.
        assert_eq!(act(b"\r", false), (false, false));
        assert_eq!(act(b"\r", true), (true, false));
    }

    #[test]
    fn without_an_answer_everything_is_shown() {
        let now = Instant::now();
        let mut hooking = hides(now);
        let typed = now + REST;
        assert_eq!(hooking.take(b"sh: syntax error\r\n$ ".to_vec(), typed), b"");
        assert_eq!(hooking.look(typed, &Typed::default(), &look("$ ")), None);
        let act = hooking.look(typed + PATIENCE, &Typed::default(), &look("$ "));
        assert_eq!(act, Some(Act::Show(b"sh: syntax error\r\n$ ".to_vec())));
        assert_eq!(hooking.take(b"more".to_vec(), typed + PATIENCE), b"more");
        assert_eq!(hooking.due(), None);
        // A flood is no answer.
        let mut hooking = hides(now);
        assert_eq!(hooking.take(vec![b'x'; HELD + 1], now).len(), HELD + 1);
    }

    #[test]
    fn a_prompt_without_an_end_is_shown_soon() {
        let now = Instant::now();
        let mut hooking = hides(now);
        let said = format!("echo\r\n{}\x1b[c", mark("D;0"));
        assert_eq!(hooking.take(said.into_bytes(), now), b"");
        let act = hooking.look(now + PROMPT, &Typed::default(), &look("$ "));
        let wanted = format!("\r\x1b[J{}\x1b[c", mark("D;0"));
        assert_eq!(act, Some(Act::Show(wanted.into_bytes())));
    }

    #[test]
    fn an_unknown_shell_is_left_alone() {
        let now = Instant::now();
        let mut hooking = Hooking::new(WORD.to_owned());
        hooking.knows(None, now);
        assert_eq!(hooking.due(), None);
        // Until the user wants it.
        hooking.here(now);
        let act = hooking.look(now + REST, &Typed::default(), &look("root:/> "));
        assert!(matches!(act, Some(Act::Type(_))));
    }
}
