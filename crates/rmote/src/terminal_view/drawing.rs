//! How the terminal is drawn.

use super::*;

pub(super) const PLAIN: Style = Style {
    ink: Ink::Foreground,
    paper: Ink::Background,
    is_bold: false,
    is_dim: false,
    is_italic: false,
    is_underlined: false,
    is_struck: false,
};

/// Later parts lie on top of earlier ones.
#[derive(Default)]
pub(super) struct Picture {
    pub(super) papers: Vec<(Bounds<Pixels>, Hsla)>,
    pub(super) marks: Vec<(Bounds<Pixels>, Hsla)>,
    pub(super) boxes: Vec<(Bounds<Pixels>, Hsla)>,
    pub(super) texts: Vec<(Point<Pixels>, ShapedLine)>,
    pub(super) cursor: Option<(Bounds<Pixels>, Hsla)>,
    pub(super) frame: Option<(Bounds<Pixels>, Hsla)>,
    /// The letter in the cursor, or what is being typed.
    pub(super) on_top: Option<(Point<Pixels>, ShapedLine)>,
}

/// Its own, or that of the settings.
pub(super) fn letter_size(own: Option<u16>, cx: &App) -> Pixels {
    theme::letter_size(own.unwrap_or_else(|| settings::get(cx).letters))
}

/// Knows where the cells are and how letters look.
pub(super) struct Pen {
    pub(super) origin: Point<Pixels>,
    pub(super) cell: gpui_kit::Size<Pixels>,
    pub(super) letter_size: Pixels,
    pub(super) font: Font,
    pub(super) scheme: Scheme,
}

pub(super) fn letters(style: Style, scheme: Scheme) -> Hsla {
    let color = theme::ink(style.ink, style.paper == Ink::Background, scheme);
    if style.is_dim {
        color.opacity(theme::FAINT)
    } else {
        color
    }
}

