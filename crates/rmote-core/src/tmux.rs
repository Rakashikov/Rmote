//! What tmux says in its control mode, and what it is told. Only text: nobody is connected here.

use std::time::Duration;

/// Longer lines are no lines of tmux.
const LINE: usize = 1024 * 1024;
/// Bytes that go into one command. A line of tmux must not become too long.
const KEYS: usize = 256;
/// Lines that come back after a loss, as many as a terminal keeps.
const LINES: usize = 10_000;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    /// A program in this pane has written something.
    Output(String, Vec<u8>),
    /// To a command of ours, in the order of the commands.
    Answer {
        is_fine: bool,
        lines: Vec<Vec<u8>>,
    },
    Exit(String),
    /// Before tmux itself: from the script that starts it.
    Script(String),
}

/// Bytes may be cut anywhere.
#[derive(Default)]
pub(crate) struct Control {
    line: Vec<u8>,
    /// What stands behind `%begin`, and the lines since then.
    block: Option<(Vec<u8>, Vec<Vec<u8>>)>,
}

impl Control {
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<Heard> {
        let mut heard = Vec::new();
        for piece in bytes.split_inclusive(|byte| *byte == b'\n') {
            if self.line.len() + piece.len() <= LINE {
                self.line.extend_from_slice(piece);
            }
            if piece.ends_with(b"\n") {
                let mut line = std::mem::take(&mut self.line);
                while matches!(line.last(), Some(b'\n' | b'\r')) {
                    line.pop();
                }
                heard.extend(self.read(line));
            }
        }
        heard
    }

    fn read(&mut self, line: Vec<u8>) -> Option<Heard> {
        if let Some((about, lines)) = &mut self.block {
            // The text of a program may look like an end, but it does not know the numbers.
            let end = line
                .strip_prefix(b"%end ")
                .map(|about| (true, about))
                .or_else(|| line.strip_prefix(b"%error ").map(|about| (false, about)));
            let Some((is_fine, _)) = end.filter(|(_, end)| end == about) else {
                lines.push(line);
                return None;
            };
            // The last number tells whether we have asked, or tmux says it by itself.
            let is_ours = about.ends_with(b" 1");
            let lines = std::mem::take(lines);
            self.block = None;
            return is_ours.then_some(Heard::Answer { is_fine, lines });
        }
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        if let Some(about) = line.strip_prefix(b"%begin ") {
            self.block = Some((about.to_vec(), Vec::new()));
        } else if let Some(said) = line.strip_prefix(b"%output ") {
            let at = said.iter().position(|byte| *byte == b' ')?;
            return Some(Heard::Output(text(&said[..at]), plain(&said[at + 1..])));
        } else if let Some(why) = line.strip_prefix(b"%exit") {
            return Some(Heard::Exit(text(why).trim().to_owned()));
        } else if let Some(said) = line.strip_prefix(b"rmote-") {
            return Some(Heard::Script(text(said)));
        }
        None
    }
}

/// `\ooo` is one byte.
fn plain(said: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(said.len());
    let mut rest = said;
    while let [first, after @ ..] = rest {
        rest = after;
        if *first == b'\\'
            && let [
                a @ b'0'..=b'3',
                b @ b'0'..=b'7',
                c @ b'0'..=b'7',
                after @ ..,
            ] = rest
        {
            bytes.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
            rest = after;
        } else {
            bytes.push(*first);
        }
    }
    bytes
}

/// Types these bytes, whatever they are.
pub(crate) fn keys(pane: &str, bytes: &[u8]) -> String {
    let mut lines = String::new();
    for piece in bytes.chunks(KEYS) {
        lines += &format!("send-keys -t {pane} -H");
        for byte in piece {
            lines += &format!(" {byte:02x}");
        }
        lines.push('\n');
    }
    lines
}

pub(crate) fn size(columns: u16, lines: u16) -> String {
    format!("refresh-client -C {columns}x{lines}\n")
}

/// Its answer is what [`About::read`] reads.
pub(crate) const ABOUT: &str = "display-message -p '#{pane_id}|#{alternate_on}|#{cursor_x}|\
#{cursor_y}|#{cursor_flag}|#{keypad_cursor_flag}|#{keypad_flag}|#{mouse_standard_flag}|\
#{mouse_button_flag}|#{mouse_any_flag}|#{mouse_sgr_flag}|#{scroll_region_upper}|\
#{scroll_region_lower}|#{pane_height}|#{history_size}|#{insert_flag}|#{wrap_flag}'";

