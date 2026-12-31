//! The mouse in the terminal.

use super::*;

/// What the mouse is doing while a button is down.
#[derive(Clone, Copy)]
pub(super) enum Pressed {
    Selects,
    Opens,
    Tells(Pushed),
}

pub(super) fn held(modifiers: Modifiers) -> Held {
    Held {
        control: modifiers.control,
        alt: modifiers.alt,
        shift: modifiers.shift,
    }
}

impl TerminalView {
    /// Finds the block under the mouse. A program that wants the mouse has it alone.
    pub(super) fn hover(
        &mut self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let is_here = bounds.contains(&position) && self.pressed.is_none();
        let spot = self.spot(position, cx).filter(|_| is_here);
        let hovered = spot.and_then(|spot| self.terminal.read(cx).block_at(spot.line));
        if self.hovered != hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    pub(super) fn spot(&self, position: Point<Pixels>, cx: &App) -> Option<Spot> {
        let size = self.terminal.read(cx).size();
        Some(self.pen.as_ref()?.spot(position, size))
    }

    /// Whether the program took what the mouse did. With Shift the mouse is the user's.
    pub(super) fn tell_mouse(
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

    pub(super) fn on_mouse_down(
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
    pub(super) fn on_mouse_move(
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

    pub(super) fn on_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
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

    pub(super) fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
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
}
