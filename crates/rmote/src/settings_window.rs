//! The settings of RMote. What is chosen here is seen at once behind the dialog.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _,
        button::Button,
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
        v_flex,
    },
    div, fill,
    prelude::FluentBuilder as _,
};
use rmote_core::{Policy, Scheme};
use rmote_terminal::Ink;

use crate::{
    controls::{self, Segment},
    keeper::Keeper,
    motion::{Entrance, Motion, Slider},
    session_dialog::FONTS,
    settings::{self, Choices, Cursor, Held},
    theme::{self, Accent, TextSize, Tone},
    workspace::Workspace,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    General,
    Appearance,
    Terminal,
    Passwords,
}

impl Section {
    const ALL: [Self; 4] = [
        Self::General,
        Self::Appearance,
        Self::Terminal,
        Self::Passwords,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::Passwords => "Passwords",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings2,
            Self::Appearance => IconName::Palette,
            Self::Terminal => IconName::SquareTerminal,
            Self::Passwords => IconName::KeyRound,
        }
    }
}

struct SettingsView {
    section: Section,
    slider: Slider,
    entrance: Entrance<Section>,
    /// Those that are installed here.
    fonts: Vec<SharedString>,
    keeper: Entity<Keeper>,
    workspace: WeakEntity<Workspace>,
    _subscriptions: [Subscription; 2],
}

pub fn open(
    keeper: Entity<Keeper>,
    workspace: WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| SettingsView::new(keeper, workspace, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Settings")
            .w(theme::SETTINGS_WIDTH)
            .child(view.clone())
    });
}

/// One of several, for a setting.
fn choice(
    label: impl Into<SharedString>,
    is_chosen: bool,
    set: impl Fn(&mut Choices) + Copy + Send + 'static,
) -> Segment {
    Segment::new(label, is_chosen, move |_, cx| settings::change(cx, set))
}

/// A line of the page: what it is about on the left, the control on the right.
fn setting(
    title: &'static str,
    hint: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme();
    let hint: SharedString = hint.into();
    h_flex()
        .flex_none()
        .min_h(theme::SETTING_HEIGHT)
        .py_1p5()
        .gap_4()
        .border_b_1()
        .border_color(colors.border)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().font_medium().child(title))
                .when(!hint.is_empty(), |text| {
                    text.child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(hint),
                    )
                }),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

fn toggle(
    title: &'static str,
    hint: &'static str,
    value: bool,
    set: fn(&mut Choices, bool),
    cx: &App,
) -> AnyElement {
    let switch = Switch::new(title)
        .accessibility_label(title)
        .checked(value)
        .on_click(move |is_on, _, cx| {
            let is_on = *is_on;
            settings::change(cx, move |choices| set(choices, is_on));
        });
    setting(title, hint, switch, cx)
}

