//! Looks for text in a terminal. It lies on top of the text and moves nothing.

use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, TestSupportExt as _,
    Window,
    assets::IconName,
    component::{
        ActiveTheme as _, h_flex,
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_terminal::Way;

use crate::{
    actions::{CloseFind, FIND},
    controls,
    terminal::Terminal,
    theme,
};

/// The bar is no longer needed.
pub struct Closed;

pub struct FindBar {
    terminal: Entity<Terminal>,
    input: Entity<InputState>,
    /// What was looked for last.
    text: SharedString,
    is_missing: bool,
    _subscription: Subscription,
}

impl EventEmitter<Closed> for FindBar {}

impl FindBar {
    pub fn new(terminal: Entity<Terminal>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let subscription = cx.subscribe(&input, |this, _, event, cx| match event {
            // Enter says so, too, without a change.
            InputEvent::Change if this.input.read(cx).value() != this.text => {
                // Another text starts at the end again.
                this.terminal.update(cx, |terminal, cx| {
                    terminal.look(rmote_terminal::Screen::clear_selection, cx);
                });
                this.find(Way::Older, cx);
            }
            InputEvent::PressEnter { shift: true, .. } => this.find(Way::Newer, cx),
            InputEvent::PressEnter { .. } => this.find(Way::Older, cx),
            _ => {}
        });
        Self {
            terminal,
            input,
            text: SharedString::default(),
            is_missing: false,
            _subscription: subscription,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn find(&mut self, way: Way, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        let is_found = self.terminal.update(cx, |terminal, cx| {
            terminal.look(|screen| screen.find(&text, way), cx)
        });
        self.is_missing = !is_found && !text.is_empty();
        self.text = text;
        cx.notify();
    }
}

impl Render for FindBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        h_flex()
            .key_context(FIND)
            .on_action(cx.listener(|_, _: &CloseFind, _, cx| cx.emit(Closed)))
            .occlude()
            .absolute()
            .top(theme::FIND_EDGE)
            .right(theme::TERMINAL_EDGE)
            .w(theme::FIND_WIDTH)
            .p_1()
            .gap_1()
            .bg(colors.popover)
            .border_1()
            .border_color(colors.input)
            .rounded(colors.radius)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.input).appearance(false)),
            )
            .when(self.is_missing, |bar| {
                bar.child(
                    div()
                        .id("nothing-found")
                        .test_support()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.danger)
                        .child("Nothing found"),
                )
            })
            .child(
                controls::icon("older")
                    .icon(IconName::ChevronUp)
                    .tooltip("Older (Enter)")
                    .on_click(cx.listener(|this, _, _, cx| this.find(Way::Older, cx))),
            )
            .child(
                controls::icon("newer")
                    .icon(IconName::ChevronDown)
                    .tooltip("Newer (Shift+Enter)")
                    .on_click(cx.listener(|this, _, _, cx| this.find(Way::Newer, cx))),
            )
            .child(
                controls::icon("close-find")
                    .icon(IconName::X)
                    .tooltip("Close (Esc)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
            )
    }
}