/// The letter in the cursor. Frames are left to the cursor: it covers them.
pub(super) fn letter_at(snapshot: &Snapshot, cursor: Cursor) -> Option<(String, Style)> {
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

impl Picture {
    pub(super) fn paint(self, line_height: Pixels, window: &mut Window, cx: &mut App) {
        for (bounds, color) in self.papers.into_iter().chain(self.marks).chain(self.boxes) {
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

impl Pen {
    pub(super) fn new(
        bounds: Bounds<Pixels>,
        terminal: &Terminal,
        window: &Window,
        cx: &App,
    ) -> Self {
        let options = terminal.options();
        let letter_size = letter_size(options.size, cx);
        let family = options.font.clone().map(SharedString::from);
        let font = Font {
            family: family.unwrap_or_else(|| cx.theme().mono_font_family.clone()),
            features: theme::plain_letters(),
            ..Font::default()
        };
        let texts = window.text_system();
        let width = texts
            .ch_advance(texts.resolve_font(&font), letter_size)
            .unwrap_or(letter_size * 0.6);
        Self {
            origin: bounds.origin + point(theme::TERMINAL_EDGE, theme::TERMINAL_TOP),
            cell: size(width, theme::terminal_row_height(letter_size)),
            letter_size,
            font,
            scheme: terminal.scheme(cx),
        }
    }

    pub(super) fn fitting(&self, bounds: Bounds<Pixels>) -> Size {
        Size::new(
            theme::whole((bounds.size.width - theme::TERMINAL_EDGE * 2.) / self.cell.width),
            theme::whole((bounds.size.height - theme::TERMINAL_TOP) / self.cell.height),
        )
    }

    /// The cell at a place in the window, or the nearest one.
    pub(super) fn spot(&self, position: Point<Pixels>, size: Size) -> Spot {
        let from = position - self.origin;
        let across = (from.x / self.cell.width).max(0.);
        let (line, column) = (
            theme::whole(from.y / self.cell.height),
            theme::whole(across),
        );
        Spot {
            line: line.min(size.lines - 1),
            column: column.min(size.columns - 1),
            is_right_half: column >= size.columns || across.fract() >= 0.5,
        }
    }

    pub(super) fn cells(&self, line: u16, column: u16, width: u16) -> Bounds<Pixels> {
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

    pub(super) fn shape(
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

    pub(super) fn run(&self, line: u16, run: &Run, picture: &mut Picture, window: &Window) {
        let style = run.style;
        let place = self.cells(line, run.column, run.width);
        let is_on_window = style.paper == Ink::Background;
        if !is_on_window {
            picture
                .papers
                .push((place, theme::ink(style.paper, false, self.scheme)));
        }
        let color = letters(style, self.scheme);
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
    pub(super) fn draw(
        &self,
        letter: char,
        cell: Bounds<Pixels>,
        color: Hsla,
        picture: &mut Picture,
    ) -> bool {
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

    pub(super) fn cursor(
        &self,
        cursor: Cursor,
        snapshot: &Snapshot,
        is_active: bool,
        picture: &mut Picture,
        window: &Window,
    ) {
        let mut place = self.cells(cursor.line, cursor.column, cursor.width);
        let color = theme::ink(Ink::Foreground, false, self.scheme);
        if !is_active {
            picture.frame = Some((place, color));
            return;
        }
        match cursor.shape {
            CursorShape::Block => {
                if let Some((text, style)) = letter_at(snapshot, cursor) {
                    let ink = theme::ink(Ink::Background, false, self.scheme);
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

    pub(super) fn unfinished(
        &self,
        text: &str,
        cursor: Cursor,
        picture: &mut Picture,
        window: &Window,
    ) {
        let style = Style {
            is_underlined: true,
            ..PLAIN
        };
        let mut place = self.cells(cursor.line, cursor.column, cursor.width);
        let text = self.shape(
            text.to_owned(),
            style,
            letters(style, self.scheme),
            false,
            window,
        );
        place.size.width = text.width;
        // It covers what is there, and is no part of the text yet.
        picture.cursor = Some((place, theme::ink(Ink::Background, false, self.scheme)));
        picture.on_top = Some((place.origin, text));
    }
}

impl TerminalView {
    /// The stripes of the commands, and what became of them.
    pub(super) fn draw_blocks(
        &mut self,
        pen: &Pen,
        snapshot: &Snapshot,
        bounds: Bounds<Pixels>,
        picture: &mut Picture,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = SystemTime::now();
        let zone = TimeZone::system();
        let wanted = columns(pen.cell.height * 1.4 * f32::from(BUTTONS), pen.cell.width);
        let hovered = snapshot
            .blocks
            .iter()
            .find(|seen| Some(seen.id) == self.hovered);
        let buttons = hovered.and_then(|seen| Some((*seen, free_row(snapshot, seen, wanted)?)));
        for seen in &snapshot.blocks {
            let first = pen.cells(seen.first, 0, 1);
            let last = pen.cells(seen.last, 0, 1);
            let stripe = Bounds::from_corners(
                point(bounds.left() + theme::BLOCK_EDGE, first.top()),
                point(
                    bounds.left() + theme::BLOCK_EDGE + theme::BLOCK_STRIPE,
                    last.bottom() - theme::BLOCK_GAP,
                ),
            );
            picture.marks.push((stripe, block_view::color(seen.state)));
            let has_buttons = buttons.is_some_and(|(_, row)| row == seen.first);
            if !seen.has_head || has_buttons {
                continue;
            }
            let color = match seen.state {
                BlockState::Done => cx.theme().muted_foreground,
                state => block_view::color(state),
            };
            let text = block_view::note(seen, now, &zone);
            let text = pen.shape(text, PLAIN, color, false, window);
            if room(snapshot, seen.first) >= columns(text.width, pen.cell.width) {
                let edge = pen.cells(seen.first, snapshot.size.columns, 0).left();
                picture
                    .texts
                    .push((point(edge - text.width, first.top()), text));
            }
        }
        let runs = snapshot
            .blocks
            .iter()
            .any(|seen| seen.state == BlockState::Runs);
        if runs && self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |this, cx| {
                    this.ticking = None;
                    cx.notify();
                });
            }));
        }
        let above = snapshot.above.as_ref().filter(|_| snapshot.offset > 0);
        let above = above.map(|(id, command)| {
            let command = command.lines().next().unwrap_or_default().to_owned();
            (*id, SharedString::from(command))
        });
        let shown = Shown { buttons, above };
        if self.shown != shown {
            self.shown = shown;
            // What lies over the terminal was made before this was known.
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
    }

    /// Fits the terminal into its place, and gets everything ready to be painted.
    pub(super) fn prepare(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Picture {
        let pen = Pen::new(bounds, self.terminal.read(cx), window, cx);
        let wanted = self.past.wanted();
        let mut snapshot = self.terminal.update(cx, |terminal, cx| {
            terminal.resize(pen.fitting(bounds), cx);
            if let Some(offset) = wanted {
                terminal.scroll_to(offset);
            }
            terminal.snapshot()
        });
        let suggested = self.ghost.shown().filter(|_| self.unfinished.is_none());
        if let Some(text) = suggested.filter(|_| snapshot.offset == 0) {
            snapshot.suggest(text);
        }
        self.past
            .show(bounds, pen.cell.height, snapshot.history, snapshot.offset);
        let is_active = self.focus.is_focused(window) && window.is_window_active();
        let mut picture = Picture::default();
        for (line, row) in (0..).zip(&snapshot.rows) {
            for run in &row.runs {
                pen.run(line, run, &mut picture, window);
            }
        }
        self.draw_blocks(&pen, &snapshot, bounds, &mut picture, window, cx);
        // What is drawn may be other text than the mouse has seen.
        self.look_under(cx);
        for (line, columns) in self.lit_link(cx).iter().flat_map(|link| &link.cells) {
            let mut place = pen.cells(*line, columns.start, columns.end - columns.start);
            place.origin.y = place.bottom() - theme::LINK_LINE;
            place.size.height = theme::LINK_LINE;
            picture.boxes.push((place, theme::accent()));
        }
        for (line, columns) in &snapshot.selection {
            let width = columns.end - columns.start;
            let place = pen.cells(*line, columns.start, width);
            picture.marks.push((place, theme::selection()));
        }
        self.cursor = snapshot
            .cursor
            .map(|cursor| pen.cells(cursor.line, cursor.column, cursor.width));
        if let (Some(text), Some(cursor)) = (&self.unfinished, snapshot.cursor) {
            pen.unfinished(text, cursor, &mut picture, window);
        } else if let Some(cursor) = snapshot.cursor {
            pen.cursor(cursor, &snapshot, is_active, &mut picture, window);
        }
        let place = Place {
            cell: pen.cell,
            bounds: bounds.size,
            cursor: snapshot.cursor.map_or(0, |cursor| cursor.line),
        };
        self.list.update(cx, |list, _| list.set_place(place));
        self.pen = Some(pen);
        picture
    }

    /// What can be done with the block under the mouse.
    pub(super) fn render_buttons(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (seen, row) = self.shown.buttons?;
        let height = self.pen.as_ref()?.cell.height;
        let colors = cx.theme();
        let (fold, fold_hint) = if seen.hidden > 0 {
            (IconName::ChevronsUpDown, "Show the output")
        } else {
            (IconName::ChevronsDownUp, "Hide the output")
        };
        let buttons = [
            (
                "copy output",
                IconName::Copy,
                "Copy the output",
                BlockAct::CopyOutput,
            ),
            (
                "copy command",
                IconName::SquareTerminal,
                "Copy the command",
                BlockAct::CopyCommand,
            ),
            (
                "repeat command",
                IconName::Repeat,
                "Type it again, without running it",
                BlockAct::Repeat,
            ),
            (
                "save command",
                IconName::BookmarkPlus,
                "Save as a snippet",
                BlockAct::Save,
            ),
            ("fold output", fold, fold_hint, BlockAct::Fold),
        ];
        Some(
            h_flex()
                .id("block buttons")
                .test_support()
                .absolute()
                .top(theme::TERMINAL_TOP + height * f32::from(row))
                .right(theme::TERMINAL_EDGE)
                .h(height)
                .rounded(theme::CHIP_RADIUS)
                .bg(colors.popover)
                .shadow_sm()
                // A press here selects no letters.
                .occlude()
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .children(buttons.map(|(id, icon, hint, act)| {
                    Button::new(id)
                        .ghost()
                        .h(height)
                        .w(self.button_width())
                        .icon(Icon::new(icon).size(theme::BLOCK_ICON))
                        .tooltip(hint)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.act_on_block(act, Some(seen.id), window, cx);
                            this.focus.focus(window, cx);
                        }))
                })),
        )
    }

    pub(super) fn button_width(&self) -> Pixels {
        let height = self
            .pen
            .as_ref()
            .map_or(Pixels::ZERO, |pen| pen.cell.height);
        height * 1.4
    }

    /// Whose output it is that one has gone back in.
    pub(super) fn render_above(
        &self,
        paper: Hsla,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (id, command) = self.shown.above.clone()?;
        let pen = self.pen.as_ref()?;
        let colors = cx.theme();
        Some(
            h_flex()
                .id("command above")
                .test_support()
                .absolute()
                .top_0()
                .left_0()
                .right(theme::TERMINAL_EDGE)
                .h(theme::TERMINAL_TOP + pen.cell.height)
                .pl(theme::TERMINAL_EDGE)
                .gap_2()
                .bg(paper)
                .border_b_1()
                .border_color(colors.border)
                .occlude()
                .cursor_pointer()
                .font_family(pen.font.family.clone())
                .text_size(pen.letter_size)
                .text_color(colors.muted_foreground)
                .hover(|row| row.text_color(colors.foreground))
                .child(
                    Icon::new(IconName::ChevronUp)
                        .flex_none()
                        .size(theme::SMALL_ICON),
                )
                .child(div().min_w_0().truncate().child(command))
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.terminal.update(cx, |terminal, cx| {
                        terminal.look(|screen| screen.show_block(id), cx);
                    });
                })),
        )
    }

    /// Why there is no program any more, and what can be done about it.
    pub(super) fn render_end(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let colors = cx.theme();
        let (id, said, color) = match self.terminal.read(cx).state() {
            // The window says it above the terminal.
            State::Runs | State::Waits | State::Lost => return None,
            State::Ended {
                code: Some(code @ 1..),
            } => {
                let said = format!("Ended with code {code}");
                (said.clone(), said, colors.foreground)
            }
            State::Ended { .. } => ("Ended".into(), "Ended".into(), colors.foreground),
            State::NotStarted { reason } => ("not started".into(), reason.clone(), colors.danger),
        };
        Some(
            h_flex()
                .id(SharedString::from(id))
                .test_support()
                .flex_none()
                .pl(theme::TERMINAL_EDGE)
                .pr(theme::TERMINAL_EDGE)
                .py_2()
                .gap_3()
                .border_t_1()
                .border_color(colors.border)
                .child(div().min_w_0().text_color(color).child(said))
                .child(
                    div()
                        .flex_none()
                        .text_color(colors.muted_foreground)
                        .child("Enter starts it again"),
                ),
        )
    }
}