impl SettingsView {
    fn new(
        keeper: Entity<Keeper>,
        workspace: WeakEntity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Self {
        let installed = cx.text_system().all_font_names();
        let is_there = |font: &&str| installed.iter().any(|one| one == font);
        // The first one comes with RMote.
        let fonts = FONTS.into_iter().skip(1).filter(is_there);
        Self {
            section: Section::Appearance,
            slider: Slider::default(),
            entrance: Entrance::default(),
            fonts: fonts.map(SharedString::from).collect(),
            _subscriptions: [
                cx.observe_global::<Held>(|_, cx| cx.notify()),
                cx.observe(&keeper, |_, _, cx| cx.notify()),
            ],
            keeper,
            workspace,
        }
    }

    fn render_nav(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let back = cx.theme().list_active;
        v_flex()
            .flex_none()
            .w(theme::SETTINGS_NAV)
            .gap_0p5()
            .relative()
            .child(self.slider.mark(move |bounds, window| {
                window.paint_quad(fill(bounds, back).corner_radii(theme::CHIP_RADIUS));
            }))
            .children(Section::ALL.map(|section| {
                let is_shown = self.section == section;
                let colors = cx.theme();
                h_flex()
                    .id(section.name())
                    .test_support()
                    .relative()
                    .h(theme::CONTROL_HEIGHT)
                    .px_2p5()
                    .gap_2()
                    .cursor_pointer()
                    .rounded(theme::CHIP_RADIUS)
                    .text_color(if is_shown {
                        colors.foreground
                    } else {
                        colors.muted_foreground
                    })
                    .hover(|row| row.text_color(colors.foreground))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.section = section;
                        cx.notify();
                    }))
                    .when(is_shown, |row| row.child(self.slider.target()))
                    .child(Icon::new(section.icon()))
                    .child(section.name())
            }))
    }

    fn general(choices: &Choices, cx: &App) -> Vec<AnyElement> {
        vec![
            toggle(
                "Return tabs on start",
                "Begin with the tabs that were open the last time. Servers wait for a click",
                choices.reopens,
                |choices, is_on| choices.reopens = is_on,
                cx,
            ),
            toggle(
                "Ask before closing a tab that works",
                "Programs that run on the server end with their tab",
                choices.asks_before_closing,
                |choices, is_on| choices.asks_before_closing = is_on,
                cx,
            ),
        ]
    }

    fn appearance(choices: &Choices, cx: &App) -> Vec<AnyElement> {
        let colors = cx.theme();
        let accents = Accent::ALL.map(|accent| {
            let edge = if choices.accent == accent {
                colors.foreground
            } else {
                colors.transparent
            };
            div()
                .id(SharedString::from(format!("accent {accent:?}")))
                .test_support()
                .p_1()
                .rounded_full()
                .border_1()
                .border_color(edge)
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(format!("{accent:?}"))
                        .build(window, cx)
                })
                .on_click(move |_, _, cx| {
                    settings::change(cx, move |choices| choices.accent = accent);
                })
                .child(div().size_4().rounded_full().bg(accent.color()))
        });
        let tones = Tone::ALL.map(|tone| {
            choice(format!("{tone:?}"), choices.tone == tone, move |choices| {
                choices.tone = tone;
            })
        });
        let texts = TextSize::ALL.map(|text| {
            choice(format!("{text:?}"), choices.text == text, move |choices| {
                choices.text = text;
            })
        });
        let rows = [("Comfortable", false), ("Compact", true)].map(|(label, is_compact)| {
            let is_chosen = choices.is_compact == is_compact;
            choice(label, is_chosen, move |choices| {
                choices.is_compact = is_compact;
            })
        });
        let motions = Motion::ALL.map(|level| {
            let is_chosen = choices.animations == level;
            choice(format!("{level:?}"), is_chosen, move |choices| {
                choices.animations = level;
            })
        });
        let reset = Button::new("reset look")
            .label("Reset")
            .disabled(!choices.has_own_look())
            .on_click(|_, _, cx| settings::change(cx, Choices::reset_look));
        vec![
            setting(
                "Accent",
                "Marks, links and the main button",
                h_flex().gap_1().children(accents),
                cx,
            ),
            setting("Background", "", controls::segments("tone", tones), cx),
            setting("Text size", "", controls::segments("text size", texts), cx),
            setting(
                "Rows",
                "Of servers, files and passwords",
                controls::segments("rows", rows),
                cx,
            ),
            setting(
                "Animations",
                choices.animations.about(),
                controls::segments("animations", motions),
                cx,
            ),
            setting("Reset appearance", "Everything on this page", reset, cx),
        ]
    }

    fn terminal(&self, choices: &Choices, cx: &App) -> Vec<AnyElement> {
        let fonts = self.fonts.clone();
        let font = choices.font.clone();
        let font = font.map_or_else(|| SharedString::from("Geist Mono"), Into::into);
        let font = Button::new("terminal font")
            .label(font)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let own = std::iter::once((SharedString::from("Geist Mono"), None));
                let others = fonts
                    .iter()
                    .map(|font| (font.clone(), Some(font.to_string())));
                own.chain(others)
                    .fold(menu.scrollable(true), |menu, (name, font)| {
                        menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
                            let font = font.clone();
                            settings::change(cx, move |choices| choices.font.clone_from(&font));
                        }))
                    })
            });
        let letters = choices.letters;
        let step = |id: &'static str, icon: IconName, to: Option<u16>| {
            let to = to.filter(|size| theme::LETTERS.contains(size));
            controls::icon(id)
                .icon(icon)
                .disabled(to.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(size) = to {
                        settings::change(cx, move |choices| choices.letters = size);
                    }
                })
        };
        let size = h_flex()
            .gap_1()
            .child(step(
                "smaller letters",
                IconName::Minus,
                letters.checked_sub(1),
            ))
            .child(
                div()
                    .id("letters")
                    .test_support()
                    .w(theme::NUMBER_WIDTH)
                    .text_center()
                    .child(format!("{letters} px")),
            )
            .child(step(
                "larger letters",
                IconName::Plus,
                letters.checked_add(1),
            ));
        let schemes = Scheme::ALL.map(|scheme| {
            choice(scheme.name(), choices.scheme == scheme, move |choices| {
                choices.scheme = scheme;
            })
        });
        let cursors = Cursor::ALL.map(|cursor| {
            let is_chosen = choices.cursor == cursor;
            choice(format!("{cursor:?}"), is_chosen, move |choices| {
                choices.cursor = cursor;
            })
        });
        vec![
            render_sample(choices, cx),
            setting("Font", "", font, cx),
            setting("Size of letters", "", size, cx),
            setting("Colours", "", controls::segments("scheme", schemes), cx),
            setting(
                "Cursor",
                "Until a program chooses its own",
                controls::segments("cursor", cursors),
                cx,
            ),
            note(
                "A server with a look of its own keeps it: see its Terminal page.",
                cx,
            ),
        ]
    }

    fn passwords(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let rules = self.keeper.read(cx).rules();
        let policies = [
            (Policy::Ask, "Ask"),
            (Policy::Always, "Always"),
            (Policy::Never, "Never"),
        ];
        let policies = policies.map(|(policy, label)| {
            let keeper = self.keeper.clone();
            Segment::new(label, rules.policy == policy, move |_, cx| {
                keeper.update(cx, |keeper, cx| {
                    let act = move |rules: &mut rmote_core::Passwords| rules.policy = policy;
                    keeper.work(move |vault| vault.change(act), cx).detach();
                });
            })
        });
        let keeper = self.keeper.clone();
        let phrases = Switch::new("saves passphrases")
            .accessibility_label("Save passphrases of SSH keys")
            .checked(rules.saves_passphrases)
            .on_click(move |is_on, _, cx| {
                let is_on = *is_on;
                keeper.update(cx, |keeper, cx| {
                    let act =
                        move |rules: &mut rmote_core::Passwords| rules.saves_passphrases = is_on;
                    keeper.work(move |vault| vault.change(act), cx).detach();
                });
            });
        let count = rules.entries().len();
        let workspace = self.workspace.clone();
        let all = Button::new("open passwords")
            .label("Open…")
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                let _ = workspace.update(cx, |this, cx| this.show_passwords(window, cx));
            });
        vec![
            setting(
                "Save passwords",
                "After a sign-in that worked",
                controls::segments("save passwords", policies),
                cx,
            ),
            setting("Save passphrases of SSH keys", "", phrases, cx),
            setting(
                "Passwords and credentials",
                match count {
                    0 => "Nothing is saved yet".to_owned(),
                    1 => "1 is saved".to_owned(),
                    count => format!("{count} are saved"),
                },
                all,
                cx,
            ),
        ]
    }
}

