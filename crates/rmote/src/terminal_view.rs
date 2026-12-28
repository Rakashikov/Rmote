//! Draws a terminal and passes on what is typed.

use std::ops::Range;

use gpui_kit::{
    App, Bounds, Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
    Font, FontStyle, FontWeight, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Pixels, Point, Render, ShapedLine, StrikethroughStyle,
    Styled as _, Subscription, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, canvas,
    component::ActiveTheme as _, div, fill, outline, point, size,
};
use rmote_terminal::{Cursor, CursorShape, Held, Ink, Key, Run, Size, Snapshot, Style, press};

use crate::{actions::TERMINAL, boxes, terminal::Terminal, theme};

pub struct TerminalView {
    terminal: Entity<Terminal>,
    focus: FocusHandle,
    /// What an input method has not finished yet.
    unfinished: Option<String>,
    /// Where the window of the input method belongs.
    cursor: Option<Bounds<Pixels>>,
    _subscriptions: [Subscription; 3],
}

impl TerminalView {
    pub fn new(terminal: Entity<Terminal>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = [
            cx.observe(&terminal, |_, _, cx| cx.notify()),
            cx.on_focus(&focus, window, |this, _, cx| this.tell_focus(true, cx)),
            cx.on_blur(&focus, window, |this, _, cx| this.tell_focus(false, cx)),
        ];
        Self {
            terminal,
            focus,
            unfinished: None,
            cursor: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn terminal(&self) -> &Entity<Terminal> {
        &self.terminal
    }

    fn tell_focus(&mut self, is_here: bool, cx: &mut Context<Self>) {
        cx.notify();
        self.terminal.update(cx, |terminal, cx| {
            terminal.tell_focus(is_here, cx);
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // While an input method is at work the keys are its own.
        if keystroke.modifiers.platform || self.unfinished.is_some() {
            return;
        }
        let key = Key {
            name: &keystroke.key,
            text: keystroke.key_char.as_deref(),
            held: Held {
                control: keystroke.modifiers.control,
                alt: keystroke.modifiers.alt,
                shift: keystroke.modifiers.shift,
            },
        };
        let bytes = press(&key, self.terminal.read(cx).modes());
        if let Some(bytes) = bytes {
            cx.stop_propagation();
            self.terminal
                .update(cx, |terminal, cx| terminal.send(bytes, cx));
        }
    }

    /// Fits the terminal into its place, and gets everything ready to be painted.
    fn prepare(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Picture {
        let pen = Pen::new(bounds, window, cx);
        let snapshot = self.terminal.update(cx, |terminal, cx| {
            terminal.resize(pen.fitting(bounds), cx);
            terminal.snapshot()
        });
        let is_active = self.focus.is_focused(window) && window.is_window_active();
        let mut picture = Picture::default();
        for (line, row) in (0..).zip(&snapshot.rows) {
            for run in &row.runs {
                pen.run(line, run, &mut picture, window);
            }
        }
        self.cursor = snapshot
            .cursor
            .map(|cursor| pen.cells(cursor.line, cursor.column, cursor.width));
        if let (Some(text), Some(cursor)) = (&self.unfinished, snapshot.cursor) {
            pen.unfinished(text, cursor, &mut picture, window);
        } else if let Some(cursor) = snapshot.cursor {
            pen.cursor(cursor, &snapshot, is_active, &mut picture, window);
        }
        picture
    }
}

/// Later parts lie on top of earlier ones.
#[derive(Default)]
struct Picture {
    papers: Vec<(Bounds<Pixels>, Hsla)>,
    boxes: Vec<(Bounds<Pixels>, Hsla)>,
    texts: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<(Bounds<Pixels>, Hsla)>,
    frame: Option<(Bounds<Pixels>, Hsla)>,
    /// The letter in the cursor, or what is being typed.
    on_top: Option<(Point<Pixels>, ShapedLine)>,
}

impl Picture {
    fn paint(self, line_height: Pixels, window: &mut Window, cx: &mut App) {
        for (bounds, color) in self.papers.into_iter().chain(self.boxes) {
            window.paint_quad(fill(bounds, color));
        }
        let mut write = |(origin, text): (Point<Pixels>, ShapedLine), window: &mut Window| {
            if let Err(error) = text.paint(origin, line_height, TextAlign::Left, None, window, cx) {
                tracing::warn!(%error, "could not paint a line of the terminal");
            }
        };
        for text in self.texts {
            write(text, window);
        }
        if let Some((bounds, color)) = self.cursor {
            window.paint_quad(fill(bounds, color));
        }
        if let Some((bounds, color)) = self.frame {
            window.paint_quad(outline(bounds, color, gpui_kit::BorderStyle::Solid));
        }
        if let Some(text) = self.on_top {
            write(text, window);
        }
    }
}

/// Knows where the cells are and how letters look.
struct Pen {
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
    letter_size: Pixels,
    font: Font,
}

impl Pen {
    fn new(bounds: Bounds<Pixels>, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let letter_size = theme.mono_font_size;
        let font = Font {
            family: theme.mono_font_family.clone(),
            features: theme::plain_letters(),
            ..Font::default()
        };
        let texts = window.text_system();
        let width = texts
            .ch_advance(texts.resolve_font(&font), letter_size)
            .unwrap_or(letter_size * 0.6);
        Self {
            origin: bounds.origin + point(theme::TERMINAL_EDGE, theme::TERMINAL_TOP),
            cell: size(width, theme::terminal_row_height()),
            letter_size,
            font,
        }
    }

    fn fitting(&self, bounds: Bounds<Pixels>) -> Size {
        Size::new(
            whole((bounds.size.width - theme::TERMINAL_EDGE * 2.) / self.cell.width),
            whole((bounds.size.height - theme::TERMINAL_TOP) / self.cell.height),
        )
    }

    fn cells(&self, line: u16, column: u16, width: u16) -> Bounds<Pixels> {
        let origin = self.origin
            + point(
                self.cell.width * f32::from(column),
                self.cell.height * f32::from(line),
            );
        Bounds::new(
            origin,
            size(self.cell.width * f32::from(width), self.cell.height),
        )
    }

    fn shape(
        &self,
        text: String,
        style: Style,
        color: Hsla,
        is_even: bool,
        window: &Window,
    ) -> ShapedLine {
        let line = TextRun {
            len: text.len(),
            font: Font {
                weight: if style.is_bold {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                },
                style: if style.is_italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
                ..self.font.clone()
            },
            color,
            background_color: None,
            underline: style.is_underlined.then_some(UnderlineStyle {
                thickness: theme::TERMINAL_LINE,
                color: None,
                wavy: false,
            }),
            strikethrough: style.is_struck.then_some(StrikethroughStyle {
                thickness: theme::TERMINAL_LINE,
                color: None,
            }),
        };
        window.text_system().shape_line(
            text.into(),
            self.letter_size,
            &[line],
            is_even.then_some(self.cell.width),
        )
    }

    fn run(&self, line: u16, run: &Run, picture: &mut Picture, window: &Window) {
        let style = run.style;
        let place = self.cells(line, run.column, run.width);
        let is_on_window = style.paper == Ink::Background;
        if !is_on_window {
            picture.papers.push((place, theme::ink(style.paper, false)));
        }
        let color = letters(style);
        // One letter for every cell. Others are alone in their run.
        let is_even = run.text.chars().count() == usize::from(run.width);
        let mut text = run.text.clone();
        if is_even && !run.text.is_ascii() {
            text = (run.column..)
                .zip(run.text.chars())
                .map(|(column, letter)| {
                    if self.draw(letter, self.cells(line, column, 1), color, picture) {
                        ' '
                    } else {
                        letter
                    }
                })
                .collect();
        }
        if style.is_underlined || style.is_struck || !text.trim().is_empty() {
            let text = self.shape(text, style, color, is_even, window);
            picture.texts.push((place.origin, text));
        }
    }

    /// Whether the letter was one of a frame, which the font must not draw then.
    fn draw(&self, letter: char, cell: Bounds<Pixels>, color: Hsla, picture: &mut Picture) -> bool {
        let line = theme::TERMINAL_LINE;
        let Some(parts) = boxes::parts(letter, cell.size.width / line, cell.size.height / line, 1.)
        else {
            return false;
        };
        picture.boxes.extend(parts.into_iter().map(|part| {
            let bounds = Bounds::from_corners(
                cell.origin + point(line * part.left, line * part.top),
                cell.origin + point(line * part.right, line * part.bottom),
            );
            (bounds, color.opacity(part.opacity))
        }));
        true
    }

    fn cursor(
        &self,
        cursor: Cursor,
        snapshot: &Snapshot,
        is_active: bool,
        picture: &mut Picture,
        window: &Window,
    ) {
        let mut place = self.cells(cursor.line, cursor.column, cursor.width);
        let color = theme::ink(Ink::Foreground, false);
        if !is_active {
            picture.frame = Some((place, color));
            return;
        }
        match cursor.shape {
            CursorShape::Block => {
                if let Some((text, style)) = letter_at(snapshot, cursor) {
                    let ink = theme::ink(Ink::Background, false);
                    let text = self.shape(text, style, ink, false, window);
                    picture.on_top = Some((place.origin, text));
                }
            }
            CursorShape::Beam => place.size.width = theme::TERMINAL_CURSOR,
            CursorShape::Underline => {
                place.origin.y += place.size.height - theme::TERMINAL_CURSOR;
                place.size.height = theme::TERMINAL_CURSOR;
            }
        }
        picture.cursor = Some((place, color));
    }

    fn unfinished(&self, text: &str, cursor: Cursor, picture: &mut Picture, window: &Window) {
        let style = Style {
            ink: Ink::Foreground,
            paper: Ink::Background,
            is_bold: false,
            is_dim: false,
            is_italic: false,
            is_underlined: true,
            is_struck: false,
        };
        let mut place = self.cells(cursor.line, cursor.column, cursor.width);
        let text = self.shape(text.to_owned(), style, letters(style), false, window);
        place.size.width = text.width;
        // It covers what is there, and is no part of the text yet.
        picture.cursor = Some((place, theme::ink(Ink::Background, false)));
        picture.on_top = Some((place.origin, text));
    }
}

fn letters(style: Style) -> Hsla {
    let color = theme::ink(style.ink, style.paper == Ink::Background);
    if style.is_dim {
        color.opacity(theme::FAINT)
    } else {
        color
    }
}

/// The letter in the cursor. Frames are left to the cursor: it covers them.
fn letter_at(snapshot: &Snapshot, cursor: Cursor) -> Option<(String, Style)> {
    let row = snapshot.rows.get(usize::from(cursor.line))?;
    let run = row
        .runs
        .iter()
        .find(|run| (run.column..run.column + run.width).contains(&cursor.column))?;
    let is_even = run.text.chars().count() == usize::from(run.width);
    let text = if is_even {
        let place = usize::from(cursor.column - run.column);
        run.text.chars().nth(place)?.to_string()
    } else {
        run.text.clone()
    };
    Some((text, run.style))
}

/// How many cells fit.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "too small and too big ones end at the limits"
)]
fn whole(cells: f32) -> u16 {
    cells as u16
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.unfinished.as_ref().map_or(0, |text| utf16(text));
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.unfinished.as_ref().map(|text| 0..utf16(text))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.unfinished = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unfinished = None;
        cx.notify();
        if !text.is_empty() {
            let bytes = text.as_bytes().to_vec();
            self.terminal
                .update(cx, |terminal, cx| terminal.send(bytes, cx));
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unfinished = Some(text.to_owned()).filter(|text| !text.is_empty());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.cursor
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// Windows counts letters this way.
fn utf16(text: &str) -> usize {
    text.encode_utf16().count()
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (before, view) = (cx.entity(), cx.entity());
        let focus = self.focus.clone();
        div()
            .size_full()
            .key_context(TERMINAL)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus.focus(window, cx)),
            )
            .cursor_text()
            .child(
                canvas(
                    move |bounds, window, cx| {
                        before.update(cx, |this, cx| this.prepare(bounds, window, cx))
                    },
                    move |bounds, picture, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                        picture.paint(theme::terminal_row_height(), window, cx);
                    },
                )
                .size_full(),
            )
    }
}
