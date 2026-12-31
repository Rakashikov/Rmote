//! Sets up a connection: what it is, who signs in, and everything that this server wants to have
//! its own way. Only the server has to be filled in.

mod bookmark;
mod network;
mod read;
mod terminal;
mod way;
mod who;
mod wsl;

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::Button,
        checkbox::Checkbox,
        dialog::DialogFooter,
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Address, Encryption, Host, ProxyKind, Through, Way, What, Wsl};

use crate::{
    controls::{self, Segment},
    motion::{Entrance, Slider},
    popup, theme,
    workspace::Workspace,
};
pub(crate) use terminal::FONTS;
use who::Fresh;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Ssh,
    Sftp,
    Ftp,
    Wsl,
}

impl Kind {
    const ALL: [(Self, IconName, &str, &str); 4] = [
        (
            Self::Ssh,
            IconName::SquareTerminal,
            "SSH",
            "Terminal and files",
        ),
        (Self::Sftp, IconName::FolderOpen, "SFTP", "Only files"),
        (
            Self::Ftp,
            IconName::Globe,
            "FTP",
            "Files, for hosting and old servers",
        ),
        (
            Self::Wsl,
            IconName::Monitor,
            "WSL",
            "Linux on this computer",
        ),
    ];

    fn of(host: &Host) -> Self {
        match host.what {
            What::Ssh => Self::Ssh,
            What::Sftp => Self::Sftp,
            What::Ftp(_) => Self::Ftp,
            What::Wsl(_) => Self::Wsl,
        }
    }

    fn parts(self) -> &'static [Part] {
        match self {
            Self::Ssh => &[
                Part::Connection,
                Part::Terminal,
                Part::Network,
                Part::Bookmark,
            ],
            Self::Sftp | Self::Ftp => &[Part::Connection, Part::Network, Part::Bookmark],
            Self::Wsl => &[Part::Connection, Part::Terminal, Part::Bookmark],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Connection,
    Terminal,
    Network,
    Bookmark,
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Self::Connection => "Connection",
            Self::Terminal => "Terminal",
            Self::Network => "Network",
            Self::Bookmark => "In the list",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Connection => IconName::Server,
            Self::Terminal => IconName::SquareTerminal,
            Self::Network => IconName::Waypoints,
            Self::Bookmark => IconName::Bookmark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Who {
    /// Whoever is typed when it connects.
    Asked,
    User,
    Credential,
}

/// Without the path, which has a field of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Any,
    Key,
    Password,
    Agent,
}

/// Where something is wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Host,
    Port,
    User,
    Fresh,
    Key,
    Size,
    Delay,
    Through,
    Proxy,
    ProxyPort,
}

impl Field {
    fn part(self) -> Part {
        match self {
            Self::Host | Self::Port | Self::User | Self::Fresh | Self::Key => Part::Connection,
            Self::Size | Self::Delay => Part::Terminal,
            Self::Through | Self::Proxy | Self::ProxyPort => Part::Network,
        }
    }
}

type Wrong = (Field, SharedString);

/// Everything that is typed.
struct Fields {
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    key: Entity<InputState>,
    command: Entity<InputState>,
    font: Entity<InputState>,
    size: Entity<InputState>,
    term: Entity<InputState>,
    log: Entity<InputState>,
    delay: Entity<InputState>,
    through: Entity<InputState>,
    proxy: Entity<InputState>,
    proxy_port: Entity<InputState>,
    proxy_user: Entity<InputState>,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    note: Entity<InputState>,
    system: Entity<InputState>,
    system_user: Entity<InputState>,
    system_folder: Entity<InputState>,
    system_command: Entity<InputState>,
}

pub struct SessionForm {
    workspace: WeakEntity<Workspace>,
    /// What is changed. `None` for a new one.
    before: Option<Host>,
    kind: Kind,
    part: Part,
    fields: Fields,
    choice: Choice,
    who: Who,
    credential: Option<u64>,
    /// A credential that is being made.
    fresh: Option<Fresh>,
    /// `None` when there is no proxy.
    proxy: Option<ProxyKind>,
    /// Only for FTP.
    encryption: Encryption,
    /// What is ticked or chosen. The texts in it are old.
    draft: Host,
    /// Colours and letters that are not those of the settings.
    has_own_look: bool,
    shows_old: bool,
    /// A new one goes into the list.
    keeps: bool,
    wrong: Option<Wrong>,
    slider: Slider,
    entrance: Entrance<Part>,
    _subscriptions: Vec<Subscription>,
}

