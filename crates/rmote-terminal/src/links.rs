//! What in the text can be opened: addresses and paths. It only says how something looks. Whether a
//! path is there, the server has to say.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Begins with `http://` or `https://`.
    Web(String),
    Path {
        /// As it was printed: it may begin with `~/`, or be relative.
        path: Vec<u8>,
        line: Option<u32>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub target: Target,
    /// Rows of the view, and which columns of them.
    pub cells: Vec<(u16, Range<u16>)>,
    /// Where the shell was when the command of this row began, if it told.
    pub folder: Option<Vec<u8>>,
    /// The text may say something else than the address.
    pub is_hidden: bool,
}

/// Where the text of a command comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Away {
    No,
    /// Another shell on this machine: nobody knows its folder and its home.
    User,
    /// Its files are not those of this machine.
    Machine,
}

/// Whether a command leads into another shell or onto another machine.
pub(crate) fn away(command: &str) -> Away {
    let parts = command.split([';', '|', '&', '\n', '(', ')', '`']);
    let parts = parts.map(|part| away_with(&part.split_whitespace().collect::<Vec<_>>()));
    parts.max().unwrap_or(Away::No)
}

fn away_with(words: &[&str]) -> Away {
    let [first, rest @ ..] = words else {
        return Away::No;
    };
    let is_option = |word: &&str| word.starts_with('-');
    let name = first.rsplit('/').next().unwrap_or(first);
    match name {
        // `TERM=xterm ssh db`
        _ if first.contains('=') => away_with(rest),
        "sudo" | "doas" => {
            let mut rest = rest;
            while let [option, more @ ..] = rest
                && is_option(option)
            {
                let is_short = !option.starts_with("--");
                if matches!(*option, "--login" | "--shell")
                    || is_short && option.contains(['i', 's'])
                {
                    return Away::User;
                }
                let takes_a_word =
                    is_short && option.ends_with(['u', 'g', 'h', 'p', 'C', 'D', 'R']);
                rest = more.get(usize::from(takes_a_word)..).unwrap_or_default();
            }
            away_with(rest)
        }
        "env" | "exec" | "command" | "nohup" | "time" | "nice" | "then" | "do" | "if" | "while"
        | "!" => {
            let options = rest.iter().take_while(|word| is_option(word)).count();
            away_with(&rest[options..])
        }
        "ssh" | "autossh" | "sshpass" | "mosh" | "telnet" | "rlogin" | "rsh" | "nsenter"
        | "chroot" | "machinectl" | "vagrant" | "virsh" | "lxc" | "incus" | "pct" | "distrobox"
        | "toolbox" | "adb" => Away::Machine,
        "docker" | "docker-compose" | "podman" | "podman-compose" | "nerdctl" | "kubectl"
        | "oc" => {
            let goes_in = |word: &&str| ["exec", "run", "attach", "debug", "logs"].contains(word);
            if rest.iter().any(goes_in) {
                Away::Machine
            } else {
                Away::No
            }
        }
        "su" | "newgrp" => Away::User,
        // With a script they come back by themselves, and in the same folder.
        "sh" | "bash" | "dash" | "ash" | "zsh" | "fish" | "ksh"
            if rest.iter().all(|word| is_option(word) && *word != "-c") =>
        {
            Away::User
        }
        _ => Away::No,
    }
}

/// What can be opened at one letter of a line, and which letters belong to it.
pub(crate) fn find(text: &[char], at: usize) -> Option<(Range<usize>, Target)> {
    let mut found = Reader { text, last: 0..0 };
    let mut from = 0;
    // Nothing that begins behind it is of interest.
    while from <= at && from < text.len() {
        let (next, link) = found.step(from);
        if let Some(link) = link.filter(|(range, _)| range.contains(&at)) {
            return Some(link);
        }
        from = next.max(from + 1);
    }
    None
}

struct Reader<'a> {
    text: &'a [char],
    /// The word before.
    last: Range<usize>,
}

type Found = Option<(Range<usize>, Target)>;

