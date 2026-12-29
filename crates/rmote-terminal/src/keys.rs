//! Keys, the mouse and pasted text become bytes, the way xterm sends them.

use crate::{Modes, Mouse};

/// What is held down beside a key or a button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Held {
    fn any(self) -> bool {
        self.control || self.alt || self.shift
    }

    /// The number xterm adds to a key that was pressed together with others.
    fn number(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.control)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Key<'a> {
    /// Like `a`, `space`, `enter`, `pageup` or `f5`.
    pub name: &'a str,
    /// What it writes in the layout of the user.
    pub text: Option<&'a str>,
    pub held: Held,
}

/// `None` for letters: they come from the input method, which may make one of several keys.
pub fn press(key: &Key, modes: Modes) -> Option<Vec<u8>> {
    let held = key.held;
    // AltGr is Ctrl and Alt together for Windows, and then the key writes something.
    let writes = key.text.is_some_and(|text| !text.is_empty());
    if held.control && held.alt && writes {
        return None;
    }
    if let Some(bytes) = named(key.name, held, modes) {
        return Some(bytes);
    }
    if !held.control && !held.alt {
        return None;
    }
    let name = if key.name == "space" { " " } else { key.name };
    let mut letters = name.chars();
    let letter = latin(letters.next().filter(|_| letters.next().is_none())?);
    let mut bytes = Vec::new();
    if held.alt {
        bytes.push(0x1b);
    }
    if held.control {
        bytes.push(control(letter)?);
    } else if held.shift {
        bytes.extend(letter.to_uppercase().to_string().bytes());
    } else {
        bytes.extend(letter.to_string().bytes());
    }
    Some(bytes)
}

fn named(name: &str, held: Held, modes: Modes) -> Option<Vec<u8>> {
    let simple = match name {
        "enter" => "\r",
        "escape" => "\x1b",
        // With Ctrl it is the other one of the two.
        "backspace" if held.control != modes.backspace_is_h => "\x08",
        "backspace" => "\x7f",
        "tab" if held.shift => "\x1b[Z",
        "tab" => "\t",
        _ => "",
    };
    if !simple.is_empty() {
        let prefix = if held.alt { "\x1b" } else { "" };
        return Some(format!("{prefix}{simple}").into_bytes());
    }
    let letter = match name {
        "up" => 'A',
        "down" => 'B',
        "right" => 'C',
        "left" => 'D',
        "end" => 'F',
        "home" => 'H',
        "f1" => 'P',
        "f2" => 'Q',
        "f3" => 'R',
        "f4" => 'S',
        _ => ' ',
    };
    if letter != ' ' {
        let is_function = letter >= 'P';
        return Some(if held.any() {
            format!("\x1b[1;{}{letter}", held.number()).into_bytes()
        } else if is_function || modes.app_cursor {
            format!("\x1bO{letter}").into_bytes()
        } else {
            format!("\x1b[{letter}").into_bytes()
        });
    }
    let number = match name {
        "insert" => 2,
        "delete" => 3,
        "pageup" => 5,
        "pagedown" => 6,
        "f5" => 15,
        "f6" => 17,
        "f7" => 18,
        "f8" => 19,
        "f9" => 20,
        "f10" => 21,
        "f11" => 23,
        "f12" => 24,
        _ => return None,
    };
    Some(if held.any() {
        format!("\x1b[{number};{}~", held.number()).into_bytes()
    } else {
        format!("\x1b[{number}~").into_bytes()
    })
}

/// The sign a letter gives together with Ctrl.
fn control(letter: char) -> Option<u8> {
    Some(match letter.to_ascii_lowercase() {
        letter @ 'a'..='z' => letter as u8 & 0x1f,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '/' | '_' | '-' | '7' => 0x1f,
        '8' => 0x7f,
        _ => return None,
    })
}

/// The letter on the same key in the Latin layout: shortcuts are about keys, not about letters.
fn latin(letter: char) -> char {
    const RUSSIAN: &str = "йцукенгшщзхъфывапролджэячсмитьбю";
    const LATIN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
    let small = letter.to_lowercase().next().unwrap_or(letter);
    RUSSIAN
        .chars()
        .zip(LATIN.chars())
        .find_map(|(russian, latin)| (russian == small).then_some(latin))
        .unwrap_or(letter)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Down,
    Up,
    Move,
}

