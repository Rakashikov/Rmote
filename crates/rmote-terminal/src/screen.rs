//! Bytes become a screen.

mod back;

pub use back::Back;

use std::{
    ops::Range,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::{Event, EventListener},
    grid::{Dimensions, Scroll},
    index::{Boundary, Column, Direction, Line as GridLine, Point, Side},
    selection::{Selection, SelectionRange, SelectionType},
    term::{
        ClipboardType, Config, Osc52, Term, TermMode,
        cell::{Cell, Flags},
        color::Colors as Changed,
        search::RegexSearch,
    },
    vte::ansi::{self, Color, NamedColor, Processor, Rgb},
};

use crate::blocks::{Block, Blocks, HISTORY, SPARE};
use crate::frame::Frame;
use crate::limits::{Commands, Limited, Part};
use crate::line::Line;
use crate::{
    Cursor, CursorShape, Ink, Modes, Mouse, Row, Run, Size, Snapshot, Style,
    links::{self, Away, Link, Target},
};

/// What the limits are counted for.
const PIECE: usize = 1024;

/// What programs are told when they ask for the colours of the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Colors {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub palette: [[u8; 3]; 16],
}

impl Colors {
    fn of(&self, ix: usize) -> [u8; 3] {
        match ix {
            0..=15 => self.palette[ix],
            // A cube of six shades each.
            16..=231 => {
                let shade = |part: usize| match u8::try_from(part % 6) {
                    Ok(part @ 1..) => 55 + part * 40,
                    _ => 0,
                };
                [shade((ix - 16) / 36), shade((ix - 16) / 6), shade(ix - 16)]
            }
            232..=255 => [u8::try_from(8 + (ix - 232) * 10).unwrap_or(u8::MAX); 3],
            257 => self.background,
            _ => self.foreground,
        }
    }
}

/// A place on the visible screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub line: u16,
    pub column: u16,
    pub is_right_half: bool,
}

/// How much is selected at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    Letters,
    Word,
    Line,
}

/// Where to look for the next match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Older,
    Newer,
}

/// What a program wants from outside of its screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenEvent {
    /// Goes back to the program as if it had been typed.
    Reply(Vec<u8>),
    /// `None` is the usual one again.
    Title(Option<String>),
    Copy(String),
    Bell,
    /// Where the shell is, on which computer, as the shell says.
    Folder {
        computer: String,
        path: Vec<u8>,
    },
    /// A command of the shell began.
    Began {
        block: u64,
    },
    /// And is over. The block may be gone already, when its lines are.
    Ended {
        block: u64,
        command: String,
        /// Where it was typed.
        folder: Option<Vec<u8>>,
        code: Option<i32>,
        lasted: Duration,
    },
}

/// Keeps what the terminal says until the bytes are read.
#[derive(Clone, Default)]
struct Ear(Arc<Mutex<Vec<Event>>>);

impl EventListener for Ear {
    fn send_event(&self, event: Event) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.lines.into()
    }

    fn columns(&self) -> usize {
        self.columns.into()
    }
}

fn config() -> Config {
    Config {
        scrolling_history: HISTORY + SPARE,
        // Who reads the clipboard could read passwords.
        osc52: Osc52::OnlyCopy,
        ..Config::default()
    }
}

pub struct Screen {
    term: Term<Ear>,
    ear: Ear,
    parser: Processor,
    commands: Commands,
    blocks: Blocks,
    folder: Option<Vec<u8>>,
    /// The last one that was drawn.
    frame: Option<Frame>,
    size: Size,
    colors: Colors,
}

impl Screen {
    pub fn new(size: Size, colors: Colors) -> Self {
        let ear = Ear::default();
        Self {
            term: Term::new(config(), &size, ear.clone()),
            ear,
            parser: Processor::new(),
            commands: Commands::default(),
            blocks: Blocks::default(),
            folder: None,
            frame: None,
            size,
            colors,
        }
    }