impl Reader<'_> {
    /// What begins here, and where to go on.
    fn step(&mut self, from: usize) -> (usize, Found) {
        let letter = self.text[from];
        let before = from.checked_sub(1).map(|ix| self.text[ix]);
        if before.is_none_or(|before| !before.is_alphanumeric())
            && let Some(length) = scheme(&self.text[from..])
        {
            let end = self.address_end(from);
            // Without a server it is none.
            let link = (end > from + length).then(|| (from..end, self.web(from..end)));
            return (end.max(from + length), link);
        }
        let may_open =
            before.is_none_or(|before| before.is_whitespace() || "([{=:,".contains(before));
        if matches!(letter, '"' | '\'')
            && may_open
            && let Some((end, link)) = self.quoted(from)
        {
            return (end, Some(link));
        }
        if is_stop(letter) {
            return (from + 1, None);
        }
        let end = self.word_end(from);
        let link = self.word(from..end);
        self.last = from..end;
        let next = link.as_ref().map_or(end, |(range, _)| range.end.max(end));
        (next, link)
    }

    fn word_end(&self, from: usize) -> usize {
        let mut end = from;
        while let Some(letter) = self.text.get(end) {
            let next = self.text.get(end + 1);
            if *letter == '\\' && next.is_some_and(|next| next.is_whitespace()) {
                end += 2;
            } else if is_stop(*letter) {
                break;
            } else {
                end += 1;
            }
        }
        end
    }

    fn word(&self, word: Range<usize>) -> Found {
        let text = &self.text[word.clone()];
        if let Some(link) = self.server(&word) {
            return Some(link);
        }
        // `javascript:…`, `ssh:…`, and `me@web:/srv` is on another server.
        let is_elsewhere = self.last.end + 1 == word.start
            && self.text[self.last.end] == ':'
            && is_name(&self.text[self.last.clone()]);
        if is_elsewhere {
            return None;
        }
        let mut length = text.len();
        while length > 0 && matches!(text[length - 1], '.' | '!' | '…') {
            if text[..length].ends_with(&['/', '.', '.']) {
                break;
            }
            length -= 1;
        }
        let path = plain(&text[..length]);
        if !is_path(&path) {
            return None;
        }
        let end = word.start + length;
        let (line, end) = self.line_after(end).unwrap_or((None, end));
        Some((word.start..end, path_to(&path, line)))
    }

    /// `:58`, `:58:12`, or what Python says.
    fn line_after(&self, end: usize) -> Option<(Option<u32>, usize)> {
        let rest = &self.text[end..];
        let number = |from: usize| {
            let digits = rest
                .get(from..)?
                .iter()
                .take_while(|one| one.is_ascii_digit());
            let digits: String = digits.collect();
            let line = digits.parse::<u32>().ok().filter(|line| *line > 0)?;
            Some((line, from + digits.len()))
        };
        if rest.first() == Some(&':') {
            let (line, mut length) = number(1)?;
            if rest.get(length) == Some(&':')
                && let Some((_, more)) = number(length + 1)
            {
                length = more;
            }
            return Some((Some(line), end + length));
        }
        let python: Vec<char> = "\", line ".chars().collect();
        let (line, _) = rest.starts_with(&python).then(|| number(python.len()))??;
        Some((Some(line), end))
    }

    /// `10.0.0.5:8080`
    fn server(&self, word: &Range<usize>) -> Found {
        let name: String = self.text[word.clone()].iter().collect();
        let address: std::net::Ipv4Addr = name.parse().ok()?;
        if address.is_unspecified() || self.text.get(word.end) != Some(&':') {
            return None;
        }
        let digits = self.text[word.end + 1..].iter();
        let digits: String = digits.take_while(|one| one.is_ascii_digit()).collect();
        digits.parse::<u16>().ok().filter(|port| *port > 0)?;
        let mut end = word.end + 1 + digits.len();
        match self.text.get(end) {
            Some('/') => end = self.address_end(word.start),
            Some(letter) if letter.is_alphanumeric() => return None,
            _ => {}
        }
        let address: String = self.text[word.start..end].iter().collect();
        Some((word.start..end, Target::Web(format!("http://{address}"))))
    }

    /// Only what a word could not be: with spaces, brackets and the like in it.
    fn quoted(&self, from: usize) -> Option<(usize, (Range<usize>, Target))> {
        let quote = self.text[from];
        let rest = &self.text[from + 1..];
        let length = rest.iter().position(|letter| *letter == quote)?;
        let text: String = rest[..length].iter().collect();
        let is_rooted = ["/", "~/", "./", "../"]
            .iter()
            .any(|root| text.starts_with(root));
        // `ls` takes these quotes. The others are around sentences, too.
        let is_whole = (is_rooted || quote == '\'')
            && text.contains(|letter| letter != ':' && is_stop(letter))
            && !text.contains("://")
            && text.trim() == text
            && is_path(&text);
        let range = from + 1..from + 1 + length;
        let line = self.line_after(range.end).and_then(|(line, _)| line);
        is_whole.then(|| (range.end + 1, (range, path_to(&text, line))))
    }

    fn web(&self, range: Range<usize>) -> Target {
        Target::Web(self.text[range].iter().collect())
    }

    /// Without the marks of the sentence around it. A bracket belongs to it when it was opened in it.
    fn address_end(&self, from: usize) -> usize {
        let is_end = |letter: &char| {
            letter.is_whitespace() || letter.is_control() || "\"'`<>|\\^{}│".contains(*letter)
        };
        let rest = &self.text[from..];
        let mut address = &rest[..rest.iter().position(is_end).unwrap_or(rest.len())];
        while let [before @ .., last] = address {
            let count = |mark: char| address.iter().filter(|letter| **letter == mark).count();
            let is_over = match last {
                '.' | ',' | ';' | ':' | '!' | '?' | '*' => true,
                ')' => count('(') < count(')'),
                ']' => count('[') < count(']'),
                _ => false,
            };
            if !is_over {
                break;
            }
            address = before;
        }
        from + address.len()
    }
}

