//! What a program may not do, however it asks: fill the memory or keep the screen busy.

use alacritty_terminal::{
    event::EventListener,
    index::Column,
    term::{Term, cell::Flags},
    vte::ansi::{
        Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
        KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, PrivateMode, Rgb,
        ScpCharPath, ScpUpdateMode, StandardCharset, TabulationClearMode, cursor_icon::CursorIcon,
    },
};

/// Accents and joiners on one letter. The longest real ones, families of emoji, need fewer.
const MARKS: usize = 16;
/// Letters of a title.
const TITLE: usize = 256;
/// Letters that one piece may repeat with `REP`. A screen full of frames needs far fewer.
const REPEATED: usize = 64 * 1024;
/// Bytes of a title, a link or a text for the clipboard, before the rest is thrown away.
const COMMAND: usize = 8 * 1024 * 1024;

/// Stands before the terminal and lets through what is reasonable.
pub struct Limited<'a, T> {
    term: &'a mut Term<T>,
    /// How many letters are still welcome.
    letters: usize,
}

impl<'a, T: EventListener> Limited<'a, T> {
    /// For one piece of so many bytes. Every byte is one letter at most, unless it repeats some.
    pub fn new(term: &'a mut Term<T>, bytes: usize) -> Self {
        Self {
            term,
            letters: bytes.saturating_add(REPEATED),
        }
    }

    /// Whether the letter that this mark would go to has enough of them.
    fn is_full(&self) -> bool {
        let grid = self.term.grid();
        let cursor = &grid.cursor;
        let row = &grid[cursor.point.line];
        // The same cell that the terminal itself will choose.
        let mut column = cursor.point.column.0;
        if !cursor.input_needs_wrap {
            column = column.saturating_sub(1);
        }
        if row[Column(column)].flags.contains(Flags::WIDE_CHAR_SPACER) {
            column = column.saturating_sub(1);
        }
        row[Column(column)]
            .zerowidth()
            .is_some_and(|marks| marks.len() >= MARKS)
    }
}

macro_rules! pass_on {
    ($($name:ident($($value:ident: $kind:ty),*);)*) => {
        $(fn $name(&mut self, $($value: $kind),*) {
            self.term.$name($($value),*);
        })*
    };
}

impl<T: EventListener> Handler for Limited<'_, T> {
    fn input(&mut self, letter: char) {
        if self.letters == 0 {
            return;
        }
        self.letters -= 1;
        // Everything before the first mark of Unicode is quick to tell.
        if letter >= '\u{300}' && self.is_full() && is_mark(letter) {
            return;
        }
        self.term.input(letter);
    }

    fn set_title(&mut self, title: Option<String>) {
        self.term
            .set_title(title.map(|title| title.chars().take(TITLE).collect()));
    }

    pass_on! {
        set_cursor_style(style: Option<CursorStyle>);
        set_cursor_shape(shape: CursorShape);
        goto(line: i32, column: usize);
        goto_line(line: i32);
        goto_col(column: usize);
        insert_blank(count: usize);
        move_up(lines: usize);
        move_down(lines: usize);
        identify_terminal(intermediate: Option<char>);
        device_status(what: usize);
        move_forward(columns: usize);
        move_backward(columns: usize);
        move_down_and_cr(lines: usize);
        move_up_and_cr(lines: usize);
        put_tab(count: u16);
        backspace();
        carriage_return();
        linefeed();
        bell();
        substitute();
        newline();
        set_horizontal_tabstop();
        scroll_up(lines: usize);
        scroll_down(lines: usize);
        insert_blank_lines(lines: usize);
        delete_lines(lines: usize);
        erase_chars(count: usize);
        delete_chars(count: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        save_cursor_position();
        restore_cursor_position();
        clear_line(mode: LineClearMode);
        clear_screen(mode: ClearMode);
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        reset_state();
        reverse_index();
        terminal_attribute(attribute: Attr);
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        report_mode(mode: Mode);
        set_private_mode(mode: PrivateMode);
        unset_private_mode(mode: PrivateMode);
        report_private_mode(mode: PrivateMode);
        set_scrolling_region(top: usize, bottom: Option<usize>);
        set_keypad_application_mode();
        unset_keypad_application_mode();
        set_active_charset(index: CharsetIndex);
        configure_charset(index: CharsetIndex, charset: StandardCharset);
        set_color(index: usize, color: Rgb);
        dynamic_color_sequence(prefix: String, index: usize, terminator: &str);
        reset_color(index: usize);
        clipboard_store(clipboard: u8, text: &[u8]);
        clipboard_load(clipboard: u8, terminator: &str);
        decaln();
        push_title();
        pop_title();
        text_area_size_pixels();
        text_area_size_chars();
        set_hyperlink(link: Option<Hyperlink>);
        set_mouse_cursor_icon(icon: CursorIcon);
        report_keyboard_mode();
        push_keyboard_mode(mode: KeyboardModes);
        pop_keyboard_modes(count: u16);
        set_keyboard_mode(mode: KeyboardModes, how: KeyboardModesApplyBehavior);
        set_modify_other_keys(mode: ModifyOtherKeys);
        report_modify_other_keys();
        set_scp(path: ScpCharPath, how: ScpUpdateMode);
    }
}

