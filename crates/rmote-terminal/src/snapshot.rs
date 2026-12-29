//! What has to be drawn, without a word about how.

use std::ops::Range;

use unicode_width::UnicodeWidthChar as _;

use crate::{blocks::Seen, words};

/// In cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub lines: u16,
}

impl Size {
    /// Never smaller than a wide letter: a window can be, for a moment.
    pub fn new(columns: u16, lines: u16) -> Self {
        Self {
            columns: columns.max(2),
            lines: lines.max(1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Foreground,
    Background,
    /// One of the 256 colours of a terminal. The first 16 belong to the design.
    Palette(u8),
    Rgb(u8, u8, u8),
}

/// Text and paper have changed places already where the program wanted that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a terminal knows exactly these switches"
)]
pub struct Style {
    pub ink: Ink,
    pub paper: Ink,
    pub is_bold: bool,
    pub is_dim: bool,
    pub is_italic: bool,
    pub is_underlined: bool,
    pub is_struck: bool,
}

/// Letters of one style, each as wide as all others in here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub column: u16,
    /// In cells, all letters together.
    pub width: u16,
    pub text: String,
    pub style: Style,
}

/// The runs follow each other without gaps. What is empty at the end is left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub runs: Vec<Run>,
}

impl Row {
    /// Without spaces at the end.
    pub fn text(&self) -> String {
        let text: String = self.runs.iter().map(|run| run.text.as_str()).collect();
        text.trim_end().to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Beam,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub line: u16,
    pub column: u16,
    /// Two on a wide letter.
    pub width: u16,
    pub shape: CursorShape,
}

/// What a program wants to know about the mouse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mouse {
    #[default]
    Off,
    Click,
    Drag,
    Motion,
}

const GHOST: Style = Style {
    ink: Ink::Foreground,
    paper: Ink::Background,
    is_bold: false,
    is_dim: true,
    is_italic: false,
    is_underlined: false,
    is_struck: false,
};

impl Snapshot {
    /// Puts faint letters after the cursor, as many as fit into its row. Nothing when the program
    /// has letters there.
    pub fn suggest(&mut self, text: &str) {
        let Some(cursor) = self.cursor else {
            return;
        };
        let Some(row) = self.rows.get_mut(usize::from(cursor.line)) else {
            return;
        };
        let end = row.runs.last().map_or(0, |run| run.column + run.width);
        if end > cursor.column {
            return;
        }
        let mut add = |column, width, text: String| {
            let style = GHOST;
            row.runs.push(Run {
                column,
                width,
                text,
                style,
            });
        };
        if end < cursor.column {
            let gap = cursor.column - end;
            add(end, gap, " ".repeat(gap.into()));
        }
        let mut column = cursor.column;
        for letter in text.chars() {
            let width = u16::try_from(letter.width().unwrap_or(0)).unwrap_or(0);
            if width == 0 {
                continue;
            }
            if column + width > self.size.columns {
                break;
            }
            add(column, width, letter.to_string());
            column += width;
        }
    }
}

/// How the program wants to be spoken to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a terminal knows exactly these switches"
)]
pub struct Modes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    pub mouse: Mouse,
    pub sgr_mouse: bool,
    pub alt_screen: bool,
    pub alternate_scroll: bool,
    pub reports_focus: bool,
    /// Not the program but the user wants it: `^H` for the key that deletes a letter.
    pub backspace_is_h: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub size: Size,
    pub rows: Vec<Row>,
    /// `None` when it is hidden or out of sight.
    pub cursor: Option<Cursor>,
    /// Lines of the screen, and which columns of them.
    pub selection: Vec<(u16, Range<u16>)>,
    /// How many lines the view is above the end.
    pub offset: usize,
    /// How many lines there are above the screen.
    pub history: usize,
    pub modes: Modes,
    /// The commands that are in sight, from top to bottom.
    pub blocks: Vec<Seen>,
    /// The command that the first row belongs to, when its own row is above.
    pub above: Option<(u64, String)>,
}

impl Snapshot {
    /// Words such as `error` get a colour where the program gave none.
    pub fn color_words(&mut self) {
        self.rows.iter_mut().for_each(words::color);
    }
}