fn note(text: &'static str, cx: &App) -> AnyElement {
    div()
        .pt_3()
        .text_size(theme::SMALL_TEXT)
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

/// A few lines as a server would write them.
fn render_sample(choices: &Choices, cx: &App) -> AnyElement {
    let ink = |ink: Ink| theme::ink(ink, true, choices.scheme);
    let word = |ix: u8, text: &'static str| {
        div()
            .flex_none()
            .text_color(ink(Ink::Palette(ix)))
            .child(text)
    };
    let plain = |text: &'static str| div().flex_none().child(text);
    let letters = theme::letter_size(choices.letters);
    let height = theme::terminal_row_height(letters);
    let line = || h_flex().h(height).gap_2();
    let cursor = div().bg(ink(Ink::Foreground));
    let cursor = match choices.cursor {
        Cursor::Block => cursor.h(letters).w(letters * 0.6),
        Cursor::Line => cursor.h(letters).w(theme::TERMINAL_CURSOR),
        Cursor::Underline => cursor
            .self_end()
            .mb_1()
            .h(theme::TERMINAL_CURSOR)
            .w(letters * 0.6),
    };
    v_flex()
        .id("sample")
        .test_support()
        .flex_none()
        .p_3()
        .mb_2()
        .overflow_hidden()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(cx.theme().border)
        .bg(theme::ink(Ink::Background, false, choices.scheme))
        .text_color(ink(Ink::Foreground))
        .font_family(cx.theme().mono_font_family.clone())
        .font_features(theme::plain_letters())
        .text_size(letters)
        .child(
            line()
                .child(word(2, "me@web-01"))
                .child(word(4, "/var/log"))
                .child(plain("$ ls")),
        )
        .child(
            line()
                .child(word(4, "nginx"))
                .child(word(6, "current"))
                .child(word(1, "old.tar.gz"))
                .child(plain("syslog")),
        )
        .child(
            line()
                .child(word(3, "warning:"))
                .child(plain("1 update can be installed")),
        )
        .child(
            line()
                .child(word(2, "me@web-01"))
                .child(word(4, "/var/log"))
                .child(plain("$"))
                .child(cursor),
        )
        .into_any_element()
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.section, window, cx);
        let choices = settings::get(cx).clone();
        let page = match self.section {
            Section::General => Self::general(&choices, cx),
            Section::Appearance => Self::appearance(&choices, cx),
            Section::Terminal => self.terminal(&choices, cx),
            Section::Passwords => self.passwords(cx),
        };
        h_flex()
            .id("settings")
            .test_support()
            .h(theme::SETTINGS_HEIGHT)
            .items_start()
            .gap_5()
            .text_sm()
            .child(self.render_nav(cx))
            .child(
                v_flex()
                    .id("settings page")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(self.entrance.page(v_flex().children(page))),
            )
    }
}