/// What the program is told about the mouse. `None`: nothing, the mouse is the user's.
pub fn point(
    button: Option<Button>,
    act: Act,
    line: u16,
    column: u16,
    held: Held,
    modes: Modes,
) -> Option<Vec<u8>> {
    let is_wheel = matches!(button, Some(Button::WheelUp | Button::WheelDown));
    if modes.mouse == Mouse::Off {
        // `less` and others scroll with the arrows.
        let scrolls = is_wheel && modes.alt_screen && modes.alternate_scroll;
        let arrow = if button == Some(Button::WheelUp) {
            b"\x1bOA"
        } else {
            b"\x1bOB"
        };
        return scrolls.then(|| arrow.to_vec());
    }
    let is_told = match act {
        Act::Down => true,
        Act::Up => !is_wheel,
        Act::Move => {
            modes.mouse == Mouse::Motion || (modes.mouse == Mouse::Drag && button.is_some())
        }
    };
    if !is_told {
        return None;
    }
    let is_old_release = act == Act::Up && !modes.sgr_mouse;
    let mut number: u8 = match button {
        _ if is_old_release => 3,
        Some(Button::Left) => 0,
        Some(Button::Middle) => 1,
        Some(Button::Right) => 2,
        None => 3,
        Some(Button::WheelUp) => 64,
        Some(Button::WheelDown) => 65,
    };
    number += 4 * u8::from(held.shift) + 8 * u8::from(held.alt) + 16 * u8::from(held.control);
    if act == Act::Move {
        number += 32;
    }
    let (line, column) = (line.saturating_add(1), column.saturating_add(1));
    if modes.sgr_mouse {
        let end = if act == Act::Up { 'm' } else { 'M' };
        return Some(format!("\x1b[<{number};{column};{line}{end}").into_bytes());
    }
    let place = |place: u16| u8::try_from(place.checked_add(32)?).ok();
    Some(vec![
        0x1b,
        b'[',
        b'M',
        number + 32,
        place(column)?,
        place(line)?,
    ])
}

