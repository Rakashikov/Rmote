//! The look of the terminal, and what it does with keys and output.

use gpui_kit::{
    Context, Div, ParentElement as _, Styled as _, Window,
    component::{button::Button, h_flex, input::Input, v_flex},
    prelude::FluentBuilder as _,
};
use rmote_core::Scheme;

use super::{Field, Kind, SessionForm};
use crate::theme;

/// With letters of one width. Those that are not installed are not shown.
pub(crate) const FONTS: [&str; 12] = [
    "Geist Mono",
    "Cascadia Code",
    "Cascadia Mono",
    "Consolas",
    "Courier New",
    "DejaVu Sans Mono",
    "Fira Code",
    "Hack",
    "IBM Plex Mono",
    "JetBrains Mono",
    "Lucida Console",
    "Source Code Pro",
];

const TERMS: [&str; 7] = [
    "xterm-256color",
    "xterm",
    "linux",
    "screen-256color",
    "tmux-256color",
    "vt220",
    "vt100",
];

impl SessionForm {
    pub(super) fn render_terminal(&self, window: &Window, cx: &Context<Self>) -> Div {
        let (fields, terminal) = (&self.fields, &self.draft.options.terminal);
        let installed = window.text_system().all_font_names();
        let is_there = |font: &&str| installed.iter().any(|one| one == font);
        let fonts = FONTS.iter().copied().filter(is_there).map(str::to_owned);
        let fonts = Self::suggest("fonts", "Fonts", fonts.collect(), &fields.font);
        let terms = TERMS.iter().copied().map(str::to_owned).collect();
        let terms = Self::suggest("kinds of terminals", "Kinds", terms, &fields.term);
        let schemes = Scheme::ALL.map(|scheme| (Some(scheme), scheme.name()));
        let schemes = std::iter::once((None, "As in settings")).chain(schemes);
        let colors = |this: &mut Self, scheme| this.draft.options.terminal.colors = scheme;
        let backspace = |this: &mut Self, is_on| this.draft.options.terminal.backspace_is_h = is_on;
        let words = |this: &mut Self, is_on| this.draft.options.terminal.highlights = is_on;
        let log = fields.log.clone();
        let narrow = |field: Div| field.flex_none().w(theme::PORT_WIDTH);
        v_flex()
            .gap_3()
            .child(
                Self::row()
                    .child(self.field(
                        "font",
                        "Font",
                        None,
                        Input::new(&fields.font).suffix(fonts),
                        cx,
                    ))
                    .child(narrow(self.field(
                        "font size",
                        "Size",
                        Some(Field::Size),
                        Input::new(&fields.size),
                        cx,
                    ))),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(Self::faint("Colours", cx))
                    .child(Self::choose(
                        "colours",
                        schemes,
                        terminal.colors,
                        colors,
                        cx,
                    )),
            )
            .child(
                Self::row()
                    .when(self.kind == Kind::Ssh, |row| {
                        row.child(self.field(
                            "term",
                            "Kind of terminal",
                            None,
                            Input::new(&fields.term).suffix(terms),
                            cx,
                        ))
                    })
                    .child(self.field(
                        "paste delay",
                        "Milliseconds between pasted lines",
                        Some(Field::Delay),
                        Input::new(&fields.delay),
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .items_end()
                    .gap_2()
                    .child(self.field(
                        "log",
                        "Write everything into this file",
                        None,
                        Input::new(&fields.log),
                        cx,
                    ))
                    .child(
                        Button::new("browse log")
                            .label("Browse…")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.browse(&log, "Choose a file to write to", window, cx);
                            })),
                    ),
            )
            .child(Self::tick(
                "highlights",
                "Colour words such as OK, warning and error",
                terminal.highlights,
                words,
                cx,
            ))
            .child(Self::tick(
                "backspace",
                "Backspace sends ^H",
                terminal.backspace_is_h,
                backspace,
                cx,
            ))
    }
}