/// Where a pane stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct About {
    pub(crate) pane: String,
    pub(crate) is_full_screen: bool,
    pub(crate) cursor: (u16, u16),
    /// What puts a terminal into the same state.
    pub(crate) modes: Vec<u8>,
    pub(crate) has_history: bool,
}

impl About {
    pub(crate) fn read(lines: &[Vec<u8>]) -> Option<Self> {
        let line = String::from_utf8_lossy(lines.first()?).into_owned();
        let fields: Vec<&str> = line.split('|').collect();
        let number = |ix: usize| fields.get(ix)?.parse::<u16>().ok();
        let is_on = |ix: usize| fields.get(ix) == Some(&"1");
        let pane = fields.first().filter(|pane| {
            let number = pane.strip_prefix('%');
            number.is_some_and(|it| !it.is_empty() && it.bytes().all(|it| it.is_ascii_digit()))
        })?;
        let mut modes = String::new();
        for (ix, code) in [(4, "?25"), (5, "?1"), (7, "?1000"), (8, "?1002")]
            .into_iter()
            .chain([(9, "?1003"), (10, "?1006"), (15, "4"), (16, "?7")])
        {
            modes += &format!("\x1b[{code}{}", if is_on(ix) { 'h' } else { 'l' });
        }
        modes += if is_on(6) { "\x1b=" } else { "\x1b>" };
        // As a whole it is no region.
        modes += "\x1b[r";
        if let (Some(top), Some(bottom), Some(height)) = (number(11), number(12), number(13))
            && (top > 0 || bottom.saturating_add(1) < height)
        {
            modes += &format!("\x1b[{};{}r", top + 1, bottom.saturating_add(1));
        }
        Some(Self {
            pane: (*pane).to_owned(),
            is_full_screen: is_on(1),
            cursor: (number(2)?, number(3)?),
            modes: modes.into_bytes(),
            // It may have more lines than fit into a small number.
            has_history: fields.get(14).is_some_and(|count| *count != "0"),
        })
    }
}

/// Everything that is there, in one breath. The answers: [`About`], the lines, the rows of the screen,
/// and those that a full screen hides.
pub(crate) fn picture(about: &About) -> String {
    let pane = &about.pane;
    let end = if about.is_full_screen { " -E -1" } else { "" };
    format!(
        "{ABOUT} ; capture-pane -p -e -J -t {pane} -S -{LINES}{end} ; \
         capture-pane -p -e -t {pane} -S 0 ; capture-pane -p -e -a -q -t {pane}\n"
    )
}

/// One that is on the server, whether somebody looks at it or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptSession {
    /// By which it is found again. It is the word of its marks, too.
    pub word: String,
    /// What runs in it now.
    pub command: String,
    pub folder: Vec<u8>,
    pub age: Duration,
    /// Since it has written something.
    pub quiet: Duration,
    /// Some RMote shows it already.
    pub is_taken: bool,
}

pub(crate) const NAME: &str = "rmote-";