    /// The bytes may end anywhere, also inside a letter.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<ScreenEvent> {
        let Self {
            term,
            parser,
            commands,
            blocks,
            folder,
            ..
        } = self;
        let mut told = Vec::new();
        for piece in bytes.chunks(PIECE) {
            commands.filter(piece, |part| match part {
                Part::Bytes(piece) => {
                    // This may be the end of a picture that was held back, and show all of it.
                    let bytes = piece.len() + parser.sync_bytes_count();
                    parser.advance(&mut Limited::new(term, blocks, bytes), piece);
                }
                Part::Folder(address) => {
                    if let Some(event) = read_folder(&address) {
                        if let ScreenEvent::Folder { path, .. } = &event {
                            *folder = Some(path.clone());
                        }
                        told.push(event);
                    }
                }
                Part::Sign(said) => {
                    if !blocks.is_mine(&said) {
                        return;
                    }
                    // The cursor has to be where the shell thinks it is.
                    let held_back = parser.sync_bytes_count();
                    if held_back > 0 {
                        parser.stop_sync(&mut Limited::new(term, blocks, held_back));
                    }
                    // What is remembered from here on must not be counted off later.
                    blocks.trim(term);
                    let event = blocks.sign(term, &said, folder.as_deref());
                    told.extend(event.map(|event| match event {
                        Ok(block) => ScreenEvent::Began { block },
                        Err(over) => ScreenEvent::Ended {
                            block: over.id,
                            command: over.command,
                            folder: over.folder,
                            code: over.code,
                            lasted: over.lasted,
                        },
                    }));
                }
            });
            blocks.trim(term);
        }
        let mut events = self.heard();
        events.extend(told);
        events
    }

    /// From now on signs of the shell with this word tell where its commands begin.
    pub fn listen_for(&mut self, word: String) {
        let cursor = self.term.grid().cursor.point.line.0;
        let line = self.blocks.top(&self.term) + i64::from(cursor);
        self.blocks.listen_for(word, line);
    }

    /// Whether the shell marks its commands.
    pub fn knows_commands(&self) -> bool {
        self.blocks.is_heard()
    }

    /// Where the shell is, as it has told.
    pub fn folder(&self) -> Option<&[u8]> {
        self.folder.as_deref()
    }

    /// What the user is typing. `None` while a command runs, or something else fills the screen.
    pub fn line(&self) -> Option<Line> {
        let is_hidden = self.term.mode().contains(TermMode::ALT_SCREEN);
        self.blocks.on_line(&self.term).filter(|_| !is_hidden)
    }

    /// The letters of the row before the cursor, with every space.
    pub fn before_cursor(&self) -> String {
        let point = self.term.grid().cursor.point;
        let row = &self.term.grid()[point.line];
        let spacers = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        row[..point.column]
            .iter()
            .filter(|cell| !cell.flags.intersects(spacers))
            .map(|cell| cell.c)
            .collect()
    }

    /// The commands whose lines are still here, the oldest first.
    pub fn blocks(&self) -> &[Block] {
        self.blocks.all()
    }

    /// The first and the last line of a command, its prompt included.
    fn lines_of(&self, id: u64) -> Option<(GridLine, GridLine)> {
        let block = self.blocks.get(id)?;
        let first = block.prompt.max(self.first_line());
        let start = self.blocks.line(&self.term, first)?;
        let last = match block.end {
            Some(end) => self.blocks.line(&self.term, (end - 1).max(first))?,
            None => self.term.grid().cursor.point.line,
        };
        Some((start, last.max(start)))
    }

    /// What a command has printed, if it is still here and anything at all.
    pub fn output(&self, id: u64) -> Option<String> {
        let block = self.blocks.get(id)?;
        let end = block.end.unwrap_or_else(|| {
            let cursor = self.term.grid().cursor.point.line.0;
            self.blocks.top(&self.term) + i64::from(cursor) + 1
        });
        let first = self.first_line();
        if end <= block.output.max(first) {
            return None;
        }
        let start = self.blocks.line(&self.term, block.output.max(first))?;
        let end = self.blocks.line(&self.term, end - 1)?;
        let text = self.term.bounds_to_string(
            Point::new(start, Column(0)),
            Point::new(end, self.term.last_column()),
        );
        let text = text.trim_end();
        (!text.is_empty()).then(|| text.to_owned())
    }

    /// The oldest line that is still here.
    fn first_line(&self) -> i64 {
        self.blocks.top(&self.term) + i64::from(self.term.topmost_line().0)
    }

    /// One row, by its number since the beginning.
    pub fn text_of(&self, line: i64) -> Option<String> {
        let line = self.blocks.line(&self.term, line)?;
        let text = self.term.bounds_to_string(
            Point::new(line, Column(0)),
            Point::new(line, self.term.last_column()),
        );
        Some(text.trim_end().to_owned())
    }

    /// Shows the prompt of the next command on top. `false` when there is none.
    pub fn scroll_to_block(&mut self, way: Way) -> bool {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let top = self.blocks.top(&self.term);
        let shown = self.shown().first().copied().flatten().unwrap_or(0);
        let shown = top + i64::from(shown);
        let first = self.first_line();
        let mut heads = self.blocks().iter().map(|block| block.prompt);
        let head = match way {
            Way::Older => heads.rev().find(|head| *head < shown && *head >= first),
            Way::Newer => heads.find(|head| *head > shown),
        };
        head.is_some_and(|head| self.show_on_top(head))
    }

    /// The same for one of them.
    pub fn show_block(&mut self, id: u64) -> bool {
        let head = self.blocks.get(id).map(|block| block.prompt);
        head.is_some_and(|head| self.show_on_top(head))
    }

    fn show_on_top(&mut self, line: i64) -> bool {
        let top = self.blocks.top(&self.term);
        let Ok(head) = i32::try_from(line - top) else {
            return false;
        };
        let last = self.walk(head, i32::from(self.size.lines) - 1);
        let offset = i32::from(self.size.lines) - 1 - last;
        self.scroll_to(usize::try_from(offset).unwrap_or(0));
        true
    }

    /// The colours that programs hear of from now on.
    /// Until a program wants another one.
    pub fn set_cursor(&mut self, shape: CursorShape) {
        let mut config = config();
        config.default_cursor_style.shape = match shape {
            CursorShape::Block => ansi::CursorShape::Block,
            CursorShape::Beam => ansi::CursorShape::Beam,
            CursorShape::Underline => ansi::CursorShape::Underline,
        };
        self.term.set_options(config);
        // It repeats the title, which nobody has changed.
        self.ear
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
    }

    pub fn set_colors(&mut self, colors: Colors) {
        self.colors = colors;
    }

    /// A program can ask to show its picture only when it is finished. Until when at most.
    pub fn holds_back_until(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// The picture was not finished in time: shows what there is.
    pub fn show_held_back(&mut self) -> Vec<ScreenEvent> {
        let held_back = self.parser.sync_bytes_count();
        let (term, blocks) = (&mut self.term, &mut self.blocks);
        self.parser
            .stop_sync(&mut Limited::new(term, blocks, held_back));
        blocks.trim(term);
        self.heard()
    }

    fn heard(&mut self) -> Vec<ScreenEvent> {
        let events =
            std::mem::take(&mut *self.ear.0.lock().unwrap_or_else(PoisonError::into_inner));
        let known = |event| {
            Some(match event {
                Event::PtyWrite(text) => ScreenEvent::Reply(text.into_bytes()),
                Event::ColorRequest(ix, answer) => {
                    let changed = (ix < ansi_colors())
                        .then(|| self.term.colors()[ix])
                        .flatten();
                    let color = changed.unwrap_or_else(|| {
                        let [r, g, b] = self.colors.of(ix);
                        Rgb { r, g, b }
                    });
                    ScreenEvent::Reply(answer(color).into_bytes())
                }
                Event::Title(title) => ScreenEvent::Title(Some(title)),
                Event::ResetTitle => ScreenEvent::Title(None),
                Event::ClipboardStore(ClipboardType::Clipboard, text) => ScreenEvent::Copy(text),
                Event::Bell => ScreenEvent::Bell,
                _ => return None,
            })
        };
        events.into_iter().filter_map(known).collect()
    }

    /// A frame of ours, drawn with lines.
    pub fn feed_frame(&mut self, bytes: &[u8]) {
        let first = self.here();
        self.feed(bytes);
        let lines = first..self.here();
        self.frame = Frame::find(&self.term, &self.blocks, lines);
    }

    /// The line of the cursor, counted from the first one of all.
    fn here(&self) -> i64 {
        self.blocks.top(&self.term) + i64::from(self.term.grid().cursor.point.line.0)
    }

    pub fn resize(&mut self, size: Size) {
        if size != self.size {
            let is_hidden = self.term.mode().contains(TermMode::ALT_SCREEN);
            // Behind another screen the places are marked already, until it goes.
            let moves = size.columns != self.size.columns && !is_hidden;
            if is_hidden {
                // Nobody can reach it there.
                self.frame = None;
            }
            if moves {
                if let Some(frame) = &mut self.frame {
                    frame.squeeze(&mut self.term, &self.blocks, size.columns.into());
                }
                let first = self.frame.map(|frame| frame.first);
                self.blocks.mark(&mut self.term, first);
            }
            self.size = size;
            self.term.resize(size);
            if moves {
                let first = self.blocks.find_again(&mut self.term);
                self.frame = self
                    .frame
                    .and_then(|frame| first.map(|first| frame.at(first)));
            }
            self.blocks.trim(&mut self.term);
        }
    }

    /// Positive goes back in time.
    pub fn scroll(&mut self, lines: i32) {
        if !self.has_folds() {
            self.term.scroll_display(Scroll::Delta(lines));
            return;
        }
        // What is folded away counts as nothing.
        let last = self.last_row();
        let to = self.walk(last, -lines);
        self.term.scroll_display(Scroll::Delta(last - to));
    }

    fn has_folds(&self) -> bool {
        self.blocks.has_folds() && !self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// The line of the terminal in the last row of the view.
    fn last_row(&self) -> i32 {
        let offset = i32::try_from(self.term.grid().display_offset()).unwrap_or(0);
        i32::from(self.size.lines) - 1 - offset
    }

    /// So many lines down, or up, without those that are folded away.
    fn walk(&self, from: i32, by: i32) -> i32 {
        let top = self.blocks.top(&self.term);
        let (first, last) = (self.term.topmost_line().0, self.term.bottommost_line().0);
        let mut line = i64::from(from);
        for _ in 0..by.unsigned_abs() {
            line += i64::from(by.signum());
            if let Some(folded) = self.blocks.folded_at(top + line) {
                line = if by > 0 { folded.end } else { folded.start - 1 } - top;
            }
            if line <= first.into() || line >= last.into() {
                break;
            }
        }
        i32::try_from(line).unwrap_or(from).clamp(first, last)
    }

    /// The line of the terminal in each row of the view. The last rows may be empty when much is
    /// folded away.
    fn shown(&self) -> Vec<Option<i32>> {
        let rows = i32::from(self.size.lines);
        let last = self.last_row();
        if !self.has_folds() {
            return (last + 1 - rows..=last).map(Some).collect();
        }
        let top = self.blocks.top(&self.term);
        let count = usize::from(self.size.lines);
        let (oldest, newest) = (self.term.topmost_line().0, self.term.bottommost_line().0);
        let folded = |line: i32| self.blocks.folded_at(top + i64::from(line));
        let near = |line: i64| i32::try_from(line - top).unwrap_or(oldest);
        let mut lines = Vec::with_capacity(count);
        let mut line = last;
        while lines.len() < count && line >= oldest {
            match folded(line) {
                Some(range) => line = near(range.start) - 1,
                None => {
                    lines.push(line);
                    line -= 1;
                }
            }
        }
        lines.reverse();
        // There is nothing older: the view goes on below.
        let mut line = last + 1;
        while lines.len() < count && line <= newest {
            match folded(line) {
                Some(range) => line = near(range.end),
                None => {
                    lines.push(line);
                    line += 1;
                }
            }
        }
        let mut rows: Vec<_> = lines.into_iter().map(Some).collect();
        rows.resize(count, None);
        rows
    }

    /// Leaves out what a command has printed, or shows it again. `false` when there is nothing.
    pub fn fold(&mut self, id: u64, is_folded: bool) -> bool {
        self.blocks.fold(id, is_folded)
    }

    /// So many lines above the end, or as many as there are.
    pub fn scroll_to(&mut self, offset: usize) {
        let to = i32::try_from(offset).unwrap_or(i32::MAX);
        let from = i32::try_from(self.term.grid().display_offset()).unwrap_or(0);
        self.term.scroll_display(Scroll::Delta(to - from));
    }

    fn point(&self, spot: Spot) -> (Point, Side) {
        let rows = self.shown();
        let row = usize::from(spot.line.min(self.size.lines - 1));
        // Below the last line there is only the end of it.
        let line = rows[..=row].iter().rev().find_map(|line| *line);
        let point = Point::new(
            GridLine(line.unwrap_or(0)),
            Column(spot.column.min(self.size.columns - 1).into()),
        );
        let side = if spot.is_right_half {
            Side::Right
        } else {
            Side::Left
        };
        (point, side)
    }

    pub fn select(&mut self, from: Spot, extent: Extent) {
        let kind = match extent {
            Extent::Letters => SelectionType::Simple,
            Extent::Word => SelectionType::Semantic,
            Extent::Line => SelectionType::Lines,
        };
        let (point, side) = self.point(from);
        self.term.selection = Some(Selection::new(kind, point, side));
    }

    /// Words and lines stay whole.
    pub fn select_to(&mut self, to: Spot) {
        let (point, side) = self.point(to);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side);
        }
    }

    /// Also what has left the screen at the top.
    pub fn select_all(&mut self) {
        let grid = self.term.grid();
        let (first, last) = (grid.topmost_line(), grid.bottommost_line());
        let mut all = Selection::new(
            SelectionType::Simple,
            Point::new(first, Column(0)),
            Side::Left,
        );
        all.update(Point::new(last, grid.last_column()), Side::Right);
        self.term.selection = Some(all);
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    pub fn scroll_to_end(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn modes(&self) -> Modes {
        let mode = *self.term.mode();
        Modes {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            app_keypad: mode.contains(TermMode::APP_KEYPAD),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            mouse: if mode.contains(TermMode::MOUSE_MOTION) {
                Mouse::Motion
            } else if mode.contains(TermMode::MOUSE_DRAG) {
                Mouse::Drag
            } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
                Mouse::Click
            } else {
                Mouse::Off
            },
            sgr_mouse: mode.contains(TermMode::SGR_MOUSE),
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
            alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
            reports_focus: mode.contains(TermMode::FOCUS_IN_OUT),
            backspace_is_h: false,
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let content = self.term.renderable_content();
        let offset = content.display_offset;
        let mut rows = vec![Row::default(); self.size.lines.into()];
        let shown = self.shown();
        for (row, line) in rows.iter_mut().zip(&shown) {
            let Some(line) = *line else {
                continue;
            };
            let cells = &self.term.grid()[GridLine(line)];
            for column in 0..self.size.columns {
                let cell = &cells[Column(column.into())];
                add(row, column, cell, content.colors);
            }
        }
        rows.iter_mut().for_each(trim);
        let shape = match content.cursor.shape {
            ansi::CursorShape::Hidden => None,
            ansi::CursorShape::Beam => Some(CursorShape::Beam),
            ansi::CursorShape::Underline => Some(CursorShape::Underline),
            ansi::CursorShape::Block | ansi::CursorShape::HollowBlock => Some(CursorShape::Block),
        };
        let point = content.cursor.point;
        let is_wide = self.term.grid()[point].flags.contains(Flags::WIDE_CHAR);
        let cursor = shape
            .zip(row_of(&shown, point.line))
            .map(|(shape, line)| Cursor {
                line,
                column: narrow(point.column.0),
                width: if is_wide { 2 } else { 1 },
                shape,
            });
        let (blocks, above) = if self.term.mode().contains(TermMode::ALT_SCREEN) {
            (Vec::new(), None)
        } else {
            let top = self.blocks.top(&self.term);
            let numbers: Vec<_> = shown
                .iter()
                .map(|line| line.map(|line| top + i64::from(line)))
                .collect();
            self.blocks.seen(&numbers, top + i64::from(point.line.0))
        };
        Snapshot {
            size: self.size,
            rows,
            cursor,
            selection: content
                .selection
                .map_or_else(Vec::new, |range| selected(&shown, range, self.size.columns)),
            offset,
            history: self.term.grid().history_size(),
            modes: self.modes(),
            blocks,
            above,
        }
    }

    /// Whether something waits for a password, as far as one can see. The letters of it would not
    /// be shown.
    pub fn asks_for_secret(&self) -> bool {
        const WORDS: [&str; 6] = [
            "password",
            "passphrase",
            "passcode",
            "code",
            "pin",
            "пароль",
        ];
        if self.term.mode().contains(TermMode::ALT_SCREEN) || self.line().is_some() {
            return false;
        }
        let cursor = &self.term.grid().cursor;
        // It may need several rows in a narrow pane.
        let (letters, places) = self.long_line(cursor.point.line.0);
        let end = cursor.point.column.0 + usize::from(cursor.input_needs_wrap);
        let is_before = |place: &(i32, Range<u16>)| {
            (place.0, usize::from(place.1.start)) < (cursor.point.line.0, end)
        };
        let before = letters.iter().zip(&places);
        let before = before.filter(|(_, place)| is_before(place));
        let before: String = before.map(|(letter, _)| letter).collect();
        let before = before.to_lowercase();
        let mut words = before.split(|letter: char| !letter.is_alphanumeric());
        before.trim_end().ends_with(':') && words.any(|word| WORDS.contains(&word))
    }

    /// How many lines the view is above the end.
    pub fn offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// The command to which a line in sight belongs.
    pub fn block_at(&self, row: u16) -> Option<u64> {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let line = (*self.shown().get(usize::from(row))?)?;
        let top = self.blocks.top(&self.term);
        let now = top + i64::from(self.term.grid().cursor.point.line.0);
        let (seen, _) = self.blocks.seen(&[Some(top + i64::from(line))], now);
        seen.first().map(|seen| seen.id)
    }

    /// What can be opened at this place.
    pub fn link_at(&self, spot: Spot) -> Option<Link> {
        let shown = self.shown();
        let line = (*shown.get(usize::from(spot.line))?)?;
        if spot.column >= self.size.columns {
            return None;
        }
        let (letters, places) = self.long_line(line);
        let under = |place: &(i32, Range<u16>)| place.0 == line && place.1.contains(&spot.column);
        let at = places.iter().position(under)?;
        let link_of = |ix: usize| {
            let (line, columns) = &places[ix];
            self.term.grid()[GridLine(*line)][Column(columns.start.into())].hyperlink()
        };
        let hidden = link_of(at);
        let is_hidden = hidden.is_some();
        let (range, target) = if let Some(hidden) = hidden {
            let address = hidden.uri();
            if !["http://", "https://"]
                .iter()
                .any(|scheme| address.starts_with(scheme))
            {
                return None;
            }
            let is_same = |ix: &usize| link_of(*ix).as_ref() == Some(&hidden);
            let start = (0..at).rev().take_while(is_same).last().unwrap_or(at);
            let end = (at..places.len()).take_while(is_same).last().unwrap_or(at);
            (start..end + 1, Target::Web(address.to_owned()))
        } else {
            links::find(&letters, at)?
        };
        let block = self.block_at(spot.line).and_then(|id| self.blocks.get(id));
        if let Target::Path { path, .. } = &target
            && let Some(block) = block
        {
            match links::away(&block.command) {
                Away::No => {}
                Away::User if path.starts_with(b"/") => {}
                Away::User | Away::Machine => return None,
            }
        }
        let mut cells: Vec<(u16, Range<u16>)> = Vec::new();
        for (line, columns) in &places[range] {
            let Some(row) = row_of(&shown, GridLine(*line)) else {
                continue;
            };
            match cells.last_mut() {
                Some((last, cells)) if *last == row => cells.end = columns.end,
                _ => cells.push((row, columns.clone())),
            }
        }
        Some(Link {
            target,
            cells,
            folder: block.and_then(|block| block.folder.clone()),
            is_hidden,
        })
    }

    /// The letters of a line that may go over several rows, and where each of them stands.
    fn long_line(&self, line: i32) -> (Vec<char>, Vec<(i32, Range<u16>)>) {
        // More is no text that a person reads.
        self.line_within(line, 20)
    }

    /// The same with so many rows above and below at most.
    fn line_within(&self, line: i32, rows: i32) -> (Vec<char>, Vec<(i32, Range<u16>)>) {
        let grid = self.term.grid();
        let goes_on = |line: i32| {
            let last = &grid[GridLine(line)][self.term.last_column()];
            last.flags.contains(Flags::WRAPLINE)
        };
        let (oldest, newest) = (self.term.topmost_line().0, self.term.bottommost_line().0);
        let (mut first, mut last) = (line, line);
        while first > oldest.max(line.saturating_sub(rows)) && goes_on(first - 1) {
            first -= 1;
        }
        while last < newest.min(line.saturating_add(rows)) && goes_on(last) {
            last += 1;
        }
        let (mut letters, mut places) = (Vec::new(), Vec::new());
        for line in first..=last {
            for column in 0..self.size.columns {
                let cell = &grid[GridLine(line)][Column(column.into())];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                    2
                } else {
                    1
                };
                letters.push(cell.c);
                places.push((line, column..column + width));
                // An accent has no cell of its own.
                for mark in cell.zerowidth().unwrap_or_default() {
                    letters.push(*mark);
                    places.push((line, column..column + width));
                }
            }
        }
        (letters, places)
    }

    /// Selects the next match from the selection on, or from the end, and brings it into sight. After
    /// the last one it starts again. The case matters only when there is a capital letter.
    pub fn find(&mut self, text: &str, way: Way) -> bool {
        self.find_in(text, way, None)
    }

    /// The same in the lines of one command, when there is one.
    pub fn find_in(&mut self, text: &str, way: Way, block: Option<u64>) -> bool {
        let before = self.term.selection.take();
        let before = before.and_then(|selection| selection.to_range(&self.term));
        let (first, last) = match block.map(|id| self.lines_of(id)) {
            Some(Some(lines)) => lines,
            // It is not here any more.
            Some(None) => return false,
            None => (self.term.topmost_line(), self.term.bottommost_line()),
        };
        let start = Point::new(first, Column(0));
        let end = Point::new(last, self.term.last_column());
        let is_inside = |from: Point, to: Point| from >= start && to <= end;
        let before = before.filter(|range| is_inside(range.start, range.end));
        let expression = as_it_is(text);
        // Too long a text is the only thing that can go wrong here.
        let Some(mut expression) = Some(expression)
            .filter(|expression| !expression.is_empty())
            .and_then(|expression| RegexSearch::new(&expression).ok())
        else {
            return false;
        };
        let (direction, edge) = match way {
            Way::Older => (Direction::Left, end),
            Way::Newer => (Direction::Right, start),
        };
        let from = before.map_or(end, |range| match way {
            Way::Older => range.start.sub(&self.term, Boundary::None, 1),
            Way::Newer => range.end.add(&self.term, Boundary::None, 1),
        });
        // Behind the last one of a command it starts again, and does not go on with the next.
        let found = [from, edge].into_iter().find_map(|from| {
            let found =
                self.term
                    .search_next(&mut expression, from, direction, Side::Left, None)?;
            is_inside(*found.start(), *found.end()).then_some(found)
        });
        let Some(found) = found else {
            return false;
        };
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        selection.update(*found.end(), Side::Right);
        self.term.selection = Some(selection);
        let line = self.blocks.top(&self.term) + i64::from(found.start().line.0);
        self.blocks.unfold_at(line);
        self.term.scroll_to_point(*found.start());
        true
    }
}

