//! Draws a terminal and passes on what is typed.

mod linking;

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

const UNSEEN: &str = "Press Enter to run it: RMote does not see commands begin and end here";
const BUSY: &str = "A program runs here. Try again when it has ended";

/// What has become of a command that was put on the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Put {
    Done,
    /// It should have run, but was only typed.
    Typed,
    /// A program runs there, and got nothing.
    Busy,
}

enum Kept {
    Key(Keystroke),
    Letters(String),
}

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

/// What the mouse is doing while a button is down.
#[derive(Clone, Copy)]
enum Pressed {
    Selects,
    Opens,
    Tells(Pushed),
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

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // While an input method is at work the keys are its own.
        if keystroke.modifiers.platform || self.unfinished.is_some() {
            return;
        }
        if *self.terminal.read(cx).state() != State::Runs {
            if keystroke.key == "enter" {
                cx.stop_propagation();
                self.start_again(cx);
            }
            return;
        }
        // Closing the window, and its menu.
        if keystroke.modifiers.alt
            && !keystroke.modifiers.control
            && matches!(&*keystroke.key, "f4" | "space")
        {
            return;
        }
        if keystroke.modifiers.control && keystroke.key == "c" && !keystroke.modifiers.shift {
            self.terminal
                .update(cx, |terminal, _| terminal.stop_pasting());
        }
        if self.press_key(keystroke, cx) {
            cx.stop_propagation();
        }
    }

    /// Whether the key was for the terminal, or for something in it.
    fn press_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let key = Key {
            name: &keystroke.key,
            text: keystroke.key_char.as_deref(),
            held: held(keystroke.modifiers),
        };
        let bytes = press(&key, self.terminal.read(cx).modes());
        if self.is_together {
            if bytes.is_some() {
                cx.emit(Handed(Typed::Key(keystroke.clone())));
            }
            return bytes.is_some();
        }
        if self.list.read(cx).is_waiting() {
            if keystroke.modifiers.control && keystroke.key == "c" {
                self.finish_waiting(cx);
            } else {
                // One more for the same choice would take something that nobody has seen.
                let is_again = keystroke.key == "tab" && self.held.is_empty();
                if bytes.is_some() && !is_again {
                    self.held.push_back(Kept::Key(keystroke.clone()));
                }
                return bytes.is_some();
            }
        }
        // A list for a line that is no longer in sight would be about nothing.
        if self.list.update(cx, |list, cx| list.key(&key, cx)) || self.takes_suggestion(&key, cx) {
            return true;
        }
        let Some(bytes) = bytes else {
            return false;
        };
        self.press_other(cx);
        self.terminal
            .update(cx, |terminal, cx| terminal.send(bytes, cx));
        true
    }

    fn type_letters(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.is_together {
            cx.emit(Handed(Typed::Letters(text.to_owned())));
            return;
        }
        self.ghost.type_letters(text);
        self.list.update(cx, |list, _| list.press());
        let bytes = text.as_bytes().to_vec();
        self.terminal
            .update(cx, |terminal, cx| terminal.send(bytes, cx));
    }

    /// The keys that came while one of them waited, up to the next that has to wait.
    fn press_held(&mut self, cx: &mut Context<Self>) {
        while !self.list.read(cx).is_waiting()
            && let Some(kept) = self.held.pop_front()
        {
            if *self.terminal.read(cx).state() != State::Runs {
                self.held.clear();
                return;
            }
            match kept {
                Kept::Key(keystroke) => {
                    self.press_key(&keystroke, cx);
                }
                Kept::Letters(letters) => self.type_letters(&letters, cx),
            }
        }
    }

    /// From now on the window says who gets what is typed here.
    pub(crate) fn set_together(&mut self, is_together: bool, cx: &mut Context<Self>) {
        self.finish_waiting(cx);
        self.is_together = is_together;
        self.ghost.press();
        self.ghost.hide();
        self.list.update(cx, CompletionList::hide);
        cx.notify();
    }

    /// Something that was typed here or elsewhere, in the words of the program in this one.
    pub(crate) fn receive(
        &mut self,
        typed: &Typed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Put {
        match typed {
            Typed::Key(keystroke) => {
                if keystroke.modifiers.control && keystroke.key == "c" {
                    self.terminal
                        .update(cx, |terminal, _| terminal.stop_pasting());
                }
                let key = Key {
                    name: &keystroke.key,
                    text: keystroke.key_char.as_deref(),
                    held: held(keystroke.modifiers),
                };
                self.terminal.update(cx, |terminal, cx| {
                    if let Some(bytes) = press(&key, terminal.modes()) {
                        terminal.send(bytes, cx);
                    }
                });
            }
            Typed::Letters(letters) => {
                let bytes = letters.as_bytes().to_vec();
                self.terminal
                    .update(cx, |terminal, cx| terminal.send(bytes, cx));
            }
            Typed::Pasted(text) => self.paste_text(text, cx),
            Typed::Command(command, runs) => {
                return self.insert_alone(command, *runs, window, cx);
            }
        }
        Put::Done
    }

    /// Something comes that is no key. It must not overtake them.
    fn finish_waiting(&mut self, cx: &mut Context<Self>) {
        while self.list.read(cx).is_waiting() {
            self.list.update(cx, CompletionList::give_up);
            self.press_held(cx);
        }
    }

    /// The line of the shell may have become another one.
    fn follow_the_line(&mut self, cx: &mut Context<Self>) {
        let terminal = self.terminal.read(cx);
        let line = terminal.line();
        let is_other = self.ghost.see(line.as_ref());
        // While an input method is at work, or a paste, nobody chooses anything.
        let is_busy = self.is_together || self.unfinished.is_some() || terminal.is_pasting();
        let (has_line, is_settled) = (line.is_some(), self.ghost.is_settled());
        let line = line.filter(|_| !is_busy);
        let is_moved = self
            .list
            .update(cx, |list, cx| list.follow(line, is_settled, cx));
        if !is_other && !is_moved {
            return;
        }
        self.pausing = None;
        if has_line {
            self.begin_pause(cx);
        }
    }

    fn begin_pause(&mut self, cx: &mut Context<Self>) {
        self.pausing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, Self::after_the_pause);
        }));
    }

    fn after_the_pause(&mut self, cx: &mut Context<Self>) {
        self.pausing = None;
        // The others would not get what is chosen.
        if self.is_together {
            return;
        }
        self.ghost.settle();
        if self.unfinished.is_none() && self.terminal.read(cx).is_at_end() {
            self.list.update(cx, CompletionList::rest);
        }
        if !settings::get(cx).suggests {
            self.ghost.hide();
            return;
        }
        let (folder, remembered) = self.terminal.update(cx, |terminal, cx| {
            (terminal.folder(), terminal.remembered(cx))
        });
        let folder = folder.map(|folder| String::from_utf8_lossy(&folder).into_owned());
        let history = remembered.read(cx).history();
        if self.ghost.offer(history, folder.as_deref()) {
            cx.notify();
        }
    }

    /// The arrow to the right takes what is suggested, and with Ctrl a word of it.
    fn takes_suggestion(&mut self, key: &Key, cx: &mut Context<Self>) -> bool {
        let Held {
            control,
            alt,
            shift,
        } = key.held;
        let is_one = !alt && !shift && (key.name == "right" || key.name == "end" && !control);
        let Some(text) = is_one.then(|| self.ghost.take(control)).flatten() else {
            return false;
        };
        self.list.update(cx, |list, _| list.press());
        self.terminal
            .update(cx, |terminal, cx| terminal.type_text(&text, cx));
        true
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

    /// Why there is no program any more, and what can be done about it.
    fn render_end(&self, cx: &App) -> Option<impl IntoElement + use<>> {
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

    /// Puts a command on the line in place of what stands there, and runs it when that is wanted.
    pub(crate) fn insert(
        &mut self,
        command: &str,
        runs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_together {
            cx.emit(Handed(Typed::Command(command.to_owned(), runs)));
        } else {
            match self.insert_alone(command, runs, window, cx) {
                Put::Done => {}
                Put::Typed => window.push_notification(UNSEEN, cx),
                Put::Busy => window.push_notification(BUSY, cx),
            }
        }
    }

    fn insert_alone(
        &mut self,
        command: &str,
        runs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Put {
        self.finish_waiting(cx);
        let (is_free, knows, modes) = {
            let terminal = self.terminal.read(cx);
            let knows = terminal.knows_commands();
            (terminal.is_at_prompt(), knows, terminal.modes())
        };
        if modes.alt_screen || knows && !is_free {
            return Put::Busy;
        }
        // It may be a program that reads the line, so somebody has to look first.
        let put = if runs && !is_free {
            Put::Typed
        } else {
            Put::Done
        };
        let runs = runs && is_free;
        self.press_other(cx);
        self.terminal.update(cx, Terminal::clear_line);
        let has_lines = command.contains(['\n', '\r']);
        // The window has asked for all of them.
        if has_lines && !self.is_together && (runs || !modes.bracketed_paste) {
            self.ask_to_paste(command.to_owned(), runs, window, cx);
            return put;
        }
        self.put(command, runs, cx);
        put
    }

    fn put(&mut self, text: &str, runs: bool, cx: &mut Context<Self>) {
        self.paste_text(text, cx);
        if runs {
            self.terminal
                .update(cx, |terminal, cx| terminal.send(b"\r".to_vec(), cx));
        }
    }

    pub(crate) fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// The list at the cursor.
    pub fn completions(&self, cx: &App) -> Option<Sight> {
        self.list.read(cx).sight()
    }

    fn press_other(&mut self, cx: &mut Context<Self>) {
        self.ghost.press();
        self.list.update(cx, |list, _| list.press());
        // A key that does nothing to the line must not keep it unsure.
        self.begin_pause(cx);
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

    /// What can be done with the block under the mouse.
    fn render_buttons(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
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

    fn button_width(&self) -> Pixels {
        let height = self
            .pen
            .as_ref()
            .map_or(Pixels::ZERO, |pen| pen.cell.height);
        height * 1.4
    }

    /// Whose output it is that one has gone back in.
    fn render_above(&self, paper: Hsla, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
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

    /// Finds the block under the mouse. A program that wants the mouse has it alone.
    fn hover(&mut self, position: Point<Pixels>, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let is_here = bounds.contains(&position) && self.pressed.is_none();
        let spot = self.spot(position, cx).filter(|_| is_here);
        let hovered = spot.and_then(|spot| self.terminal.read(cx).block_at(spot.line));
        if self.hovered != hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    /// The stripes of the commands, and what became of them.
    fn draw_blocks(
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

    pub(crate) fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            return;
        };
        if self.is_together {
            cx.emit(Handed(Typed::Pasted(text)));
        } else if paste_starts_commands(&text, self.terminal.read(cx).modes()) {
            self.ask_to_paste(text, false, window, cx);
        } else {
            self.paste_text(&text, cx);
        }
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.finish_waiting(cx);
        self.press_other(cx);
        self.terminal.update(cx, |terminal, cx| {
            let bytes = paste(text, terminal.modes());
            terminal.send_pasted(bytes, cx);
        });
    }

    /// The shell would run every line at once.
    fn ask_to_paste(
        &mut self,
        text: String,
        runs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity();
        let title = match text.lines().count() {
            1 => "Paste and run 1 line?".to_owned(),
            lines if runs => format!("Run {lines} lines?"),
            lines => format!("Paste {lines} lines?"),
        };
        let shown = SharedString::from(text.clone());
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let (view, text, back) = (view.clone(), text.clone(), view.focus_handle(cx));
            dialog
                .confirm()
                .title(title.clone())
                .ok_text(if runs { "Run" } else { "Paste" })
                .child(
                    div()
                        .id("pasted")
                        .test_support()
                        .max_h(theme::PASTE_HEIGHT)
                        .overflow_y_scroll()
                        .font_family(cx.theme().mono_font_family.clone())
                        .font_features(theme::plain_letters())
                        .text_size(cx.theme().mono_font_size)
                        .child(shown.clone()),
                )
                // The dialog gives the focus back when it has faded away. Letters typed until then
                // would be lost.
                .on_cancel(move |_, window, cx| {
                    back.focus(window, cx);
                    true
                })
                .on_ok(move |_, window, cx| {
                    view.focus_handle(cx).focus(window, cx);
                    view.update(cx, |this, cx| this.put(&text, runs, cx));
                    true
                })
        });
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

    fn spot(&self, position: Point<Pixels>, cx: &App) -> Option<Spot> {
        let size = self.terminal.read(cx).size();
        Some(self.pen.as_ref()?.spot(position, size))
    }

    /// Whether the program took what the mouse did. With Shift the mouse is the user's.
    fn tell_mouse(
        &mut self,
        button: Option<Pushed>,
        act: Act,
        spot: Spot,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let modes = self.terminal.read(cx).modes();
        if modifiers.shift {
            return false;
        }
        let bytes = mouse(button, act, spot.line, spot.column, held(modifiers), modes);
        if let Some(bytes) = bytes {
            self.terminal.update(cx, |terminal, _| terminal.tell(bytes));
        }
        modes.mouse != Mouse::Off
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        self.list.update(cx, CompletionList::hide);
        let Some(spot) = self.spot(event.position, cx) else {
            return;
        };
        let button = match event.button {
            MouseButton::Left => Pushed::Left,
            MouseButton::Middle => Pushed::Middle,
            MouseButton::Right => Pushed::Right,
            MouseButton::Navigate(_) => return,
        };
        self.hold_control(event.modifiers.control, cx);
        // Also where a program wants the mouse: it would not know what to do with a link.
        let is_for_link = event.modifiers.control && button != Pushed::Middle;
        if is_for_link && self.press_link(spot, cx) {
            if button == Pushed::Right {
                self.open_link_menu(event.position, window, cx);
                // Otherwise the terminal would take the keyboard from it.
                window.prevent_default();
            } else {
                self.pressed = Some(Pressed::Opens);
            }
            return;
        }
        if self.tell_mouse(Some(button), Act::Down, spot, event.modifiers, cx) {
            self.pressed = Some(Pressed::Tells(button));
            self.told = Some(spot);
            return;
        }
        match button {
            Pushed::Left => {
                let extent = match event.click_count {
                    0 | 1 => Extent::Letters,
                    2 => Extent::Word,
                    _ => Extent::Line,
                };
                self.pressed = Some(Pressed::Selects);
                self.forget_press();
                if event.click_count < 2 && settings::get(cx).opens_links == LinkClick::Plain {
                    self.press_link(spot, cx);
                    self.told = Some(spot);
                }
                self.terminal.update(cx, |terminal, cx| {
                    terminal.look(|screen| screen.select(spot, extent), cx);
                });
            }
            Pushed::Right => self.paste(&Paste, window, cx),
            _ => {}
        }
    }

    /// Also outside of the terminal, when the button was pressed inside.
    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.hover(event.position, bounds, cx);
        let Some(spot) = self.spot(event.position, cx) else {
            return;
        };
        // It went up where the terminal could not see it.
        if event.pressed_button.is_none() {
            self.pressed = None;
        }
        self.hold_control(event.modifiers.control, cx);
        let is_free = self.pressed.is_none() && bounds.contains(&event.position);
        self.point_at(is_free.then_some(spot), cx);
        let button = match self.pressed {
            Some(Pressed::Opens) => return,
            Some(Pressed::Selects) => {
                let is_same = |told: Spot| (told.line, told.column) == (spot.line, spot.column);
                if !self.told.is_some_and(is_same) {
                    self.forget_press();
                }
                let beyond = if event.position.y < bounds.top() {
                    1
                } else if event.position.y > bounds.bottom() {
                    -1
                } else {
                    0
                };
                self.terminal.update(cx, |terminal, cx| {
                    terminal.look(
                        |screen| {
                            screen.scroll(beyond);
                            screen.select_to(spot);
                        },
                        cx,
                    );
                });
                return;
            }
            Some(Pressed::Tells(button)) => Some(button),
            None if bounds.contains(&event.position) => None,
            None => return,
        };
        let cell = Spot {
            is_right_half: false,
            ..spot
        };
        if self.told.replace(cell) != Some(cell) {
            self.tell_mouse(button, Act::Move, spot, event.modifiers, cx);
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let pressed = self.pressed.take();
        let Some(spot) = self.spot(event.position, cx) else {
            return;
        };
        if let Some(Pressed::Opens | Pressed::Selects) = pressed {
            self.open_pressed(spot, cx);
        }
        if let Some(Pressed::Tells(button)) = pressed {
            // The program has heard of the press, so it hears of the end, with or without Shift.
            let modifiers = Modifiers {
                shift: false,
                ..event.modifiers
            };
            self.tell_mouse(Some(button), Act::Up, spot, modifiers, cx);
        }
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        // Windows knows how many lines the user wants for a turn. Touchpads speak of pixels.
        self.turned += match event.delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(way) => way.y / self.row_height(cx),
        };
        let whole = self.turned.trunc();
        self.turned -= whole;
        let lines = i32::from(theme::whole(whole.abs()));
        let Some(spot) = self.spot(event.position, cx).filter(|_| lines > 0) else {
            return;
        };
        let modes = self.terminal.read(cx).modes();
        if modes.alt_screen || modes.mouse != Mouse::Off && !event.modifiers.shift {
            let button = if whole > 0. {
                Pushed::WheelUp
            } else {
                Pushed::WheelDown
            };
            for _ in 0..lines {
                self.tell_mouse(Some(button), Act::Down, spot, event.modifiers, cx);
            }
            return;
        }
        self.list.update(cx, CompletionList::hide);
        let lines = if whole > 0. { lines } else { -lines };
        self.terminal.update(cx, |terminal, cx| {
            terminal.look(|screen| screen.scroll(lines), cx)
        });
    }

    /// Fits the terminal into its place, and gets everything ready to be painted.
    fn prepare(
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
}

fn held(modifiers: Modifiers) -> Held {
    Held {
        control: modifiers.control,
        alt: modifiers.alt,
        shift: modifiers.shift,
    }
}

const PLAIN: Style = Style {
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
struct Picture {
    papers: Vec<(Bounds<Pixels>, Hsla)>,
    marks: Vec<(Bounds<Pixels>, Hsla)>,
    boxes: Vec<(Bounds<Pixels>, Hsla)>,
    texts: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<(Bounds<Pixels>, Hsla)>,
    frame: Option<(Bounds<Pixels>, Hsla)>,
    /// The letter in the cursor, or what is being typed.
    on_top: Option<(Point<Pixels>, ShapedLine)>,
}

impl Picture {
    fn paint(self, line_height: Pixels, window: &mut Window, cx: &mut App) {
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

/// Its own, or that of the settings.
fn letter_size(own: Option<u16>, cx: &App) -> Pixels {
    theme::letter_size(own.unwrap_or_else(|| settings::get(cx).letters))
}

/// Knows where the cells are and how letters look.
struct Pen {
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
    letter_size: Pixels,
    font: Font,
    scheme: Scheme,
}

impl Pen {
    fn new(bounds: Bounds<Pixels>, terminal: &Terminal, window: &Window, cx: &App) -> Self {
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

    fn fitting(&self, bounds: Bounds<Pixels>) -> Size {
        Size::new(
            theme::whole((bounds.size.width - theme::TERMINAL_EDGE * 2.) / self.cell.width),
            theme::whole((bounds.size.height - theme::TERMINAL_TOP) / self.cell.height),
        )
    }

    /// The cell at a place in the window, or the nearest one.
    fn spot(&self, position: Point<Pixels>, size: Size) -> Spot {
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

    fn unfinished(&self, text: &str, cursor: Cursor, picture: &mut Picture, window: &Window) {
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

fn letters(style: Style, scheme: Scheme) -> Hsla {
    let color = theme::ink(style.ink, style.paper == Ink::Background, scheme);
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
            if self.list.read(cx).is_waiting() {
                self.held.push_back(Kept::Letters(text.to_owned()));
            } else {
                self.type_letters(text, cx);
            }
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
