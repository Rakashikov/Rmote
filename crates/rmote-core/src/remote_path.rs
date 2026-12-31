//! Where something is on a server, and what it may be called here. The names come from the server,
//! so nobody has checked them.

use std::fmt;

/// So many units of UTF-16. Windows takes 255, and a name for the time of a transfer is longer.
const LONGEST: usize = 200;
/// The longest ending that a cut name keeps.
const ENDING: usize = 16;

/// Always with `/`, and in the bytes of the server: they do not have to be UTF-8.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemotePath(Vec<u8>);

impl RemotePath {
    pub fn new(path: impl Into<Vec<u8>>) -> Self {
        Self(path.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn join(&self, name: &[u8]) -> Self {
        let mut path = self.0.clone();
        if !path.ends_with(b"/") {
            path.push(b'/');
        }
        path.extend_from_slice(name);
        Self(path)
    }

    /// `None` at the top.
    pub fn parent(&self) -> Option<Self> {
        let (folder, _) = self.split()?;
        let folder = without_slashes(folder);
        Some(Self(if folder.is_empty() { b"/" } else { folder }.to_vec()))
    }

    /// `None` at the top.
    pub fn name(&self) -> Option<&[u8]> {
        self.split().map(|(_, name)| name)
    }

    fn split(&self) -> Option<(&[u8], &[u8])> {
        let path = without_slashes(&self.0);
        let name = path.rsplit(|byte| *byte == b'/').next()?;
        (!name.is_empty()).then(|| path.split_at(path.len() - name.len()))
    }
}

fn without_slashes(mut path: &[u8]) -> &[u8] {
    while let Some(shorter) = path.strip_suffix(b"/") {
        path = shorter;
    }
    path
}

/// For people. What cannot be shown, or would show something else, is replaced.
impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&shown(&self.0))
    }
}

/// The same for a single name.
pub fn shown(name: &[u8]) -> String {
    let text = String::from_utf8_lossy(name);
    let letters = text.chars();
    letters
        .map(|letter| if is_trick(letter) { '\u{fffd}' } else { letter })
        .collect()
}

/// Would do something, or turn the direction around: `exe.txt` may be a program.
pub(crate) fn is_trick(letter: char) -> bool {
    letter.is_control()
        || matches!(
            letter,
            '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
}

/// What a file of this name is called in Windows. It can never lead out of its folder.
pub fn safe_name(name: &[u8]) -> String {
    let text = String::from_utf8_lossy(name);
    let is_bad = |letter: char| is_trick(letter) || r#"<>:"/\|?*"#.contains(letter);
    let mut safe: String = text
        .chars()
        .map(|letter| if is_bad(letter) { '_' } else { letter })
        .collect();
    // Windows would drop these without a word.
    let end = |name: &str| name.trim_end_matches(['.', ' ']).len();
    safe.truncate(end(&safe));
    if units(&safe) > LONGEST {
        safe = cut(&safe);
        safe.truncate(end(&safe));
    }
    if safe.is_empty() {
        return "_".to_owned();
    }
    if is_device(&safe) {
        safe.insert(0, '_');
    }
    safe
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn cut(name: &str) -> String {
    let (stem, ending) = match name.rfind('.') {
        Some(dot) if dot > 0 && units(&name[dot..]) <= ENDING => name.split_at(dot),
        _ => (name, ""),
    };
    let mut left = LONGEST - units(ending);
    let fits = stem.chars().take_while(|letter| {
        let rest = left.checked_sub(letter.len_utf16());
        left = rest.unwrap_or_default();
        rest.is_some()
    });
    let mut short: String = fits.collect();
    short.push_str(ending);
    short
}

/// Names that Windows keeps for devices, with any ending.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end().to_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let number = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    let mut number = number.unwrap_or_default().chars();
    // The small ones above the line count, too.
    matches!(
        (number.next(), number.next()),
        (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(text: &str) -> RemotePath {
        RemotePath::new(text)
    }

    #[test]
    fn goes_up_and_down() {
        assert_eq!(path("/").parent(), None);
        assert_eq!(path("/").name(), None);
        assert_eq!(path("/var/www/").name(), Some(&b"www"[..]));
        assert_eq!(path("/var/www/").parent(), Some(path("/var")));
        assert_eq!(path("/var").parent(), Some(path("/")));
        assert_eq!(path("/").join(b"var"), path("/var"));
        assert_eq!(path("/var/").join(b"www"), path("/var/www"));
        assert_eq!(path("//var///www").parent(), Some(path("//var")));
    }

    #[test]
    fn keeps_every_byte() {
        let odd = path("/home").join(b"caf\xe9");
        assert_eq!(odd.as_bytes(), b"/home/caf\xe9");
        assert_eq!(odd.name(), Some(&b"caf\xe9"[..]));
        assert_eq!(odd.to_string(), "/home/caf\u{fffd}");
    }

    #[test]
    fn plays_no_tricks_when_it_is_shown() {
        let odd = path("/a\u{1b}[2J\nb\u{202e}txt.exe");
        assert_eq!(odd.to_string(), "/a\u{fffd}[2J\u{fffd}b\u{fffd}txt.exe");
    }

    #[test]
    fn a_safe_name_stays_in_its_folder() {
        let names = [
            (r"..\..\x", ".._.._x"),
            ("../../x", ".._.._x"),
            ("a:b", "a_b"),
            ("C:x", "C_x"),
            ("CON", "_CON"),
            ("nul.txt", "_nul.txt"),
            ("nul .txt", "_nul .txt"),
            ("COM1", "_COM1"),
            ("lpt\u{b9}.log", "_lpt\u{b9}.log"),
            ("CONIN$", "_CONIN$"),
            ("name. ", "name"),
            (".", "_"),
            ("..", "_"),
            ("", "_"),
            ("  ", "_"),
            ("a\nb\u{7f}", "a_b_"),
            ("report\u{202e}fdp.exe", "report_fdp.exe"),
            ("what?*<>|\"", "what______"),
        ];
        for (name, safe) in names {
            assert_eq!(safe_name(name.as_bytes()), safe, "{name:?}");
        }
    }

    #[test]
    fn a_usual_name_stays_as_it_is() {
        for name in [".env", "Отчёт 1.pdf", "console.log", "common", "a.tar.gz"] {
            assert_eq!(safe_name(name.as_bytes()), name);
        }
        assert_eq!(safe_name(b"caf\xe9"), "caf\u{fffd}");
    }

    #[test]
    fn a_long_name_keeps_its_ending() {
        let long = format!("{}.tar", "я".repeat(300));
        let safe = safe_name(long.as_bytes());
        assert!(safe.ends_with("я.tar"));
        assert_eq!(safe.encode_utf16().count(), 200);
        // Pictures take two units in Windows, and none may be cut in half.
        let safe = safe_name("😀".repeat(300).as_bytes());
        assert_eq!(safe, "😀".repeat(100));
        let safe = safe_name(format!("a.{}", "b".repeat(300)).as_bytes());
        assert_eq!(safe.encode_utf16().count(), 200);
        // The cut must not leave a space at the end.
        let safe = safe_name(format!("{} {}", "a".repeat(199), "b".repeat(9)).as_bytes());
        assert_eq!(safe, "a".repeat(199));
    }
}