/// Takes no place of its own.
fn is_mark(letter: char) -> bool {
    unicode_width::UnicodeWidthChar::width(letter) == Some(0)
}

/// Bytes of a folder that a shell tells. Longer ones are no paths.
const FOLDER: usize = 8 * 1024;

/// Watches for commands that do not end. The parser would keep all of them. Also hears in which
/// folder the shell is, which the terminal itself does not know.
#[derive(Default)]
pub struct Commands {
    state: State,
    /// The beginning of the command, as long as it may tell a folder.
    said: Vec<u8>,
    folder: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum State {
    #[default]
    Text,
    /// After `ESC`.
    Escape,
    /// Inside of `ESC ]`, so many bytes.
    Command(usize),
}

impl Commands {
    /// The last one since somebody asked, such as `file://web-01/home/me`.
    pub fn folder(&mut self) -> Option<Vec<u8>> {
        self.folder.take()
    }

    fn listen(&mut self, before: usize, bytes: &[u8], is_end: bool) {
        const SIGN: &[u8] = b"7;";
        if before == 0 {
            self.said.clear();
        }
        // Whatever is something else already is not kept.
        let is_first = self.said.len() == before;
        if is_first && before + bytes.len() <= FOLDER {
            self.said.extend_from_slice(bytes);
            let length = self.said.len().min(SIGN.len());
            if self.said[..length] == SIGN[..length] {
                if is_end && let Some(folder) = self.said.strip_prefix(SIGN) {
                    self.folder = Some(folder.to_vec());
                }
                return;
            }
        }
        self.said.clear();
    }

    /// Calls `pass_on` with what is fine, in as few parts as possible.
    pub fn filter<'a>(&mut self, bytes: &'a [u8], mut pass_on: impl FnMut(&'a [u8])) {
        // What is fine and not passed on yet starts here.
        let mut fine = 0;
        let mut at = 0;
        while at < bytes.len() {
            let rest = &bytes[at..];
            match self.state {
                State::Text => match rest.iter().position(|byte| *byte == 0x1b) {
                    Some(ix) => {
                        self.state = State::Escape;
                        at += ix + 1;
                    }
                    None => break,
                },
                State::Escape => {
                    self.state = match rest[0] {
                        b']' => State::Command(0),
                        // These end what `ESC` began, or go on with something else.
                        0x18 | 0x1a | 0x20..=0xff => State::Text,
                        _ => State::Escape,
                    };
                    at += 1;
                }
                State::Command(before) => {
                    let ends = |byte: &u8| matches!(byte, 0x07 | 0x18 | 0x1a | 0x1b);
                    let end = rest.iter().position(ends);
                    let length = end.unwrap_or(rest.len());
                    self.listen(before, &rest[..length], end.is_some());
                    let kept = length.min(COMMAND.saturating_sub(before));
                    if kept < length {
                        if fine < at + kept {
                            pass_on(&bytes[fine..at + kept]);
                        }
                        fine = at + length;
                    }
                    self.state = match end {
                        // What ends it is looked at as text, which also finds an `ESC`.
                        Some(_) => State::Text,
                        None => State::Command(before.saturating_add(length)),
                    };
                    at += length;
                }
            }
        }
        if fine < bytes.len() {
            pass_on(&bytes[fine..]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filtered(pieces: &[&[u8]]) -> Vec<u8> {
        let (mut commands, mut kept) = (Commands::default(), Vec::new());
        for piece in pieces {
            commands.filter(piece, |bytes| kept.extend_from_slice(bytes));
        }
        kept
    }

    #[test]
    fn ordinary_output_is_left_alone() {
        let text: &[u8] = b"a\x1b[31mb\x1b]0;title\x07c\x1b]8;;x\x1b\\d\x1b\n]e\x1b(]f\x1b";
        assert_eq!(filtered(&[text]), text);
        let single: Vec<&[u8]> = text.chunks(1).collect();
        assert_eq!(filtered(&single), text);
    }

    #[test]
    fn the_folder_is_heard_however_it_is_cut() {
        let text: &[u8] = b"a\x1b]7;file://web/home/me\x1b\\b\x1b]0;7;no\x07";
        for size in 1..text.len() {
            let mut commands = Commands::default();
            for piece in text.chunks(size) {
                commands.filter(piece, |_| {});
            }
            assert_eq!(
                commands.folder().as_deref(),
                Some(&b"file://web/home/me"[..])
            );
            assert_eq!(commands.folder(), None);
        }
        let mut commands = Commands::default();
        commands.filter(
            &[b"\x1b]7;", &*vec![b'x'; 2 * FOLDER], b"\x07"].concat(),
            |_| {},
        );
        assert_eq!(commands.folder(), None);
    }

    #[test]
    fn a_command_without_an_end_is_cut() {
        let long = vec![b'x'; COMMAND];
        let kept = filtered(&[b"\x1b]0;", &long, &long, b"\x07after"]);
        assert_eq!(kept.len(), 2 + COMMAND + b"\x07after".len());
        assert!(kept.ends_with(b"\x07after"));
    }
}