/// Where a line of the terminal is in the view, if it is there.
fn row_of(shown: &[Option<i32>], line: GridLine) -> Option<u16> {
    let row = shown.iter().position(|shown| *shown == Some(line.0))?;
    u16::try_from(row).ok()
}

fn selected(shown: &[Option<i32>], range: SelectionRange, columns: u16) -> Vec<(u16, Range<u16>)> {
    let lines = range.start.line.0..=range.end.line.0;
    let rows = (0..).zip(shown);
    rows.filter_map(|(row, line)| {
        let line = line.filter(|line| lines.contains(line))?;
        let is_edge = |edge: GridLine| range.is_block || edge.0 == line;
        let first = is_edge(range.start.line).then_some(narrow(range.start.column.0));
        let last = is_edge(range.end.line).then_some(narrow(range.end.column.0) + 1);
        Some((row, first.unwrap_or(0)..last.unwrap_or(columns)))
    })
    .collect()
}

/// `file://computer/path`, where odd bytes are written as `%20`.
fn read_folder(address: &[u8]) -> Option<ScreenEvent> {
    let rest = address.strip_prefix(b"file://")?;
    let start = rest.iter().position(|byte| *byte == b'/')?;
    let (computer, coded) = rest.split_at(start);
    let digit = |byte: Option<&u8>| char::from(*byte?).to_digit(16);
    let mut path = Vec::with_capacity(coded.len());
    let mut at = 0;
    while let Some(byte) = coded.get(at) {
        let two = (digit(coded.get(at + 1)), digit(coded.get(at + 2)));
        match two {
            (Some(high), Some(low)) if *byte == b'%' => {
                path.push(u8::try_from(high * 16 + low).ok()?);
                at += 3;
            }
            _ => {
                path.push(*byte);
                at += 1;
            }
        }
    }
    Some(ScreenEvent::Folder {
        computer: String::from_utf8_lossy(computer).into_owned(),
        path,
    })
}