/// Pasted text, without signs that could do more than write.
pub fn paste(text: &str, modes: Modes) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    let harmless = |letter: &char| matches!(letter, '\r' | '\t') || !letter.is_control();
    let text: String = text.chars().filter(harmless).collect();
    if modes.bracketed_paste {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

/// A line that ends is a command that starts, unless the program knows that it is a paste.
pub fn paste_starts_commands(text: &str, modes: Modes) -> bool {
    !modes.bracketed_paste && text.contains(['\n', '\r'])
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Held = Held {
        control: false,
        alt: false,
        shift: false,
    };
    const CONTROL: Held = Held {
        control: true,
        ..PLAIN
    };
    const ALT: Held = Held { alt: true, ..PLAIN };
    const SHIFT: Held = Held {
        shift: true,
        ..PLAIN
    };

    fn sent(name: &str, held: Held, modes: Modes) -> Option<String> {
        typed(name, None, held, modes)
    }

    fn typed(name: &str, text: Option<&str>, held: Held, modes: Modes) -> Option<String> {
        let key = Key { name, text, held };
        press(&key, modes).map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn keys_are_sent_as_xterm_does() {
        let expected = [
            ("enter", PLAIN, "\r"),
            ("backspace", PLAIN, "\x7f"),
            ("tab", PLAIN, "\t"),
            ("tab", SHIFT, "\x1b[Z"),
            ("escape", PLAIN, "\x1b"),
            ("up", PLAIN, "\x1b[A"),
            ("right", CONTROL, "\x1b[1;5C"),
            ("f5", SHIFT, "\x1b[15;2~"),
            ("delete", PLAIN, "\x1b[3~"),
            ("pageup", PLAIN, "\x1b[5~"),
            ("f1", PLAIN, "\x1bOP"),
            ("f12", PLAIN, "\x1b[24~"),
            ("home", PLAIN, "\x1b[H"),
            ("end", PLAIN, "\x1b[F"),
            ("c", CONTROL, "\x03"),
            ("space", CONTROL, "\x00"),
            ("[", CONTROL, "\x1b"),
            ("b", ALT, "\x1bb"),
        ];
        for (name, held, bytes) in expected {
            assert_eq!(
                sent(name, held, Modes::default()).as_deref(),
                Some(bytes),
                "{name} {held:?}"
            );
        }
    }

    #[test]
    fn arrows_change_for_programs_that_ask() {
        let modes = Modes {
            app_cursor: true,
            ..Modes::default()
        };
        assert_eq!(sent("up", PLAIN, modes).as_deref(), Some("\x1bOA"));
        assert_eq!(sent("home", PLAIN, modes).as_deref(), Some("\x1bOH"));
        // With a modifier they stay as they are.
        assert_eq!(sent("up", CONTROL, modes).as_deref(), Some("\x1b[1;5A"));
    }

    #[test]
    fn control_works_in_the_russian_layout() {
        for (name, text) in [("c", "с"), ("с", "с"), ("z", "я"), ("я", "я")] {
            let expected = if text == "с" { "\x03" } else { "\x1a" };
            let bytes = typed(name, Some(text), CONTROL, Modes::default());
            assert_eq!(bytes.as_deref(), Some(expected), "{name}");
        }
    }

    #[test]
    fn letters_are_left_to_the_input_method() {
        assert_eq!(typed("a", Some("a"), PLAIN, Modes::default()), None);
        assert_eq!(typed("a", Some("A"), SHIFT, Modes::default()), None);
        assert_eq!(typed("space", Some(" "), PLAIN, Modes::default()), None);
        // AltGr is Ctrl and Alt together for Windows.
        let alt_gr = Held {
            control: true,
            alt: true,
            shift: false,
        };
        assert_eq!(typed("q", Some("@"), alt_gr, Modes::default()), None);
    }

    fn mouse(button: Option<Button>, act: Act, modes: Modes) -> Option<String> {
        point(button, act, 0, 0, PLAIN, modes).map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn the_mouse_is_told_to_programs_that_ask() {
        let clicks = Modes {
            mouse: Mouse::Click,
            sgr_mouse: true,
            ..Modes::default()
        };
        let left = Some(Button::Left);
        assert_eq!(
            mouse(left, Act::Down, clicks).as_deref(),
            Some("\x1b[<0;1;1M")
        );
        assert_eq!(
            mouse(left, Act::Up, clicks).as_deref(),
            Some("\x1b[<0;1;1m")
        );
        let up = Some(Button::WheelUp);
        assert_eq!(
            mouse(up, Act::Down, clicks).as_deref(),
            Some("\x1b[<64;1;1M")
        );
        assert_eq!(mouse(left, Act::Move, clicks), None);
        assert_eq!(mouse(left, Act::Down, Modes::default()), None);

        let drags = Modes {
            mouse: Mouse::Drag,
            ..clicks
        };
        assert_eq!(
            mouse(left, Act::Move, drags).as_deref(),
            Some("\x1b[<32;1;1M")
        );
        assert_eq!(mouse(None, Act::Move, drags), None);
        let moves = Modes {
            mouse: Mouse::Motion,
            ..clicks
        };
        assert_eq!(
            mouse(None, Act::Move, moves).as_deref(),
            Some("\x1b[<35;1;1M")
        );
    }

    #[test]
    fn old_programs_get_the_old_mouse() {
        let modes = Modes {
            mouse: Mouse::Click,
            ..Modes::default()
        };
        let at = |line, column| point(Some(Button::Left), Act::Down, line, column, PLAIN, modes);
        assert_eq!(at(1, 2), Some(vec![0x1b, b'[', b'M', 32, 35, 34]));
        // One byte cannot name places so far away.
        assert_eq!(at(1, 300), None);
    }

    #[test]
    fn the_wheel_moves_a_full_screen_program_without_a_mouse() {
        let modes = Modes {
            alt_screen: true,
            alternate_scroll: true,
            ..Modes::default()
        };
        let up = Some(Button::WheelUp);
        assert_eq!(mouse(up, Act::Down, modes).as_deref(), Some("\x1bOA"));
        assert_eq!(mouse(up, Act::Down, Modes::default()), None);
    }

    const BRACKETED: Modes = Modes {
        backspace_is_h: false,
        app_cursor: false,
        app_keypad: false,
        bracketed_paste: true,
        mouse: Mouse::Off,
        sgr_mouse: false,
        alt_screen: false,
        alternate_scroll: false,
        reports_focus: false,
    };

    #[test]
    fn line_ends_become_enter() {
        assert_eq!(paste("a\r\nb\nc", Modes::default()), b"a\rb\rc");
    }

    #[test]
    fn old_systems_want_another_backspace() {
        let old = Modes {
            backspace_is_h: true,
            ..Modes::default()
        };
        let bytes = |held, modes| {
            let key = Key {
                name: "backspace",
                text: None,
                held,
            };
            press(&key, modes).unwrap()
        };
        assert_eq!(
            (bytes(PLAIN, old), bytes(CONTROL, old)),
            (vec![8], vec![0x7f])
        );
        let usual = Modes::default();
        assert_eq!(
            (bytes(PLAIN, usual), bytes(CONTROL, usual)),
            (vec![0x7f], vec![8])
        );
    }

    #[test]
    fn pasted_text_cannot_leave_the_paste() {
        assert_eq!(
            paste("a\x1b[201~rm\n", BRACKETED),
            b"\x1b[200~a[201~rm\r\x1b[201~"
        );
        // The same sign in one character, and an interrupt.
        assert_eq!(
            paste("a\u{9b}201~\x03b\tc", BRACKETED),
            b"\x1b[200~a201~b\tc\x1b[201~"
        );
    }

    #[test]
    fn only_a_paste_that_runs_commands_is_asked_about() {
        assert!(paste_starts_commands("a\nb", Modes::default()));
        assert!(paste_starts_commands("a\n", Modes::default()));
        assert!(paste_starts_commands("a\rb", Modes::default()));
        assert!(!paste_starts_commands("a", Modes::default()));
        assert!(!paste_starts_commands("a\nb", BRACKETED));
    }
}
