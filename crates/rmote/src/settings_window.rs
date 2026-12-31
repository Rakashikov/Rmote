//! The settings of RMote. What is chosen here is seen at once behind the dialog.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariant},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Policy, Scheme};
use rmote_terminal::Ink;

use crate::{
    controls::{self, Segment},
    keeper::Keeper,
    local_files::Load,
    motion::{Entrance, Motion, Slider},
    popup,
    remembering::{self, Count},
    session_dialog::FONTS,
    settings::{self, Choices, Completes, Cursor, Held, LinkClick, Part},
    theme::{self, Accent, TextSize, Tone},
    workspace::Workspace,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    General,
    Appearance,
    Terminal,
    Statistics,
    Passwords,
}

impl Section {
    const ALL: [Self; 5] = [
        Self::General,
        Self::Appearance,
        Self::Terminal,
        Self::Statistics,
        Self::Passwords,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::Statistics => "Statistics",
            Self::Passwords => "Passwords",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings2,
            Self::Appearance => IconName::Palette,
            Self::Terminal => IconName::SquareTerminal,
            Self::Statistics => IconName::Activity,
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
    /// `None` until the files were looked at.
    count: Option<Count>,
    counting: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

pub(crate) fn open(
    section: Section,
    keeper: Entity<Keeper>,
    workspace: WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| SettingsView::new(section, keeper, workspace, cx));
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
    controls::setting(title, hint, switch, cx)
}

impl SettingsView {
    fn new(
        section: Section,
        keeper: Entity<Keeper>,
        workspace: WeakEntity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Self {
        let installed = cx.text_system().all_font_names();
        let is_there = |font: &&str| installed.iter().any(|one| one == font);
        // The first one comes with RMote.
        let fonts = FONTS.into_iter().skip(1).filter(is_there);
        let mut this = Self {
            count: None,
            counting: None,
            section,
            slider: Slider::default(),
            entrance: Entrance::default(),
            fonts: fonts.map(SharedString::from).collect(),
            _subscriptions: [
                cx.observe_global::<Held>(|_, cx| cx.notify()),
                cx.observe(&keeper, |_, _, cx| cx.notify()),
            ],
            keeper,
            workspace,
        };
        this.count(cx);
        this
    }

    fn render_nav(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let sections = Section::ALL.map(|section| {
            let view = view.clone();
            controls::Page {
                id: section.name().into(),
                icon: section.icon(),
                label: section.name(),
                is_shown: self.section == section,
                is_marked: false,
                note: None,
                pick: Box::new(move |cx| {
                    view.update(cx, |this, cx| {
                        this.section = section;
                        cx.notify();
                    });
                }),
            }
        });
        controls::pages(&self.slider, sections, cx)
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
            controls::setting(
                "Accent",
                "Marks, links and the main button",
                h_flex().gap_1().children(accents),
                cx,
            ),
            controls::setting("Background", "", controls::segments("tone", tones), cx),
            toggle(
                "Background glow",
                "Soft light of the accent behind the panels",
                choices.has_glow,
                |choices, is_on| choices.has_glow = is_on,
                cx,
            ),
            toggle(
                "Background dots",
                "",
                choices.has_grid,
                |choices, is_on| choices.has_grid = is_on,
                cx,
            ),
            controls::setting("Text size", "", controls::segments("text size", texts), cx),
            controls::setting(
                "Rows",
                "Of servers, files and passwords",
                controls::segments("rows", rows),
                cx,
            ),
            controls::setting(
                "Animations",
                choices.animations.about(),
                controls::segments("animations", motions),
                cx,
            ),
            controls::setting("Reset appearance", "Everything on this page", reset, cx),
        ]
    }

    fn count(&mut self, cx: &mut Context<Self>) {
        let count = remembering::count(cx);
        self.counting = Some(cx.spawn(async move |this, cx| {
            let count = count.await;
            let _ = this.update(cx, |this, cx| {
                this.count = Some(count);
                cx.notify();
            });
        }));
    }

    fn told(&self) -> String {
        let place = "On this computer, up to 5,000 for each server, as plain text";
        match self.count.map(told) {
            Some(now) => format!("{place}. Now: {now}"),
            None => place.to_owned(),
        }
    }