/// An expression that finds exactly this text.
fn as_it_is(text: &str) -> String {
    let mut expression = String::with_capacity(text.len());
    for letter in text.chars() {
        if r"\.+*?()|[]{}^$#&-~".contains(letter) {
            expression.push('\\');
        }
        expression.push(letter);
    }
    expression
}

/// How many colours a program can change.
const fn ansi_colors() -> usize {
    alacritty_terminal::term::color::COUNT
}

/// Columns come from a `Size`, so they always fit.
fn narrow(column: usize) -> u16 {
    u16::try_from(column).unwrap_or(u16::MAX)
}

fn ink(color: Color, changed: &Changed) -> Ink {
    let (ix, usual) = match color {
        Color::Spec(Rgb { r, g, b }) => return Ink::Rgb(r, g, b),
        Color::Indexed(ix) => (ix.into(), Ink::Palette(ix)),
        Color::Named(name) => match name {
            NamedColor::Background => (name as usize, Ink::Background),
            NamedColor::Foreground
            | NamedColor::BrightForeground
            | NamedColor::DimForeground
            | NamedColor::Cursor => (NamedColor::Foreground as usize, Ink::Foreground),
            _ => {
                let ix = match name as usize {
                    ix @ 0..=15 => ix,
                    // The faint ones. How faint they are is told by the style.
                    ix => ix - NamedColor::DimBlack as usize,
                };
                (ix, Ink::Palette(u8::try_from(ix).unwrap_or(0)))
            }
        },
    };
    changed[ix].map_or(usual, |Rgb { r, g, b }| Ink::Rgb(r, g, b))
}

