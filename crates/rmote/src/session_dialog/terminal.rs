//! The look of the terminal, what starts in it, and what it does with keys and output.

use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{ActiveTheme as _, button::Button, h_flex, input::Input, v_flex},
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::Scheme;
use rmote_terminal::Ink;

use super::{Field, Kind, SessionForm, Who};
use crate::{controls, settings, theme};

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
        let options = &self.draft.options;
        let log = self.fields.log.clone();
        let look = Self::choose(
            "look",
            [(false, "Like Settings"), (true, "Own")],
            self.has_own_look,
            |this, is_own| this.has_own_look = is_own,
            cx,
        );
        let is_ssh = self.kind == Kind::Ssh;
        v_flex()
            .child(self.render_picture(cx))
            .child(controls::setting(
                "Look",
                "Colours, font and size. The picture above shows it",
                look,
                cx,
            ))
            .when(self.has_own_look, |part| {
                part.child(self.render_look(window, cx))
            })
            .child(Self::switch(
                "highlights",
                "Colour important words",
                "OK in green, warning in amber, error in red",
                options.terminal.highlights,
                |this, is_on| this.draft.options.terminal.highlights = is_on,
                cx,
            ))
            .child(controls::setting(
                "Commands as blocks",
                "How each one ended, its history and suggestions",
                Self::choose(
                    "marks",
                    [
                        (None, "Like Settings"),
                        (Some(true), "On"),
                        (Some(false), "Off"),
                    ],
                    options.terminal.marks,
                    |this, marks| this.draft.options.terminal.marks = marks,
                    cx,
                ),
                cx,
            ))
            .when(is_ssh, |part| part.children(self.render_start(cx)))
            .child(
                v_flex()
                    .py_3()
                    .gap_1()
                    .child(
                        h_flex()
                            .items_end()
                            .gap_2()
                            .child(self.field(
                                "log",
                                "Keep a record in a file",
                                None,
                                Input::new(&self.fields.log),
                                cx,
                            ))
                            .child(Button::new("browse log").label("Browse…").on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.browse(&log, "Choose a file to write to", window, cx);
                                }),
                            )),
                    )
                    .child(Self::small(
                        "Everything the terminal shows, as plain text. Empty: no record",
                        cx,
                    )),
            )
            .child(self.render_old(cx))
    }

    /// What happens right after the sign-in.
    fn render_start(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let ssh = &self.draft.options.ssh;
        let has_command = !Self::text(&self.fields.command, cx).is_empty();
        let command = v_flex()
            .py_3()
            .gap_1()
            .child(self.field(
                "command",
                "Run a command after signing in",
                None,
                Input::new(&self.fields.command),
                cx,
            ))
            .child(Self::small("For example: cd /var/www && ls", cx));
        let mut rows = vec![command.into_any_element()];
        if has_command || ssh.stays_open {
            rows.push(Self::switch(
                "stays open",
                "Open a shell when the command ends",
                "Otherwise the connection ends with it",
                ssh.stays_open,
                |this, is_on| this.draft.options.ssh.stays_open = is_on,
                cx,
            ));
        }
        rows.push(
            controls::setting(
                "Keep my session when the connection breaks",
                "Needs tmux on the server. Programs go on until you end them",
                Self::choose(
                    "keeps",
                    [
                        (None, "Like Settings"),
                        (Some(true), "On"),
                        (Some(false), "Off"),
                    ],
                    ssh.keeps,
                    |this, keeps| this.draft.options.ssh.keeps = keeps,
                    cx,
                ),
                cx,
            )
            .into_any_element(),
        );
        rows.push(Self::switch(
            "shows files",
            "Show the files of the server",
            "In a panel beside the terminal",
            ssh.shows_files,
            |this, is_on| this.draft.options.ssh.shows_files = is_on,
            cx,
        ));
        if ssh.shows_files {
            rows.push(Self::switch(
                "follows folder",
                "Files follow the terminal",
                "They show the folder you go to, if the shell tells it",
                ssh.follows_folder,
                |this, is_on| this.draft.options.ssh.follows_folder = is_on,
                cx,
            ));
        }
        rows
    }

    fn render_look(&self, window: &Window, cx: &Context<Self>) -> Div {
        let fields = &self.fields;
        let installed = window.text_system().all_font_names();
        let is_there = |font: &&str| installed.iter().any(|one| one == font);
        let fonts = FONTS.iter().copied().filter(is_there).map(str::to_owned);
        let fonts = Self::suggest("fonts", "Fonts", fonts.collect(), &fields.font);
        let schemes = Scheme::ALL.map(|scheme| (Some(scheme), scheme.name()));
        let schemes = std::iter::once((None, "Usual")).chain(schemes);
        let size = self.field(
            "font size",
            "Size",
            Some(Field::Size),
            Input::new(&fields.size),
            cx,
        );
        v_flex()
            .py_3()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(Self::faint("Colours", cx))
                    .child(Self::choose(
                        "colours",
                        schemes,
                        self.draft.options.terminal.colors,
                        |this, scheme| this.draft.options.terminal.colors = scheme,
                        cx,
                    )),
            )
            .child(
                Self::row()
                    .child(self.field(
                        "font",
                        "Font",
                        None,
                        Input::new(&fields.font).suffix(fonts),
                        cx,
                    ))
                    .child(size.flex_none().w(theme::PORT_WIDTH)),
            )
    }

    /// Hardly anybody needs these, so they are folded away.
    fn render_old(&self, cx: &Context<Self>) -> Div {
        let (fields, terminal) = (&self.fields, &self.draft.options.terminal);
        let is_open = self.shows_old;
        let terms = TERMS.iter().copied().map(str::to_owned).collect();
        let terms = Self::suggest("kinds of terminals", "Kinds", terms, &fields.term);
        let icon = if is_open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let open = Button::new("old servers")
            .icon(icon)
            .label(if is_open { "Close" } else { "Open" })
            .on_click(cx.listener(|this, _, _, cx| {
                this.shows_old = !this.shows_old;
                cx.notify();
            }));
        v_flex()
            .child(controls::setting(
                "For old servers",
                "Terminal type, slow paste, Backspace key",
                open,
                cx,
            ))
            .when(is_open, |part| {
                part.child(
                    Self::row()
                        .pt_3()
                        .when(self.kind == Kind::Ssh, |row| {
                            row.child(self.field(
                                "term",
                                "Terminal type",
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
                .child(Self::switch(
                    "backspace",
                    "Backspace sends ^H",
                    "When it writes ^? instead of deleting",
                    terminal.backspace_is_h,
                    |this, is_on| this.draft.options.terminal.backspace_is_h = is_on,
                    cx,
                ))
            })
    }

    /// A few lines as they will look.
    fn render_picture(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let terminal = &self.draft.options.terminal;
        let usual = settings::get(cx);
        let own = self.has_own_look;
        let scheme = terminal.colors.filter(|_| own).unwrap_or(usual.scheme);
        let size = Self::text(&self.fields.size, cx).parse::<u16>().ok();
        let size = size.filter(|size| own && (6..=72).contains(size));
        let letters = theme::letter_size(size.map_or(usual.letters, Into::into));
        let font = Self::text(&self.fields.font, cx);
        let font = if own && !font.is_empty() {
            font.into()
        } else {
            cx.theme().mono_font_family.clone()
        };
        let ink = move |ink: Ink| theme::ink(ink, true, scheme);
        let word = |color: u8, text: String| {
            div()
                .flex_none()
                .text_color(ink(Ink::Palette(color)))
                .child(text)
        };
        let has_words = terminal.highlights;
        let marked = |color: u8, text: &str| {
            let color = if has_words {
                Ink::Palette(color)
            } else {
                Ink::Foreground
            };
            div()
                .flex_none()
                .text_color(ink(color))
                .child(text.to_owned())
        };
        let plain = |text: &'static str| div().flex_none().child(text);
        let line = || h_flex().h(theme::terminal_row_height(letters)).gap_2();
        let user = Self::text(&self.fields.user, cx);
        let user = if user.is_empty() || self.who != Who::User {
            "me".to_owned()
        } else {
            user
        };
        v_flex()
            .id("terminal picture")
            .test_support()
            .flex_none()
            .p_3()
            .mb_2()
            .overflow_hidden()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(theme::ink(Ink::Background, false, scheme))
            .text_color(ink(Ink::Foreground))
            .font_family(font)
            .font_features(theme::plain_letters())
            .text_size(letters)
            .child(
                line()
                    .child(word(2, format!("{user}@{}", self.name_there(cx))))
                    .child(word(4, "/var/log".to_owned()))
                    .child(plain("$ tail app.log")),
            )
            .child(
                line()
                    .child(plain("12:04"))
                    .child(marked(2, "OK"))
                    .child(plain("backup finished")),
            )
            .child(
                line()
                    .child(plain("12:05"))
                    .child(marked(3, "warning"))
                    .child(plain("disk is 81% full")),
            )
            .child(
                line()
                    .child(plain("12:06"))
                    .child(marked(1, "error"))
                    .child(plain("no answer from cache")),
            )
    }
}