    fn terminal(&self, choices: &Choices, cx: &Context<Self>) -> Vec<AnyElement> {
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
        let completes = [
            (Completes::AfterPause, "After a pause"),
            (Completes::OnTab, "With Tab"),
            (Completes::Never, "Never"),
        ];
        let completes = completes.map(|(when, label)| {
            choice(label, choices.completes == when, move |choices| {
                choices.completes = when;
            })
        });
        let clicks = [
            (LinkClick::Control, "Ctrl+Click"),
            (LinkClick::Plain, "Click"),
        ];
        let clicks = clicks.map(|(click, label)| {
            choice(label, choices.opens_links == click, move |choices| {
                choices.opens_links = click;
            })
        });
        let tells = [(Some(10), "10 s"), (Some(60), "1 min"), (None, "Never")];
        let tells = tells.map(|(after, label)| {
            choice(label, choices.tells_after == after, move |choices| {
                choices.tells_after = after;
            })
        });
        let count = self.count.unwrap_or_default();
        let clear = Button::new("clear history")
            .label("Clear…")
            .disabled(count.commands == 0)
            .on_click(cx.listener(move |_, _, window, cx| ask_to_clear(count, window, cx)));
        let remembers = Switch::new("remembers")
            .accessibility_label("Remember commands")
            .checked(choices.remembers)
            .on_click(|is_on, _, cx| {
                let is_on = *is_on;
                settings::change(cx, move |choices| choices.remembers = is_on);
            });
        let remembers = h_flex().gap_3().child(clear).child(remembers);
        vec![
            render_sample(choices, cx),
            controls::setting("Font", "", font, cx),
            controls::setting("Size of letters", "", size, cx),
            controls::setting("Colours", "", controls::segments("scheme", schemes), cx),
            controls::setting(
                "Cursor",
                "Until a program chooses its own",
                controls::segments("cursor", cursors),
                cx,
            ),
            heading("Commands", cx),
            toggle(
                "Mark commands",
                "Where each began, how long it took and how it ended. Nothing is written on the server",
                choices.marks,
                |choices, is_on| choices.marks = is_on,
                cx,
            ),
            toggle(
                "Suggest commands",
                "Grey words after the cursor. The right arrow takes them",
                choices.suggests,
                |choices, is_on| choices.suggests = is_on,
                cx,
            ),
            controls::setting(
                "Offer the next word",
                "A list at the cursor: actions, services, branches, files",
                controls::segments("completes", completes),
                cx,
            ),
            toggle(
                "Keep my session when the connection breaks",
                "Needs tmux on the server. Programs go on until you end them",
                choices.keeps,
                |choices, is_on| choices.keeps = is_on,
                cx,
            ),
            controls::setting(
                "Open links and paths",
                "So that a usual click stays with the program",
                controls::segments("opens links", clicks),
                cx,
            ),
            controls::setting("Remember commands", self.told(), remembers, cx),
            controls::setting(
                "Tell me when a long command ends",
                "If its tab is out of sight, and it took this long",
                controls::segments("tells after", tells),
                cx,
            ),
            heading("Servers", cx),
            toggle(
                "Greet on a server",
                "How it is, who works there, and what needs attention",
                choices.greets,
                |choices, is_on| choices.greets = is_on,
                cx,
            ),
            note(
                "A server with a look of its own keeps it: see its Terminal page.",
                cx,
            ),
        ]
    }

