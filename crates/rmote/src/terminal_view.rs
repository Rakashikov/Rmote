//! Draws a terminal and passes on what is typed.

mod drawing;

use drawing::{Pen, letter_size};
use mouse::{Pressed, held};
use typing::Kept;
pub(crate) use typing::Put;
mod linking;
mod mouse;
mod typing;

use std::{
    collections::VecDeque,
    ops::Range,
    time::{Duration, SystemTime},
};

use gpui_kit::{
    App, AppContext as _, Bounds, ClipboardItem, Context, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, FontStyle, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, Render, ScrollDelta, ScrollEvent, ShapedLine, SharedString,
    StatefulInteractiveElement as _, StrikethroughStyle, Styled as _, Subscription, Task,
    TestSupportExt as _, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Icon, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
    },
    div, fill, outline, point,
    prelude::FluentBuilder as _,
    size,
};
use jiff::tz::TimeZone;
use rmote_core::Scheme;
use rmote_terminal::{
    Act, BlockState, Button as Pushed, Cursor, CursorShape, Extent, Held, Ink, Key, Mouse, Run,
    Screen, Seen, Size, Snapshot, Spot, Style, Way, paste, paste_starts_commands, point as mouse,
    press,
};

use linking::Linking;
pub(crate) use linking::{OpenPath, Reveal};

use crate::{
    actions::{
        Copy, Find, NextCommand, Paste, PreviousCommand, ScrollPageDown, ScrollPageUp, TERMINAL,
    },
    arrival::Arrival,
    block_view::{self, BUTTONS, columns, free_row, room},
    boxes,
    completion_list::{CompletionList, ListEvent, Place, Sight},
    connection::Connection,
    find_bar::{Closed, FindBar},
    ghost::{Ghost, PAUSE},
    past::Past,
    settings::{self, LinkClick},
    terminal::{Source, State, Terminal, TerminalEvent},
    theme,
};

/// Something for the program, before it has become bytes: they are not the same for every one.
#[derive(Clone, Debug)]
pub(crate) enum Typed {
    Key(Keystroke),
    Letters(String),
    Pasted(String),
    /// For the line of the shell, and whether it shall run.
    Command(String, bool),
}

/// The window has to say who gets it.
pub(crate) struct Handed(pub Typed);

impl EventEmitter<Handed> for TerminalView {}

/// A command that shall become a snippet.
pub(crate) struct SaveSnippet(pub String);

impl EventEmitter<SaveSnippet> for TerminalView {}

pub struct TerminalView {
    /// What is typed here goes to others, too.
    is_together: bool,
    terminal: Entity<Terminal>,
    focus: FocusHandle,
    /// What an input method has not finished yet.
    unfinished: Option<String>,
    /// Where the window of the input method belongs.
    cursor: Option<Bounds<Pixels>>,
    /// Where the cells were drawn last.
    pen: Option<Pen>,
    pressed: Option<Pressed>,
    /// The cell a program was told about last. It need not hear of every pixel.
    told: Option<Spot>,
    /// Parts of a line the wheel has turned.
    turned: f32,
    past: Past,
    arrival: Arrival,
    find: Option<(Entity<FindBar>, Subscription)>,
    /// What was in sight when it was drawn last.
    shown: Shown,
    /// The block under the mouse.
    hovered: Option<u64>,
    /// Draws the time of a command that runs once a second.
    ticking: Option<Task<()>>,
    linking: Linking,
    ghost: Ghost,
    list: Entity<CompletionList>,
    /// Until the user stops typing.
    /// Typed after a key that still waits.
    held: VecDeque<Kept>,
    pausing: Option<Task<()>>,
    _subscriptions: [Subscription; 5],
}

/// The commands in sight, for what lies over the terminal.
#[derive(Clone, Default, PartialEq)]
struct Shown {
    /// The buttons of a block, by their row.
    buttons: Option<(Seen, u16)>,
    /// Begins above the first row.
    above: Option<(u64, SharedString)>,
}

/// What can be done with a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockAct {
    CopyOutput,
    CopyCommand,
    Repeat,
    Fold,
    Save,
}