pub(crate) fn is_word(word: &str) -> bool {
    (1..=64).contains(&word.len()) && word.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// The time there, and then a line for each. What is not ours is passed over.
pub(crate) fn read_list(said: &[u8]) -> Vec<KeptSession> {
    let mut lines = said.split(|byte| *byte == b'\n');
    let now = lines.next().and_then(|line| {
        let line = String::from_utf8_lossy(line);
        line.trim().parse::<u64>().ok()
    });
    let Some(now) = now else {
        return Vec::new();
    };
    let one = |line: &[u8]| {
        let mut parts = line.splitn(6, |byte| *byte == b'|');
        let mut text = || Some(String::from_utf8_lossy(parts.next()?).into_owned());
        let word = text()?.strip_prefix(NAME)?.to_owned();
        let is_taken = text()? != "0";
        let mut since = || {
            Some(Duration::from_secs(
                now.saturating_sub(text()?.parse().ok()?),
            ))
        };
        let (age, quiet) = (since()?, since()?);
        let command = text()?;
        let folder = parts.next()?;
        let folder = folder.strip_suffix(b"\r").unwrap_or(folder).to_vec();
        is_word(&word).then_some(KeptSession {
            word,
            command: crate::shown(command.as_bytes()),
            folder,
            age,
            quiet,
            is_taken,
        })
    };
    let mut all: Vec<_> = lines.filter_map(one).collect();
    all.sort_by_key(|one| one.quiet);
    all
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    #[test]
    fn output_is_unpacked_however_it_is_cut() {
        let said = "%begin 5 7 0\n%end 5 7 0\n%session-changed $0 rmote-a\n\
                    %output %3 \\033]133;A;w\\007при\\134вет\\015\\012\n%exit\n";
        for size in 1..said.len() {
            let mut control = Control::default();
            let mut heard = Vec::new();
            for piece in said.as_bytes().chunks(size) {
                heard.extend(control.feed(piece));
            }
            let text = "\x1b]133;A;w\x07при\\вет\r\n".as_bytes().to_vec();
            let wanted = [
                Heard::Output("%3".to_owned(), text),
                Heard::Exit(String::new()),
            ];
            assert_eq!(heard, wanted, "{size}");
        }
    }

    #[test]
    fn answers_are_told_apart_from_output() {
        let mut control = Control::default();
        // A line of the captured text looks like an end, and like output.
        let said = b"%begin 5 8 1\nfirst\n%end 5 7 1\n%output %3 x\n%end 5 8 1\n\
                     %begin 6 9 1\nno such pane\n%error 6 9 1\n";
        let lines = |lines: &[&str]| lines.iter().map(|line| line.as_bytes().to_vec()).collect();
        let wanted = [
            Heard::Answer {
                is_fine: true,
                lines: lines(&["first", "%end 5 7 1", "%output %3 x"]),
            },
            Heard::Answer {
                is_fine: false,
                lines: lines(&["no such pane"]),
            },
        ];
        assert_eq!(control.feed(said), wanted);
    }

    #[test]
    fn a_line_without_end_does_not_fill_the_memory() {
        let mut control = Control::default();
        for _ in 0..64 {
            assert_eq!(control.feed(&vec![b'x'; 100_000]), []);
        }
        assert!(control.line.len() <= LINE);
        control.feed(b"\n");
        assert_eq!(
            control.feed(b"%exit gone\n"),
            [Heard::Exit("gone".to_owned())]
        );
    }

    #[test]
    fn every_byte_can_be_typed() {
        assert_eq!(keys("%3", b"l;\r\xff"), "send-keys -t %3 -H 6c 3b 0d ff\n");
        let long = keys("%3", &[b'a'; 600]);
        assert_eq!(long.lines().count(), 3);
        assert_eq!(long.matches(" 61").count(), 600);
        assert_eq!(keys("%3", b""), "");
    }

    #[test]
    fn a_pane_tells_how_it_stands() {
        let read = |line: &str| About::read(&[line.as_bytes().to_vec()]);
        let vim = read("%12|1|4|2|1|1|1|0|1|0|1|2|20|24|70000|0|1").unwrap();
        assert!(vim.is_full_screen && vim.has_history);
        assert_eq!((vim.pane.as_str(), vim.cursor), ("%12", (4, 2)));
        let modes = String::from_utf8(vim.modes).unwrap();
        for mode in [
            "[?25h", "[?1h", "[?1000l", "[?1002h", "[?1006h", "\x1b=", "[3;21r", "[?7h",
        ] {
            assert!(modes.contains(mode), "{mode}");
        }
        let shell = read("%0|0|6|6|0|0|0|0|0|0|0|0|23|24|0|0|1").unwrap();
        let modes = String::from_utf8(shell.modes).unwrap();
        assert!(
            modes.contains("[?25l") && modes.ends_with("\x1b>\x1b[r"),
            "{modes:?}"
        );
        for strange in ["", "%|1|1|1", "%1; kill-server|0|1|1", "%1|0|x|1"] {
            assert_eq!(read(strange), None, "{strange}");
        }
    }

    #[test]
    fn those_that_wait_are_listed() {
        let said = b"1000\nrmote-ab12|0|400|900|ffmpeg|/srv/a|b\nmine|1|1|1|vim|/\n\
                     rmote-cd34|1|100|990|bash|/home\nrmote-../x|0|1|1|sh|/\nrmote-ef|0\n";
        let all = read_list(said);
        let seen: Vec<_> = all.iter().map(|one| (&*one.word, one.is_taken)).collect();
        assert_eq!(seen, [("cd34", true), ("ab12", false)]);
        assert_eq!(all[1].folder, b"/srv/a|b");
        assert_eq!((all[1].age.as_secs(), all[1].quiet.as_secs()), (600, 100));
        assert_eq!(read_list(b"no server running"), []);
    }
}