fn scheme(text: &[char]) -> Option<usize> {
    let is_here = |scheme: &str| {
        let length = scheme.chars().count();
        let begins = text.len() >= length && scheme.chars().eq(text[..length].iter().copied());
        begins.then_some(length)
    };
    is_here("http://").or_else(|| is_here("https://"))
}

/// Ends a word. Spaces after a backslash do not.
fn is_stop(letter: char) -> bool {
    letter.is_whitespace() || letter.is_control() || "\"'`<>|;,*?(){}[]=$&:│".contains(letter)
}

/// Of a scheme or of a server.
fn is_name(word: &[char]) -> bool {
    let is_plain = |letter: &char| letter.is_ascii_alphanumeric() || "+-._@".contains(*letter);
    word.first().is_some_and(char::is_ascii_alphabetic) && word.iter().all(is_plain)
}

/// Without the backslashes that keep it together.
fn plain(word: &[char]) -> String {
    let mut path = String::new();
    let mut letters = word.iter().peekable();
    while let Some(letter) = letters.next() {
        let next = letters.next_if(|next| *letter == '\\' && next.is_whitespace());
        path.push(*next.unwrap_or(letter));
    }
    path
}

fn is_path(text: &str) -> bool {
    let is_climb = text.starts_with("../") && text.split('/').all(|part| part == "..");
    let is_strange = text.starts_with(['-', '@']) || text.starts_with("//");
    if is_climb || is_strange {
        return is_climb;
    }
    if text.starts_with('~') && !text.starts_with("~/") {
        return false;
    }
    if text.starts_with(['/', '~']) {
        return text.contains(char::is_alphanumeric);
    }
    if text.contains('/') {
        return text.contains(char::is_alphabetic);
    }
    // `app.log` and `.bashrc`, and no numbers.
    text.rsplit_once('.').is_some_and(|(_, end)| {
        end.starts_with(char::is_alphabetic) && end.chars().all(char::is_alphanumeric)
    })
}