impl TerminalView {
    pub fn new(terminal: Entity<Terminal>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let list = cx.new(|_| CompletionList::new(terminal.clone()));
        let subscriptions = [
            cx.observe(&terminal, |this, _, cx| {
                this.follow_the_line(cx);
                cx.notify();
            }),
            cx.subscribe(&terminal, |this, _, event, cx| match event {
                TerminalEvent::Copy(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                }
                TerminalEvent::Arrived(_) => {
                    this.arrival.begin(cx);
                    this.forget_links();
                    this.list.update(cx, CompletionList::begin_anew);
                    this.held.clear();
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe(&list, |this, _, event, cx| match event {
                ListEvent::Typed(edit) if edit.delete == 0 => {
                    this.ghost.type_letters(&edit.text);
                }
                ListEvent::Typed(_) => this.ghost.press(),
                ListEvent::Free => this.press_held(cx),
            }),
            cx.on_focus(&focus, window, |this, _, cx| this.tell_focus(true, cx)),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.list.update(cx, CompletionList::hide);
                this.tell_focus(false, cx);
            }),
        ];
        Self {
            is_together: false,
            terminal,
            focus,
            unfinished: None,
            cursor: None,
            pen: None,
            pressed: None,
            told: None,
            turned: 0.,
            past: Past::default(),
            arrival: Arrival::default(),
            find: None,
            shown: Shown::default(),
            hovered: None,
            ticking: None,
            linking: Linking::default(),
            ghost: Ghost::default(),
            list,
            held: VecDeque::new(),
            pausing: None,
            _subscriptions: subscriptions,
        }
    }

    fn row_height(&self, cx: &App) -> Pixels {
        let size = self.terminal.read(cx).options().size;
        theme::terminal_row_height(letter_size(size, cx))
    }

    /// What a pane needs for so many letters.
    pub(crate) fn room_for(&self, columns: u16, lines: u16) -> gpui_kit::Size<Pixels> {
        let cell = self.pen.as_ref().map(|pen| pen.cell).unwrap_or_default();
        size(
            cell.width * f32::from(columns) + theme::TERMINAL_EDGE * 2. + theme::PANE_GAP * 2.,
            cell.height * f32::from(lines) + theme::TERMINAL_TOP * 2. + theme::PANE_HEAD,
        )
    }

    fn tell_focus(&mut self, is_here: bool, cx: &mut Context<Self>) {
        cx.notify();
        self.terminal.update(cx, |terminal, cx| {
            terminal.tell_focus(is_here, cx);
        });
    }

    /// A lost connection comes back by itself, or with its button: what is typed blindly must not
    /// do anything then.
    fn start_again(&mut self, cx: &mut Context<Self>) {
        let source = self.terminal.read(cx).source().clone();
        match source {
            Source::Server(connection) if connection.read(cx).is_over() => {
                connection.update(cx, Connection::reconnect);
                self.terminal.update(cx, Terminal::restart);
            }
            _ => self.terminal.update(cx, Terminal::restart),
        }
    }

    pub(crate) fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// The list at the cursor.
    pub fn completions(&self, cx: &App) -> Option<Sight> {
        self.list.read(cx).sight()
    }

    /// What stands after the cursor in grey.
    pub fn suggested(&self) -> Option<&str> {
        self.ghost.shown()
    }

    pub(crate) fn terminal(&self) -> &Entity<Terminal> {
        &self.terminal
    }

    pub(crate) fn go_to_command(&mut self, way: Way, cx: &mut Context<Self>) {
        self.terminal.update(cx, |terminal, cx| {
            terminal.look(
                |screen| {
                    // After the last one there is the line where one types.
                    if !screen.scroll_to_block(way) && way == Way::Newer {
                        screen.scroll_to_end();
                    }
                },
                cx,
            );
        });
    }

    /// The one under the mouse, the first one in sight of those that one has gone back to, or the
    /// last one that is over.
    fn chosen(&self, cx: &App) -> Option<u64> {
        let terminal = self.terminal.read(cx);
        let snapshot = terminal.snapshot();
        let first = snapshot.blocks.iter().find(|seen| seen.has_head);
        let first = first.filter(|_| snapshot.offset > 0).map(|seen| seen.id);
        self.hovered.or(first).or_else(|| terminal.last_finished())
    }

    /// The one to search in: also one that still runs.
    fn meant(&self, cx: &App) -> Option<(u64, SharedString)> {
        const LONGEST: usize = 60;
        let terminal = self.terminal.read(cx);
        let id = self.chosen(cx).or_else(|| terminal.last_block())?;
        let id = if self.hovered.is_none() && terminal.snapshot().offset == 0 {
            terminal.last_block()?
        } else {
            id
        };
        let command = terminal.block(id)?.command;
        let first = command.lines().next().unwrap_or_default();
        let mut short: String = first.chars().take(LONGEST).collect();
        if short.len() < command.len() {
            short.push('…');
        }
        Some((id, short.into()))
    }

    /// Without a block it is the one that the user means most likely.
    pub(crate) fn act_on_block(
        &mut self,
        act: BlockAct,
        id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = id.or_else(|| self.chosen(cx)) else {
            return;
        };
        let Some(block) = self.terminal.read(cx).block(id) else {
            return;
        };
        match act {
            BlockAct::CopyOutput => {
                let output = self
                    .terminal
                    .update(cx, |terminal, cx| terminal.look(|it| it.output(id), cx));
                if let Some(output) = output {
                    cx.write_to_clipboard(ClipboardItem::new_string(output));
                }
            }
            BlockAct::CopyCommand => {
                cx.write_to_clipboard(ClipboardItem::new_string(block.command));
            }
            BlockAct::Repeat => {
                if self.is_together {
                    // To all of them, as the bar says.
                    self.insert(&block.command, false, window, cx);
                } else {
                    self.terminal.update(cx, |terminal, cx| {
                        terminal.type_command(&block.command, cx);
                    });
                }
            }
            BlockAct::Save => cx.emit(SaveSnippet(block.command)),
            BlockAct::Fold => {
                self.terminal.update(cx, |terminal, cx| {
                    terminal.look(|screen| screen.fold(id, !block.is_folded), cx);
                });
            }
        }
        cx.notify();
    }

    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.terminal.update(cx, |terminal, cx| {
            terminal.look(Screen::select_all, cx);
        });
        cx.notify();
    }