/// `known` is there already when somebody has been there. Later, because whoever asks for it is often
/// the workspace itself, which cannot be read then.
pub fn add(known: Option<Host>, workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let workspace = workspace.clone();
    window.defer(cx, move |window, cx| {
        let kind = known.as_ref().map_or(Kind::Ssh, Kind::of);
        show(None, known, kind, &workspace, window, cx);
    });
}

/// Something of this kind, without an address yet.
pub(crate) fn add_as(kind: Kind, workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let workspace = workspace.clone();
    window.defer(cx, move |window, cx| {
        show(None, None, kind, &workspace, window, cx);
    });
}

pub fn edit(host: Host, workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let workspace = workspace.clone();
    window.defer(cx, move |window, cx| {
        let kind = Kind::of(&host);
        show(Some(host), None, kind, &workspace, window, cx);
    });
}

fn show(
    before: Option<Host>,
    known: Option<Host>,
    kind: Kind,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let is_new = before.is_none();
    let form = cx.new(|cx| {
        let mut form = SessionForm::new(before, known, workspace, window, cx);
        if is_new {
            form.become_a(kind, window, cx);
        }
        form
    });
    let first = form.read(cx).fields.host.clone();
    let workspace = workspace.clone();
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (saved, left, form) = (form.clone(), workspace.clone(), form.clone());
        let state = form.read(cx);
        let label = match (is_new, state.kind) {
            (false, _) => "Save",
            (true, Kind::Wsl) => "Open",
            (true, _) => "Connect",
        };
        let clicked = form.clone();
        let done = controls::main_action(if is_new { "go" } else { "save" })
            .label(label)
            .on_click(move |_, window, cx| {
                if clicked.update(cx, |form, cx| form.finish(window, cx)) {
                    window.close_dialog(cx);
                }
            });
        let keeps = is_new.then(|| {
            let form = form.clone();
            Checkbox::new("keeps")
                .label("Keep it in the list")
                .checked(state.keeps)
                .on_click(move |is_on, _, cx| {
                    form.update(cx, |form, cx| {
                        form.keeps = *is_on;
                        cx.notify();
                    });
                })
        });
        let cancelled = left.clone();
        dialog
            .confirm()
            .width(theme::SESSION_WIDTH)
            .title(if is_new {
                "New connection"
            } else {
                "Edit connection"
            })
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .children(keeps)
                    .child(div().flex_1())
                    .child(
                        Button::new("cancel")
                            .label("Cancel")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                cancelled.update(cx, |workspace, cx| {
                                    workspace.focus_active(window, cx);
                                });
                            }),
                    )
                    .child(done),
            )
            .on_ok(move |_, window, cx| saved.update(cx, |form, cx| form.finish(window, cx)))
            .on_cancel(move |_, window, cx| {
                left.update(cx, |workspace, cx| workspace.focus_active(window, cx));
                true
            })
    });
    first.update(cx, |field, cx| field.focus(window, cx));
}