    fn statistics(choices: &Choices, cx: &App) -> Vec<AnyElement> {
        let paces = [2, 5, 10].map(|every| {
            let label = format!("{every} s");
            choice(label, choices.looks_every == every, move |choices| {
                choices.looks_every = every;
            })
        });
        vec![
            toggle(
                "Show how the server works",
                "A line below its terminal. RMote only reads, and leaves nothing on the server",
                choices.shows_statistics,
                |choices, is_on| choices.shows_statistics = is_on,
                cx,
            ),
            bar_parts(choices, cx),
            controls::setting(
                "Look every",
                "The window of the statistics has a choice of its own, at its top",
                controls::segments("looks every", paces),
                cx,
            ),
            note(
                "When neither the line nor the window is in sight, RMote asks nothing.",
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
            controls::setting(
                "Save passwords",
                "After a sign-in that worked",
                controls::segments("save passwords", policies),
                cx,
            ),
            controls::setting("Save passphrases of SSH keys", "", phrases, cx),
            controls::setting(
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

fn told(count: Count) -> String {
    let commands = match count.commands {
        0 => return "none".to_owned(),
        1 => "1 command".to_owned(),
        many => format!("{many} commands"),
    };
    match count.places {
        1 => format!("{commands} of 1 server"),
        many => format!("{commands} of {many} servers"),
    }
}

fn ask_to_clear(count: Count, window: &mut Window, cx: &mut Context<SettingsView>) {
    let view = cx.entity();
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let view = view.clone();
        let goes = [told(count).into(), "What is suggested from them".into()];
        let stays = [
            "Servers, passwords and settings".into(),
            "The history on the servers themselves".into(),
        ];
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title("Forget all commands?")
            .ok_text("Forget")
            .ok_variant(ButtonVariant::Danger)
            .cancel_text("Cancel")
            .child(popup::fate(&goes, &stays, cx))
            .on_ok(move |_, _, cx| {
                let cleared = remembering::clear(cx);
                let view = view.clone();
                cx.spawn(async move |cx| {
                    cleared.await;
                    view.update(cx, SettingsView::count);
                })
                .detach();
                true
            })
    });
}

/// A part of the bar under the mouse, on its way to another place.
#[derive(Clone)]
struct Carried(Part);

/// What the bar shows: its order, how each part looks, and which are left out.
fn bar_parts(choices: &Choices, cx: &App) -> AnyElement {
    let colors = cx.theme();
    let parts = choices.bar_parts();
    let last = parts.len().saturating_sub(1);
    let neighbours: Vec<Part> = parts.iter().map(|one| one.part).collect();
    let rows = parts.into_iter().enumerate().map(|(ix, one)| {
        let (part, name) = (one.part, one.part.name());
        let step = |id: &'static str, icon: IconName, to: Option<Part>, hint: &'static str| {
            controls::icon(SharedString::from(format!("{id} {name}")))
                .size(theme::SEGMENT_HEIGHT)
                .icon(icon)
                .tooltip(hint)
                .disabled(to.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(to) = to {
                        settings::change(cx, move |choices| choices.move_part(part, to));
                    }
                })
        };
        let above = ix.checked_sub(1).and_then(|ix| neighbours.get(ix)).copied();
        let below = neighbours.get(ix + 1).copied().filter(|_| ix < last);
        let kinds = part.kinds().iter().map(|kind| {
            let kind = *kind;
            choice(kind.name(), one.kind == kind, move |choices| {
                choices.change_part(part, |shown| shown.kind = kind);
            })
        });
        h_flex()
            .id(SharedString::from(format!("part {name}")))
            .test_support()
            .h(theme::PART_HEIGHT)
            .px_1()
            .gap_2()
            .rounded(theme::CHIP_RADIUS)
            .hover(|row| row.bg(colors.list_hover))
            .on_drag(Carried(part), move |_, _, _, cx| {
                cx.new(|_| Load(name.into()))
            })
            .drag_over::<Carried>(|row, _, _, cx| row.bg(cx.theme().list_active))
            .on_drop(move |carried: &Carried, _, cx| {
                let carried = carried.0;
                settings::change(cx, move |choices| choices.move_part(carried, part));
            })
            .child(
                Icon::new(IconName::GripVertical)
                    .flex_none()
                    .cursor_grab()
                    .text_color(colors.muted_foreground),
            )
            .child(div().flex_1().min_w_0().child(name))
            .when(part.kinds().len() > 1, |row| {
                row.child(controls::segments(
                    kinds_of(part),
                    kinds.collect::<Vec<_>>(),
                ))
            })
            .child(step("up", IconName::ArrowUp, above, "Further to the left"))
            .child(step(
                "down",
                IconName::ArrowDown,
                below,
                "Further to the right",
            ))
            .child(
                Switch::new(SharedString::from(format!("show {name}")))
                    .accessibility_label(name)
                    .checked(one.is_shown)
                    .on_click(move |is_on, _, cx| {
                        let is_on = *is_on;
                        settings::change(cx, move |choices| {
                            choices.change_part(part, |shown| shown.is_shown = is_on);
                        });
                    }),
            )
    });
    let is_usual = choices.bar_parts() == Choices::default().bar_parts();
    v_flex()
        .py_2()
        .gap_1()
        .border_b_1()
        .border_color(colors.border)
        .child(
            h_flex()
                .child(
                    v_flex()
                        .flex_1()
                        .child(div().font_medium().child("What it shows"))
                        .child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child("Drag them into your order. Without room the last go first"),
                        ),
                )
                .child(
                    Button::new("reset bar")
                        .label("Reset")
                        .disabled(is_usual)
                        .on_click(|_, _, cx| settings::change(cx, Choices::reset_bar)),
                ),
        )
        .children(rows.collect::<Vec<_>>())
        .into_any_element()
}

fn kinds_of(part: Part) -> &'static str {
    match part {
        Part::Processor => "look of CPU",
        Part::Memory => "look of Memory",
        Part::Network => "look of Network",
        Part::Uptime => "look of Uptime",
        Part::People => "look of Users",
        Part::Disks => "look of Disks",
    }
}

fn heading(text: &'static str, cx: &App) -> AnyElement {
    div()
        .pt_5()
        .pb_1()
        .font_semibold()
        .text_color(cx.theme().link)
        .child(text)
        .into_any_element()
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
            Section::Statistics => Self::statistics(&choices, cx),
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