    pub(crate) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.terminal.update(cx, |terminal, cx| {
            terminal.look(|screen| screen.selected_text(), cx)
        });
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(crate) fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let block = self.meant(cx);
        let (bar, _) = self.find.get_or_insert_with(|| {
            let bar = cx.new(|cx| FindBar::new(self.terminal.clone(), window, cx));
            let closed = cx.subscribe_in(&bar, window, |this, _, _: &Closed, window, cx| {
                this.find = None;
                this.focus.focus(window, cx);
                cx.notify();
            });
            (bar, closed)
        });
        bar.update(cx, |bar, cx| {
            bar.aim(block, cx);
            bar.focus(window, cx);
        });
        cx.notify();
    }

    fn scroll_page(&mut self, is_up: bool, cx: &mut Context<Self>) {
        // A program that fills the screen has pages of its own.
        if self.terminal.read(cx).modes().alt_screen {
            cx.propagate();
            return;
        }
        self.terminal.update(cx, |terminal, cx| {
            let lines = i32::from(terminal.size().lines);
            terminal.look(
                |screen| screen.scroll(if is_up { lines } else { -lines }),
                cx,
            );
        });
    }

    /// In the middle of a cell, in the window.
    pub(crate) fn middle(&self, line: u16, column: u16) -> Option<Point<Pixels>> {
        Some(self.pen.as_ref()?.cells(line, column, 1).center())
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.open_wanted_menu(window, cx);
        let (before, view) = (cx.entity(), cx.entity());
        let focus = self.focus.clone();
        let row_height = self.row_height(cx);
        let scheme = self.terminal.read(cx).scheme(cx);
        let paper = theme::ink(Ink::Background, false, scheme);
        let terminal = div()
            .id("terminal")
            .test_support()
            .relative()
            .size_full()
            .bg(paper)
            // Text of a shell that is gone.
            .when(*self.terminal.read(cx).state() == State::Lost, |view| {
                view.opacity(theme::FAINT)
            })
            .key_context(TERMINAL)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|this, _: &PreviousCommand, _, cx| {
                this.go_to_command(Way::Older, cx);
            }))
            .on_action(cx.listener(|this, _: &NextCommand, _, cx| {
                this.go_to_command(Way::Newer, cx);
            }))
            .on_action(cx.listener(|this, _: &ScrollPageUp, _, cx| this.scroll_page(true, cx)))
            .on_action(cx.listener(|this, _: &ScrollPageDown, _, cx| this.scroll_page(false, cx)))
            .on_any_mouse_down(cx.listener(Self::on_mouse_down))
            .on_scroll(cx.listener(Self::on_wheel))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                this.hold_control(event.modifiers.control, cx);
            }))
            .cursor_text()
            .when(self.is_on_link(cx), |view| view.cursor_pointer())
            .child(
                canvas(
                    move |bounds, window, cx| {
                        before.update(cx, |this, cx| this.prepare(bounds, window, cx))
                    },
                    move |bounds, picture, window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, view.clone()),
                            cx,
                        );
                        let moving = view.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase.bubble() {
                                moving.update(cx, |this, cx| this.on_mouse_move(event, bounds, cx));
                            }
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase.bubble() {
                                view.update(cx, |this, cx| this.on_mouse_up(event, cx));
                            }
                        });
                        picture.paint(row_height, window, cx);
                    },
                )
                .size_full(),
            )
            .when(!self.past.is_empty(), |view| view.child(self.past.bar()))
            .children(self.render_above(paper, cx))
            .children(self.render_buttons(cx))
            .children(self.render_link_address(cx))
            .children(self.render_link_menu())
            .child(self.list.clone())
            .children(self.arrival.render(paper, window, cx));
        // The bar stands beside the terminal: what is typed there must not reach the program.
        div()
            .flex()
            .flex_col()
            .size_full()
            .on_action(cx.listener(Self::find))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(terminal)
                    .children(self.find.as_ref().map(|(bar, _)| bar.clone())),
            )
            .children(self.render_end(cx))
    }
}