impl SessionForm {
    fn new(
        before: Option<Host>,
        known: Option<Host>,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let empty = Address {
            user: None,
            host: String::new(),
            port: 22,
        };
        let draft = before.clone().or(known.map(|known| Host {
            name: String::new(),
            ..known
        }));
        let address = draft.as_ref().filter(|host| host.is_server());
        let address = address.map(|host| host.address.clone());
        let draft = draft.unwrap_or_else(|| Host::new(String::new(), empty.clone()));
        let encryption = match draft.what {
            What::Ftp(encryption) => encryption,
            _ => Encryption::default(),
        };
        let kind = Kind::of(&draft);
        let wsl = match &draft.what {
            What::Wsl(wsl) => wsl.clone(),
            _ => Wsl::default(),
        };
        let (choice, key) = match &draft.way {
            Way::Any => (Choice::Any, String::new()),
            Way::Key(file) => (Choice::Key, file.display().to_string()),
            Way::Password => (Choice::Password, String::new()),
            Way::Agent => (Choice::Agent, String::new()),
        };
        let place = address.unwrap_or(empty);
        let options = &draft.options;
        let through = match &options.network.through {
            None => String::new(),
            Some(Through::Address(address)) => address.to_string(),
            Some(Through::Host(id)) => {
                let library = workspace.read(cx).library().clone();
                let host = library.read(cx).hosts().host(*id).cloned();
                host.map(|host| host.name).unwrap_or_default()
            }
        };
        let proxy = options.network.proxy.clone();
        let proxy_place = proxy.as_ref().map(|proxy| proxy.address.clone());
        let number = |number: Option<u16>| number.map(|it| it.to_string()).unwrap_or_default();
        let terminal = &options.terminal;
        let has_own_look =
            terminal.font.is_some() || terminal.size.is_some() || terminal.colors.is_some();
        let shows_old = terminal.backspace_is_h
            || terminal.paste_delay.is_some()
            || terminal.kind != rmote_core::TERM;
        let log = terminal.log.as_ref().map(|path| path.display().to_string());
        let mut field = |hint: &'static str, text: String| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let fields = Fields {
            host: field("10.0.4.11", place.host),
            port: field("22", place.port.to_string()),
            user: field("root", place.user.clone().unwrap_or_default()),
            key: field(r"C:\Users\me\.ssh\id_ed25519", key),
            command: field(
                "Nothing: a shell",
                options.ssh.command.clone().unwrap_or_default(),
            ),
            font: field("Geist Mono", terminal.font.clone().unwrap_or_default()),
            size: field("13", number(terminal.size)),
            term: field(rmote_core::TERM, terminal.kind.clone()),
            log: field("Nothing is written", log.unwrap_or_default()),
            delay: field("0", number(terminal.paste_delay)),
            through: field("Straight from here", through),
            proxy: field(
                "proxy.example.com",
                proxy_place
                    .as_ref()
                    .map(|it| it.host.clone())
                    .unwrap_or_default(),
            ),
            proxy_port: field("1080", number(proxy_place.as_ref().map(|it| it.port))),
            proxy_user: field(
                "Without one",
                proxy_place.and_then(|it| it.user).unwrap_or_default(),
            ),
            name: field("Like the server", draft.name.clone()),
            folder: field("None", draft.folder.clone().unwrap_or_default()),
            note: field("Only for you", options.bookmark.note.clone()),
            system: field("The usual one", wsl.system.unwrap_or_default()),
            system_user: field("The usual one", wsl.user.unwrap_or_default()),
            system_folder: field("~", wsl.folder.unwrap_or_default()),
            system_command: field("Nothing: a shell", wsl.command.unwrap_or_default()),
        };
        let mut subscriptions =
            vec![
                cx.subscribe_in(&fields.host, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::Blur) {
                        this.take_apart(window, cx);
                    }
                }),
            ];
        let checked = [
            &fields.host,
            &fields.port,
            &fields.user,
            &fields.key,
            &fields.size,
            &fields.delay,
            &fields.through,
            &fields.proxy,
            &fields.proxy_port,
            &fields.proxy_user,
        ];
        for field in checked {
            subscriptions.push(cx.subscribe(field, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) && this.wrong.take().is_some() {
                    cx.notify();
                }
            }));
        }
        let keeper = workspace.read(cx).keeper().clone();
        subscriptions.push(cx.observe(&keeper, |_, _, cx| cx.notify()));
        let library = workspace.read(cx).library().clone();
        subscriptions.push(cx.observe(&library, |_, _, cx| cx.notify()));
        Self {
            workspace: workspace.downgrade(),
            before,
            kind,
            part: kind.parts()[0],
            fields,
            choice,
            who: match (&draft.credential, &place.user) {
                (Some(_), _) => Who::Credential,
                (None, Some(_)) => Who::User,
                (None, None) => Who::Asked,
            },
            credential: draft.credential,
            fresh: None,
            proxy: proxy.map(|proxy| proxy.kind),
            encryption,
            draft,
            has_own_look,
            shows_old,
            keeps: true,
            wrong: None,
            slider: Slider::default(),
            entrance: Entrance::default(),
            _subscriptions: subscriptions,
        }
    }

    /// The port as long as nobody says another one.
    fn usual_port(&self) -> u16 {
        match self.kind {
            Kind::Ftp => self.encryption.port(),
            Kind::Ssh | Kind::Sftp | Kind::Wsl => 22,
        }
    }

    /// Does something that may change the usual port. One of somebody's own stays.
    fn with_port(
        &mut self,
        change: impl FnOnce(&mut Self),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = Self::text(&self.fields.port, cx);
        let is_usual = text.is_empty() || text == self.usual_port().to_string();
        change(self);
        if is_usual {
            Self::write(&self.fields.port, self.usual_port().to_string(), window, cx);
        }
        cx.notify();
    }

    fn become_a(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.with_port(|this| this.kind = kind, window, cx);
        if !kind.parts().contains(&self.part) {
            self.part = kind.parts()[0];
        }
    }

    fn text(field: &Entity<InputState>, cx: &App) -> String {
        field.read(cx).value().trim().to_owned()
    }

    fn write(field: &Entity<InputState>, text: String, window: &mut Window, cx: &mut App) {
        field.update(cx, |field, cx| field.set_value(text, window, cx));
    }

    /// Whether the dialog may close.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Somebody has begun a credential, and would lose it.
        if self.fresh.is_some() && self.kind != Kind::Wsl {
            self.fail(
                (
                    Field::Fresh,
                    "Add this credential first, or cancel it".into(),
                ),
                cx,
            );
            return false;
        }
        self.take_apart(window, cx);
        let host = match self.read(cx) {
            Ok(host) => host,
            Err(wrong) => {
                self.fail(wrong, cx);
                return false;
            }
        };
        let (before, keeps) = (self.before.take(), self.keeps);
        let _ = self.workspace.update(cx, |workspace, cx| {
            if keeps {
                workspace.put_host(before.as_ref(), host.clone(), cx);
            }
            if before.is_some() {
                workspace.focus_active(window, cx);
            } else {
                workspace.open_new(host, window, cx);
            }
        });
        true
    }

    fn fail(&mut self, wrong: Wrong, cx: &mut Context<Self>) {
        self.part = wrong.0.part();
        // What is folded away could not be put right.
        self.shows_old |= wrong.0 == Field::Delay;
        self.wrong = Some(wrong);
        cx.notify();
    }

    fn browse(
        &self,
        field: &Entity<InputState>,
        prompt: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        let field = field.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            if let Some(path) = paths.first() {
                let path = path.display().to_string();
                let _ = cx.update(|window, cx| Self::write(&field, path, window, cx));
            }
        })
        .detach();
    }

    // The pieces that every part is made of.

    fn row() -> Div {
        h_flex().items_start().gap_3()
    }

    fn faint(text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }

    fn field(
        &self,
        id: &'static str,
        label: &'static str,
        field: Option<Field>,
        input: impl IntoElement,
        cx: &App,
    ) -> Div {
        let wrong = self.wrong.as_ref();
        let wrong = wrong.filter(|(wrong, _)| Some(*wrong) == field);
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(Self::faint(label, cx))
            .child(div().id(id).test_support().child(input))
            .children(wrong.map(|wrong| Self::complaint(wrong, cx)))
    }

    fn complaint((_, text): &Wrong, cx: &App) -> impl IntoElement + use<> {
        div()
            .id("wrong field")
            .test_support()
            .text_size(theme::SMALL_TEXT)
            .text_color(cx.theme().danger)
            .child(text.clone())
    }

    /// A quiet word below a field.
    fn small(text: impl Into<SharedString>, cx: &App) -> Div {
        Self::faint(text, cx).text_size(theme::SMALL_TEXT)
    }

    /// Two or three in a row.
    fn cards(cards: impl Iterator<Item = AnyElement>) -> Div {
        h_flex()
            .flex_wrap()
            .gap_2()
            .children(cards.map(|card| div().flex_none().w(theme::CARD_WIDTH).child(card)))
    }

    fn switch(
        id: &'static str,
        title: &'static str,
        hint: &'static str,
        is_on: bool,
        set: impl Fn(&mut Self, bool) + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        let form = cx.entity();
        let switch = Switch::new(id)
            .accessibility_label(title)
            .checked(is_on)
            .on_click(move |is_on, _, cx| {
                form.update(cx, |form, cx| {
                    set(form, *is_on);
                    cx.notify();
                });
            });
        controls::setting(title, hint, switch, cx)
    }

    /// One of a few.
    fn choose<T: Copy + PartialEq + 'static>(
        id: &'static str,
        all: impl IntoIterator<Item = (T, &'static str)>,
        chosen: T,
        set: impl Fn(&mut Self, T) + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (form, set) = (cx.entity(), Rc::new(set));
        let choices = all.into_iter().map(|(one, label)| {
            let (form, set) = (form.clone(), set.clone());
            Segment::new(label, one == chosen, move |_, cx| {
                form.update(cx, |form, cx| {
                    set(form, one);
                    form.wrong = None;
                    cx.notify();
                });
            })
        });
        controls::segments(id, choices).wide().into_any_element()
    }

    /// Something to choose from beside a field where everything can be typed.
    fn suggest(
        id: &'static str,
        tooltip: &'static str,
        all: Vec<String>,
        field: &Entity<InputState>,
    ) -> impl IntoElement + use<> {
        let field = field.clone();
        controls::icon(id)
            .size(theme::SEGMENT_HEIGHT)
            .icon(IconName::ChevronDown)
            .tooltip(tooltip)
            .dropdown_menu(move |menu, _, _| {
                all.iter().fold(menu.scrollable(true), |menu, name| {
                    let (field, chosen) = (field.clone(), name.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone()).on_click(move |_, window, cx| {
                            Self::write(&field, chosen.clone(), window, cx);
                        }),
                    )
                })
            })
    }

    fn render_connection(&self, cx: &Context<Self>) -> Div {
        let kinds = Kind::ALL.map(|(kind, icon, label, hint)| {
            popup::choice(label, icon, label, hint, cx)
                .when(self.kind == kind, |button| controls::lit(button, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.become_a(kind, window, cx);
                    this.wrong = None;
                    cx.notify();
                }))
                .into_any_element()
        });
        let part = v_flex().gap_3().child(Self::cards(kinds.into_iter()));
        if self.kind == Kind::Wsl {
            return part.child(self.render_wsl(cx));
        }
        let host = self.field(
            "host",
            "Server",
            Some(Field::Host),
            Input::new(&self.fields.host),
            cx,
        );
        let port = self.field(
            "port",
            "Port",
            Some(Field::Port),
            Input::new(&self.fields.port),
            cx,
        );
        part.child(
            Self::row()
                .child(host.child(Self::small(
                    if self.kind == Kind::Ftp {
                        "An address or a name. ftp://user@server works too"
                    } else {
                        "An address or a name. user@server:port works too"
                    },
                    cx,
                )))
                .child(port.flex_none().w(theme::PORT_WIDTH)),
        )
        .child(self.render_who(cx))
        .when(self.kind == Kind::Ftp, |part| {
            part.child(self.render_encryption(cx))
        })
        .child(self.render_road(cx))
    }

    fn render_encryption(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let choices = [
            (Encryption::Possible, "When possible"),
            (Encryption::Implicit, "From the start"),
            (Encryption::None, "None"),
        ];
        let form = cx.entity();
        let choices = choices.into_iter().map(|(one, label)| {
            let form = form.clone();
            Segment::new(label, one == self.encryption, move |window, cx| {
                form.update(cx, |form, cx| {
                    form.with_port(|form| form.encryption = one, window, cx);
                    form.wrong = None;
                });
            })
        });
        let said = match self.encryption {
            Encryption::Possible => {
                "RMote encrypts everything if the server can. If it cannot, RMote asks before it \
                 sends your password"
            }
            Encryption::Implicit => {
                "Encrypted from the first byte, usually on port 990. Few servers need it"
            }
            Encryption::None => {
                "Anybody on the way can read your password and files. Use it only in your own \
                 network"
            }
        };
        let said = Self::small(said, cx);
        v_flex()
            .gap_1()
            .child(Self::faint("Encryption", cx))
            .child(controls::segments("encryption", choices).wide())
            .child(if self.encryption == Encryption::None {
                said.id("open to everybody")
                    .test_support()
                    .text_color(cx.theme().warning)
                    .into_any_element()
            } else {
                said.into_any_element()
            })
    }

    fn render_parts(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let parts = self.kind.parts().iter().map(|part| {
            let (part, form) = (*part, cx.entity());
            controls::Page {
                id: format!("part {}", part.name()).into(),
                icon: part.icon(),
                label: part.name(),
                is_shown: self.part == part,
                is_marked: self.is_changed(part, cx),
                note: None,
                pick: Box::new(move |cx| {
                    form.update(cx, |form, cx| {
                        form.part = part;
                        cx.notify();
                    });
                }),
            }
        });
        controls::pages(&self.slider, parts, cx)
    }
}

impl Render for SessionForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.part, window, cx);
        let part = match self.part {
            Part::Connection => self.render_connection(cx),
            Part::Terminal => self.render_terminal(window, cx),
            Part::Network => self.render_network(cx),
            Part::Bookmark => self.render_bookmark(cx),
        };
        // The buttons stay in sight, however small the window is.
        let room = window.viewport_size().height - theme::DIALOG_FRAME;
        v_flex()
            .id("session form")
            .test_support()
            .gap_3()
            .text_sm()
            .child(Self::small(
                "Only the server is needed. Everything else can stay as it is",
                cx,
            ))
            .child(
                h_flex()
                    .h(theme::SESSION_HEIGHT.min(room))
                    .items_start()
                    .gap_5()
                    .child(self.render_parts(cx))
                    .child(
                        v_flex()
                            .id(self.part.name())
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .child(self.entrance.page(part)),
                    ),
            )
    }
}
