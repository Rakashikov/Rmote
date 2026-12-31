//! What is typed and pasted, and where it goes.

use super::*;

pub(super) const UNSEEN: &str =
    "Press Enter to run it: RMote does not see commands begin and end here";

pub(super) const BUSY: &str = "A program runs here. Try again when it has ended";

/// What has become of a command that was put on the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Put {
    Done,
    /// It should have run, but was only typed.
    Typed,
    /// A program runs there, and got nothing.
    Busy,
}

pub(super) enum Kept {
    Key(Keystroke),
    Letters(String),
}

/// Windows counts letters this way.
pub(super) fn utf16(text: &str) -> usize {
    text.encode_utf16().count()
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

impl TerminalView {
    pub(super) fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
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
    pub(super) fn press_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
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

    pub(super) fn type_letters(&mut self, text: &str, cx: &mut Context<Self>) {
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
    pub(super) fn press_held(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn finish_waiting(&mut self, cx: &mut Context<Self>) {
        while self.list.read(cx).is_waiting() {
            self.list.update(cx, CompletionList::give_up);
            self.press_held(cx);
        }
    }

    /// The line of the shell may have become another one.
    pub(super) fn follow_the_line(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn begin_pause(&mut self, cx: &mut Context<Self>) {
        self.pausing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, Self::after_the_pause);
        }));
    }

    pub(super) fn after_the_pause(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn takes_suggestion(&mut self, key: &Key, cx: &mut Context<Self>) -> bool {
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

    pub(super) fn insert_alone(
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

    pub(super) fn put(&mut self, text: &str, runs: bool, cx: &mut Context<Self>) {
        self.paste_text(text, cx);
        if runs {
            self.terminal
                .update(cx, |terminal, cx| terminal.send(b"\r".to_vec(), cx));
        }
    }

    pub(super) fn press_other(&mut self, cx: &mut Context<Self>) {
        self.ghost.press();
        self.list.update(cx, |list, _| list.press());
        // A key that does nothing to the line must not keep it unsure.
        self.begin_pause(cx);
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

    pub(super) fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.finish_waiting(cx);
        self.press_other(cx);
        self.terminal.update(cx, |terminal, cx| {
            let bytes = paste(text, terminal.modes());
            terminal.send_pasted(bytes, cx);
        });
    }

    /// The shell would run every line at once.
    pub(super) fn ask_to_paste(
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
}