fn style(cell: &Cell, changed: &Changed) -> Style {
    let (mut front, mut back) = (ink(cell.fg, changed), ink(cell.bg, changed));
    if cell.flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut front, &mut back);
    }
    Style {
        ink: front,
        paper: back,
        is_bold: cell.flags.contains(Flags::BOLD),
        is_dim: cell.flags.contains(Flags::DIM),
        is_italic: cell.flags.contains(Flags::ITALIC),
        is_underlined: cell.flags.intersects(Flags::ALL_UNDERLINES),
        is_struck: cell.flags.contains(Flags::STRIKEOUT),
    }
}

/// Adds a cell to its row: to the run before it, or as a new one.
fn add(row: &mut Row, column: u16, cell: &Cell, changed: &Changed) {
    if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
        return;
    }
    let is_wide = cell.flags.contains(Flags::WIDE_CHAR);
    let more = cell.zerowidth().unwrap_or_default();
    let letter = if cell.flags.contains(Flags::HIDDEN) || cell.c.is_control() {
        ' '
    } else {
        cell.c
    };
    let style = style(cell, changed);
    // A letter of several signs or of two cells would push the ones after it out of their places.
    let is_alone = is_wide || !more.is_empty();
    let last = row.runs.last_mut().filter(|run| {
        let is_plain = usize::from(run.width) == run.text.chars().count();
        !is_alone && is_plain && run.style == style
    });
    if let Some(run) = last {
        run.width += 1;
        run.text.push(letter);
        return;
    }
    let mut text = String::from(letter);
    text.extend(more);
    row.runs.push(Run {
        column,
        width: if is_wide { 2 } else { 1 },
        text,
        style,
    });
}