fn path_to(path: &str, line: Option<u32>) -> Target {
    Target::Path {
        path: path.as_bytes().to_vec(),
        line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Colors, Screen, Size, Spot};

    fn screen(said: &str) -> Screen {
        let mut screen = Screen::new(Size::new(40, 6), Colors::default());
        screen.feed(said.as_bytes());
        screen
    }

    fn at(screen: &Screen, line: u16, column: u16) -> Option<Link> {
        screen.link_at(Spot {
            line,
            column,
            is_right_half: false,
        })
    }

    /// Of the letter that stands under the mark.
    fn target(said: &str, under: &str) -> Option<Target> {
        let mut screen = Screen::new(Size::new(200, 2), Colors::default());
        screen.feed(said.as_bytes());
        let column = said[..said.find(under).unwrap()].chars().count();
        at(&screen, 0, column.try_into().unwrap()).map(|link| link.target)
    }

    fn web(address: &str) -> Option<Target> {
        Some(Target::Web(address.to_owned()))
    }

    fn path(path: &str, line: Option<u32>) -> Option<Target> {
        let path = path.as_bytes().to_vec();
        Some(Target::Path { path, line })
    }

    #[test]
    fn an_address_ends_before_the_full_stop() {
        assert_eq!(
            target("See https://a.io/b?c=1#d.", "a.io"),
            web("https://a.io/b?c=1#d")
        );
        assert_eq!(target("http://a.io, then", "http"), web("http://a.io"));
        assert_eq!(target("\"https://a.io/x\"", "a.io"), web("https://a.io/x"));
        assert_eq!(target("See https://a.io.", "See"), None);
        assert_eq!(target("https:// nothing", "https"), None);
    }

    #[test]
    fn brackets_belong_to_it_in_pairs() {
        assert_eq!(
            target("(https://a.io/b_(c))", "a.io"),
            web("https://a.io/b_(c)")
        );
        assert_eq!(
            target("[x](https://a.io/b).", "a.io"),
            web("https://a.io/b")
        );
    }

    #[test]
    fn an_address_with_a_port() {
        assert_eq!(
            target("on 10.0.0.5:8080", "0.5"),
            web("http://10.0.0.5:8080")
        );
        assert_eq!(
            target("10.0.0.5:8080/x.", "10"),
            web("http://10.0.0.5:8080/x")
        );
        for said in [
            "10.0.0.5",
            "10.0.0.555:80",
            "10.0.0.5:99999",
            "0.0.0.0:80",
            "1.2.3:80",
        ] {
            assert_eq!(target(said, &said[..1]), None, "{said}");
        }
    }

    #[test]
    fn only_http_leaves() {
        for said in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ssh://web/x",
            "ms-word:x/y.doc",
        ] {
            for under in [&said[..1], &said[said.len() - 3..]] {
                assert_eq!(target(said, under), None, "{said}");
            }
        }
        let hidden = screen("\x1b]8;;file:///etc/passwd\x07/etc/hosts\x1b]8;;\x07");
        assert_eq!(at(&hidden, 0, 2), None);
    }

    #[test]
    fn a_path_with_a_line() {
        assert_eq!(
            target("in src/main.rs:58:12: no", "main"),
            path("src/main.rs", Some(58))
        );
        assert_eq!(
            target("src/main.rs:58:let x", "58"),
            path("src/main.rs", Some(58))
        );
        assert_eq!(target("/etc/hosts:", "etc"), path("/etc/hosts", None));
        assert_eq!(target("see ~/a.txt.", "a.txt"), path("~/a.txt", None));
        assert_eq!(target("cd ../..", "../"), path("../..", None));
        assert_eq!(
            target("--config=/etc/x.conf", "etc"),
            path("/etc/x.conf", None)
        );
        assert_eq!(target("/usr/bin:/bin", "/bin:"), path("/usr/bin", None));
        assert_eq!(target(".bashrc", "bash"), path(".bashrc", None));
        assert_eq!(target("app.log", "app"), path("app.log", None));
    }

    #[test]
    fn a_quoted_path_with_spaces() {
        assert_eq!(
            target("'/srv/my files/a.txt'", "files"),
            path("/srv/my files/a.txt", None)
        );
        assert_eq!(
            target(r"/srv/my\ files/a", "files"),
            path("/srv/my files/a", None)
        );
        let said = "File \"/app/x.py\", line 58, in f";
        assert_eq!(target(said, "app"), path("/app/x.py", Some(58)));
        // An apostrophe opens nothing.
        assert_eq!(
            target("don't read /etc/x or can't", "etc"),
            path("/etc/x", None)
        );
        assert_eq!(target("\"He said. And left/right\"", "said"), None);
    }

    #[test]
    fn words_are_no_paths() {
        assert_eq!(target("and/or", "or"), path("and/or", None));
        for said in [
            "3.14",
            "v2.1",
            "--flag",
            "--flag/x",
            "29/12/2026",
            "/",
            "//",
            ".",
            "..",
            "...",
            "end.",
            "-",
            "~",
            "10.0.0.5",
            "a:b",
        ] {
            assert_eq!(target(said, &said[..1]), None, "{said}");
        }
    }

    #[test]
    fn a_path_over_two_rows() {
        let long = format!("/srv/{}/end.txt", "a".repeat(50));
        let screen = screen(&format!("ls {long} x"));
        for (line, column) in [(0, 5), (1, 3)] {
            let link = at(&screen, line, column).unwrap();
            assert_eq!(Some(link.target), path(&long, None));
            assert_eq!(link.cells, [(0, 3..40), (1, 0..26)]);
        }
        assert_eq!(at(&screen, 1, 27), None);
        assert_eq!(at(&screen, 3, 0), None);
        assert_eq!(at(&screen, 90, 90), None);
    }

    #[test]
    fn wide_letters_have_their_cells() {
        let screen = screen("漢字 /a/漢b x");
        for column in [5, 8, 9, 10] {
            let link = at(&screen, 0, column).unwrap();
            assert_eq!(link.cells, [(0, 5..11)], "{column}");
        }
    }

    #[test]
    fn a_hidden_link_tells_where_it_leads() {
        let said = "\x1b]8;;https://evil.io/x\x07https://good.io\x1b]8;;\x07 /etc/x";
        let screen = screen(said);
        let link = at(&screen, 0, 3).unwrap();
        assert!(link.is_hidden);
        assert_eq!(Some(link.target), web("https://evil.io/x"));
        assert_eq!(link.cells, [(0, 0..15)]);
        assert!(!at(&screen, 0, 18).unwrap().is_hidden);
    }
}