/// Takes away what is empty at the end.
fn trim(row: &mut Row) {
    while let Some(run) = row.runs.last_mut() {
        let style = run.style;
        if style.paper != Ink::Background || style.is_underlined || style.is_struck {
            break;
        }
        let kept = run.text.trim_end_matches(' ').len();
        if kept > 0 {
            // Spaces are one byte and one cell each.
            run.width -= narrow(run.text.len() - kept);
            run.text.truncate(kept);
            break;
        }
        row.runs.pop();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::{Ink, Row};

    fn screen() -> Screen {
        Screen::new(Size::new(20, 4), Colors::default())
    }

    impl Screen {
        /// Counted from the first line there ever was.
        fn selected_line(&self) -> Option<i64> {
            let range = self.term.selection.as_ref()?.to_range(&self.term)?;
            Some(self.blocks.top(&self.term) + i64::from(range.start.line.0))
        }
    }

    fn rows(screen: &Screen) -> Vec<String> {
        screen.snapshot().rows.iter().map(Row::text).collect()
    }

    #[test]
    fn the_folder_is_that_of_its_command() {
        let mut screen = screen();
        screen.listen_for("w".to_owned());
        let shell = |folder: &str, command: &str, printed: &str| {
            format!(
                "\x1b]7;file://web{folder}\x07\x1b]133;A;w\x07$ \x1b]133;B;w\x07{command}\r\n\
                 \x1b]133;C;w\x07{printed}\r\n\x1b]133;D;0;w\x07"
            )
        };
        screen.feed(shell("/srv", "ls", "a.txt").as_bytes());
        screen.feed(shell("/etc", "ls", "b.txt").as_bytes());
        let folder = |line| {
            let link = screen.link_at(spot(line, 1)).unwrap();
            link.folder.map(|folder| String::from_utf8(folder).unwrap())
        };
        // The first line has gone up.
        assert_eq!(folder(0).as_deref(), Some("/srv"));
        assert_eq!(folder(2).as_deref(), Some("/etc"));
    }

    #[test]
    fn a_question_for_a_password_is_seen() {
        let asks = |said: &str| {
            let mut screen = Screen::new(Size::new(60, 4), Colors::default());
            screen.feed(said.as_bytes());
            screen.asks_for_secret()
        };
        for said in [
            "[sudo] password for me: ",
            "Password:",
            "Enter passphrase for key '/home/me/.ssh/id': ",
            "Пароль: ",
            "(current) UNIX password: ",
            "Verification code: ",
            "first\r\nme@db's password: ",
        ] {
            assert!(asks(said), "{said}");
        }
        for said in [
            "",
            "me@web:~$ ",
            "me@web:~$ grep password: notes",
            "Password: \r\nme@web:~$ ",
            "Username: ",
            "\x1b[?1049hPassword: ",
        ] {
            assert!(!asks(said), "{said}");
        }
    }

    #[test]
    fn text_and_colours_become_runs() {
        let mut screen = screen();
        screen.feed(b"a\x1b[31mb\x1b[0mc");
        let snapshot = screen.snapshot();
        let runs = &snapshot.rows[0].runs;
        let seen: Vec<_> = runs.iter().map(|run| (&*run.text, run.style.ink)).collect();
        assert_eq!(
            seen,
            [
                ("a", Ink::Foreground),
                ("b", Ink::Palette(1)),
                ("c", Ink::Foreground)
            ]
        );
    }

    #[test]
    fn marks_do_not_pile_up_on_one_letter() {
        let mut screen = screen();
        let marks = "\u{301}".repeat(100_000);
        screen.feed(format!("e{marks}か{marks}\x1b[2;20Hz{marks}").as_bytes());
        let length = |line: usize| screen.snapshot().rows[line].text().trim().chars().count();
        assert_eq!((length(0), length(1)), (2 * 17, 17));
        // Families of emoji stay whole.
        let family = "👩\u{200d}👩\u{200d}👧";
        screen.feed(format!("\x1b[3;1H{family}").as_bytes());
        assert!(rows(&screen)[2].contains("👩\u{200d}"));
    }

    #[test]
    fn repeating_without_end_does_not_keep_the_screen_busy() {
        let mut screen = screen();
        // Without a limit this is enough for the whole past.
        screen.feed(&[b"x".as_slice(), &b"\x1b[65535b".repeat(5)].concat());
        let lines = screen.snapshot().history;
        assert!(lines < 5_000, "{lines}");
        // One that a program may well ask for.
        screen.feed(b"\x1b[2J\x1b[Hab\x1b[5b");
        assert_eq!(rows(&screen)[0], "abbbbbb");
    }

    #[test]
    fn long_titles_are_cut() {
        let mut screen = screen();
        let title = "x".repeat(100_000);
        let events = screen.feed(format!("\x1b]0;{title}\x07").as_bytes());
        assert_eq!(events, [ScreenEvent::Title(Some("x".repeat(256)))]);
    }

    #[test]
    fn reverse_video_swaps_ink_and_paper() {
        let mut screen = screen();
        screen.feed(b"\x1b[31;7mx");
        let style = screen.snapshot().rows[0].runs[0].style;
        assert_eq!((style.ink, style.paper), (Ink::Background, Ink::Palette(1)));
    }

    #[test]
    fn a_coloured_end_of_a_line_is_kept() {
        let mut screen = screen();
        screen.feed(b"a\x1b[44m\x1b[K");
        let snapshot = screen.snapshot();
        let last = snapshot.rows[0].runs.last().unwrap();
        assert_eq!(last.style.paper, Ink::Palette(4));
        assert_eq!(last.column + last.width, 20);
    }

    #[test]
    fn a_letter_cut_between_two_pieces_is_whole() {
        let mut screen = screen();
        for byte in "привет".as_bytes() {
            screen.feed(&[*byte]);
        }
        assert_eq!(rows(&screen)[0], "привет");
    }

    #[test]
    fn a_wide_letter_is_a_run_of_its_own() {
        let mut screen = screen();
        screen.feed("a漢b".as_bytes());
        let snapshot = screen.snapshot();
        let runs = snapshot.rows[0].runs.iter();
        let seen: Vec<_> = runs.map(|run| (run.column, run.width)).collect();
        assert_eq!(seen, [(0, 1), (1, 2), (3, 1)]);
    }

    #[test]
    fn the_shell_tells_where_it_is() {
        let events = screen().feed(b"\x1b]7;file://web-01/home/me/a%20b%2\x07$ ");
        let wanted = ScreenEvent::Folder {
            computer: "web-01".to_owned(),
            path: b"/home/me/a b%2".to_vec(),
        };
        assert_eq!(events, [wanted]);
        assert_eq!(screen().feed(b"\x1b]7;nonsense\x07"), []);
    }

    #[test]
    fn words_get_a_colour_where_there_is_none() {
        let mut screen = Screen::new(Size::new(80, 4), Colors::default());
        screen.feed(b"2 Errors, [ok] errorless \x1b[34merror\x1b[0m WARN \x1b[1mfail\x1b[0med\r\n");
        screen.feed("ошибка error漢".as_bytes());
        let mut snapshot = screen.snapshot();
        let before: Vec<_> = snapshot.rows.iter().map(Row::text).collect();
        snapshot.color_words();
        let after: Vec<_> = snapshot.rows.iter().map(Row::text).collect();
        assert_eq!(before, after);
        let colored = |row: usize| -> Vec<_> {
            let runs = snapshot.rows[row].runs.iter();
            let is_colored = |run: &&Run| run.style.ink != Ink::Foreground;
            runs.filter(is_colored)
                .map(|run| (&*run.text, run.column, run.style.ink))
                .collect()
        };
        let [red, green, yellow, blue] = [1, 2, 3, 4].map(Ink::Palette);
        let wanted = [
            ("Errors", 2, red),
            ("ok", 11, green),
            ("error", 25, blue),
            ("WARN", 31, yellow),
        ];
        assert_eq!(colored(0), wanted);
        assert_eq!(colored(1), []);
    }

    #[test]
    fn questions_are_answered() {
        let events = screen().feed(b"\x1b[6n");
        assert_eq!(events, [ScreenEvent::Reply(b"\x1b[1;1R".to_vec())]);
    }

    #[test]
    fn the_background_colour_is_told() {
        let colors = Colors {
            background: [0x07, 0x08, 0x0a],
            ..Colors::default()
        };
        let events = Screen::new(Size::new(20, 4), colors).feed(b"\x1b]11;?\x07");
        assert_eq!(
            events,
            [ScreenEvent::Reply(
                b"\x1b]11;rgb:0707/0808/0a0a\x07".to_vec()
            )]
        );
    }

    #[test]
    fn a_program_can_copy_but_not_read_the_clipboard() {
        let mut screen = screen();
        assert_eq!(
            screen.feed(b"\x1b]52;c;aGk=\x07"),
            [ScreenEvent::Copy("hi".to_owned())]
        );
        assert_eq!(screen.feed(b"\x1b]52;c;?\x07"), []);
    }

    #[test]
    fn the_title_comes_and_goes() {
        let mut screen = screen();
        // As vim does it: keeps the title there was, and gives it back at the end.
        screen.feed(b"\x1b[22;0t");
        assert_eq!(
            screen.feed(b"\x1b]0;vim\x07"),
            [ScreenEvent::Title(Some("vim".to_owned()))]
        );
        assert_eq!(screen.feed(b"\x1b[23;0t"), [ScreenEvent::Title(None)]);
    }

    #[test]
    fn ten_thousand_lines_are_kept() {
        let mut screen = screen();
        screen.feed(&b"line\r\n".repeat(12_000));
        assert_eq!(screen.snapshot().history, 10_000);
    }

    #[test]
    fn new_output_does_not_move_someone_who_scrolled_back() {
        let mut screen = screen();
        for line in 0..20 {
            screen.feed(format!("line {line}\r\n").as_bytes());
        }
        screen.scroll(5);
        let before = rows(&screen);
        screen.feed(b"more\r\nand more\r\n");
        assert_eq!(rows(&screen), before);
        screen.scroll_to_end();
        assert_eq!(rows(&screen)[2], "and more");
    }

    #[test]
    fn a_window_of_no_size_survives() {
        let mut screen = screen();
        screen.feed(b"hello");
        screen.resize(Size::new(0, 0));
        assert_eq!(
            screen.snapshot().size,
            Size {
                columns: 2,
                lines: 1
            }
        );
        screen.feed(b"!");
        screen.resize(Size::new(20, 4));
        assert!(
            rows(&screen).contains(&"hello!".to_owned()),
            "{:?}",
            rows(&screen)
        );
    }

    #[test]
    fn a_full_screen_program_gives_the_old_screen_back() {
        let mut screen = screen();
        screen.feed(b"shell\x1b[?1049h\x1b[Hvim");
        assert!(screen.modes().alt_screen);
        assert_eq!(rows(&screen)[0], "vim");
        screen.feed(b"\x1b[?1049l");
        assert_eq!(rows(&screen)[0], "shell");
    }

    #[test]
    fn the_cursor_is_hidden_when_the_program_wants_it() {
        let mut screen = screen();
        screen.feed(b"ab");
        let cursor = screen.snapshot().cursor.unwrap();
        assert_eq!((cursor.line, cursor.column), (0, 2));
        screen.feed(b"\x1b[?25l");
        assert_eq!(screen.snapshot().cursor, None);
    }

    #[test]
    fn a_long_picture_that_is_held_back_comes_whole() {
        let mut screen = screen();
        let mut text = "\x1b[?2026h".to_owned();
        for line in 0..2000 {
            text += &format!("{line:>96}\r\n");
        }
        text += "the end\x1b[?2026l";
        // In pieces, as it arrives.
        for piece in text.as_bytes().chunks(1024) {
            screen.feed(piece);
        }
        let rows = rows(&screen);
        assert_eq!(rows.last().unwrap(), "the end", "{rows:#?}");
    }

    /// A program can ask to show nothing until it has drawn everything, and then die.
    #[test]
    fn an_unfinished_picture_is_shown_in_the_end() {
        let mut screen = screen();
        assert_eq!(screen.holds_back_until(), None);
        screen.feed(b"\x1b[?2026hhalf");
        assert!(screen.holds_back_until().unwrap() > Instant::now());
        assert_eq!(rows(&screen)[0], "");
        screen.show_held_back();
        assert_eq!(rows(&screen)[0], "half");
        assert_eq!(screen.holds_back_until(), None);
    }

    fn spot(line: u16, column: u16) -> Spot {
        Spot {
            line,
            column,
            is_right_half: false,
        }
    }

    #[test]
    fn a_word_is_selected_whole() {
        let mut screen = screen();
        screen.feed("one привет two".as_bytes());
        screen.select(spot(0, 6), Extent::Word);
        assert_eq!(screen.selected_text().as_deref(), Some("привет"));
        assert_eq!(screen.snapshot().selection, [(0, 4..10)]);
    }

    #[test]
    fn a_line_longer_than_the_screen_is_copied_as_one() {
        let mut screen = screen();
        screen.feed(b"first\r\n0123456789012345678901234\r\nlast");
        screen.select(spot(1, 3), Extent::Line);
        assert_eq!(
            screen.selected_text().as_deref().map(str::trim_end),
            Some("0123456789012345678901234")
        );
    }

    #[test]
    fn letters_are_selected_from_half_to_half() {
        let mut screen = screen();
        screen.feed(b"abcdef");
        screen.select(spot(0, 1), Extent::Letters);
        assert_eq!(screen.selected_text(), None);
        screen.select_to(Spot {
            is_right_half: true,
            ..spot(0, 3)
        });
        assert_eq!(screen.selected_text().as_deref(), Some("bcd"));
        screen.clear_selection();
        assert_eq!(screen.selected_text(), None);
    }

    #[test]
    fn the_selection_moves_with_its_text() {
        let mut screen = screen();
        screen.feed(b"wanted\r\nb\r\nc\r\nd");
        screen.select(spot(0, 0), Extent::Word);
        screen.feed(b"\r\ne\r\nf");
        assert_eq!(screen.selected_text().as_deref(), Some("wanted"));
        // Above the screen, until one scrolls there.
        assert_eq!(screen.snapshot().selection, []);
        screen.scroll(2);
        assert_eq!(screen.snapshot().selection, [(0, 0..6)]);
        screen.select(spot(1, 0), Extent::Word);
        assert_eq!(screen.selected_text().as_deref(), Some("b"));
    }

    #[test]
    fn one_can_go_to_any_line_of_the_past() {
        let mut screen = screen();
        for _ in 0..50 {
            screen.feed(b"x\r\n");
        }
        screen.scroll_to(30);
        assert_eq!(screen.snapshot().offset, 30);
        screen.scroll_to(5000);
        assert_eq!(screen.snapshot().offset, screen.snapshot().history);
    }

    #[test]
    fn signs_are_looked_for_as_they_are() {
        let mut screen = screen();
        screen.feed(b"a.b axb\r\n(x) [y] <z> a\\b");
        assert!(screen.find("a.b", Way::Older));
        assert_eq!(screen.snapshot().selection, [(0, 0..3)]);
        assert!(!screen.find("A.B", Way::Older));
        for text in ["(x)", "[y] <z>", "a\\b"] {
            assert!(screen.find(text, Way::Older), "{text}");
            assert_eq!(screen.selected_text().as_deref(), Some(text));
        }
    }

    #[test]
    fn only_a_capital_letter_makes_the_case_matter() {
        let mut screen = screen();
        screen.feed("Привет\r\nпривет".as_bytes());
        assert!(screen.find("привет", Way::Older));
        assert_eq!(screen.snapshot().selection, [(1, 0..6)]);
        assert!(screen.find("привет", Way::Older));
        assert_eq!(screen.snapshot().selection, [(0, 0..6)]);
        screen.clear_selection();
        assert!(screen.find("Привет", Way::Older));
        assert_eq!(screen.snapshot().selection, [(0, 0..6)]);
    }

    #[test]
    fn one_goes_from_match_to_match_and_around() {
        let mut screen = screen();
        screen.feed(b"x1 x2\r\nx3");
        let mut go = |way| {
            assert!(screen.find("x", way));
            screen.snapshot().selection
        };
        assert_eq!(go(Way::Older), [(1, 0..1)]);
        assert_eq!(go(Way::Older), [(0, 3..4)]);
        assert_eq!(go(Way::Older), [(0, 0..1)]);
        assert_eq!(go(Way::Older), [(1, 0..1)]);
        assert_eq!(go(Way::Newer), [(0, 0..1)]);
        assert_eq!(go(Way::Newer), [(0, 3..4)]);
    }

    #[test]
    fn the_past_is_searched_and_shown() {
        let mut screen = screen();
        screen.feed(b"needle\r\n");
        for _ in 0..5000 {
            screen.feed(b"hay\r\n");
        }
        assert!(screen.find("needle", Way::Older));
        let snapshot = screen.snapshot();
        assert!(snapshot.offset > 4900);
        assert_eq!(snapshot.selection.len(), 1);
        assert!(!screen.find("nothing", Way::Older));
        assert_eq!(screen.selected_text(), None);
        assert!(!screen.find("", Way::Older));
    }

    #[test]
    fn a_question_that_needs_several_rows_is_seen() {
        let said = "[sudo] password for evgeniy.karamyshev: ";
        let key = "Enter passphrase for key '/home/me/.ssh/id_ed25519': ";
        for said in [said, key, said.trim_end()] {
            for columns in [10, 24, 39, 40, 80] {
                let mut screen = Screen::new(Size::new(columns, 8), Colors::default());
                screen.feed(format!("first\r\n{said}").as_bytes());
                assert!(screen.asks_for_secret(), "{said} {columns}");
                screen.feed(b"\r\nLogin: ");
                assert!(!screen.asks_for_secret());
            }
        }
    }

    #[test]
    fn a_path_inside_another_machine_is_no_link() {
        let target = |command: &str, text: &str| {
            let mut screen = Screen::new(Size::new(60, 6), Colors::default());
            screen.listen_for("w".to_owned());
            let said = format!(
                "\x1b]7;file://web/srv\x07\x1b]133;A;w\x07$ \x1b]133;B;w\x07{command}\r\n\
                 \x1b]133;C;w\x07{text}\r\n"
            );
            screen.feed(said.as_bytes());
            screen.link_at(spot(1, 1)).is_some()
        };
        for command in [
            "ssh db",
            "sudo ssh db",
            "sudo -u me /usr/bin/ssh db",
            "cd /x && mosh db",
            "docker exec -it web sh",
            "docker compose exec web sh",
            "TERM=xterm kubectl exec pod -- ls",
        ] {
            assert!(!target(command, "a.txt"), "{command}");
            assert!(!target(command, "/etc/hosts"), "{command}");
            assert!(target(command, "https://a.io"), "{command}");
        }
        for command in [
            "su",
            "su - root",
            "sudo -i",
            "sudo su",
            "bash",
            "exec zsh -l",
        ] {
            assert!(!target(command, "a.txt"), "{command}");
            assert!(!target(command, "~/a.txt"), "{command}");
            assert!(target(command, "/etc/hosts"), "{command}");
        }
        for command in [
            "ls",
            "sudo ls",
            "bash x.sh",
            "grep ssh a.txt",
            "docker ps",
            "ssh-keygen",
        ] {
            assert!(target(command, "a.txt"), "{command}");
        }
    }

    #[test]
    fn a_path_keeps_its_combining_letters() {
        let mut screen = screen();
        let name = "/srv/мои\u{306}.txt";
        screen.feed(name.as_bytes());
        let link = screen.link_at(spot(0, 8)).unwrap();
        let path = name.as_bytes().to_vec();
        assert_eq!(link.target, Target::Path { path, line: None });
        assert_eq!(link.cells, [(0, 0..12)]);
    }

    #[test]
    fn a_search_stays_in_its_command() {
        let mut screen = Screen::new(Size::new(20, 6), Colors::default());
        screen.listen_for("w".to_owned());
        let sign = |what: &str| format!("\x1b]133;{what};w\x07");
        for command in ["one x", "two x", "three"] {
            let (a, b, c, d) = (sign("A"), sign("B"), sign("C"), sign("D;0"));
            let said = format!("{a}$ {b}{command}\r\n{c}a {command}\r\nb x\r\n{d}");
            screen.feed(said.as_bytes());
        }
        let ids: Vec<_> = screen.blocks().iter().map(|block| block.id).collect();
        let mut look = |text: &str, way, block| {
            let is_found = screen.find_in(text, way, block);
            let line = screen.selected_line();
            assert_eq!(is_found, line.is_some());
            line
        };
        // Its prompt is in line 3. It goes around at both ends.
        let older: Vec<_> = (0..4)
            .map(|_| look("x", Way::Older, Some(ids[1])))
            .collect();
        assert_eq!(older, [Some(5), Some(4), Some(3), Some(5)]);
        let newer: Vec<_> = (0..3)
            .map(|_| look("x", Way::Newer, Some(ids[1])))
            .collect();
        assert_eq!(newer, [Some(3), Some(4), Some(5)]);
        assert_eq!(look("one", Way::Older, Some(ids[1])), None);
        assert_eq!(look("three", Way::Newer, Some(ids[1])), None);
        assert_eq!(look("x", Way::Older, Some(99)), None);
        assert_eq!(look("three", Way::Older, None), Some(7));
    }

    #[test]
    fn the_block_of_a_row_is_the_one_in_the_picture() {
        let mut screen = Screen::new(Size::new(20, 6), Colors::default());
        screen.listen_for("w".to_owned());
        let sign = |what: &str| format!("\x1b]133;{what};w\x07");
        for command in ["one", "two", "three", "four"] {
            let (a, b, c, d) = (sign("A"), sign("B"), sign("C"), sign("D;0"));
            screen.feed(format!("{a}$ {b}{command}\r\n{c}said\r\n{d}").as_bytes());
        }
        for lines in [0, 1, 2] {
            screen.scroll(lines);
            let snapshot = screen.snapshot();
            assert_eq!(screen.offset(), snapshot.offset);
            for row in 0..7 {
                let mut seen = snapshot.blocks.iter();
                let seen = seen.find(|seen| (seen.first..=seen.last).contains(&row));
                assert_eq!(screen.block_at(row), seen.map(|seen| seen.id), "{row}");
            }
        }
        assert!(screen.block_at(0).is_some());
        screen.feed(b"\x1b[?1049h");
        assert_eq!(screen.block_at(0), None);
    }
}
