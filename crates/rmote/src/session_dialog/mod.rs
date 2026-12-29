//! Sets up a connection: what it is, who signs in, and everything that this server wants to have
//! its own way. Only the server has to be filled in.

mod bookmark;
mod network;
mod read;
mod ssh;
mod terminal;
mod way;
mod who;
mod wsl;

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, Styled as _, Subscription,
    TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::DialogFooter,
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Address, Host, ProxyKind, Through, Way, What};

use crate::{
    controls::{self, Segment},
    motion::Entrance,
    theme,
    workspace::Workspace,
};
pub(crate) use terminal::FONTS;
use who::Fresh;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Ssh,
    Sftp,
    Wsl,
}

impl Kind {
    const ALL: [(Self, &str); 3] = [(Self::Ssh, "SSH"), (Self::Sftp, "SFTP"), (Self::Wsl, "WSL")];

    fn parts(self) -> &'static [Part] {
        match self {
            Self::Ssh => &[Part::Ssh, Part::Terminal, Part::Network, Part::Bookmark],
            Self::Sftp => &[Part::Ssh, Part::Network, Part::Bookmark],
            Self::Wsl => &[Part::Terminal, Part::Bookmark],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Ssh,
    Terminal,
    Network,
    Bookmark,
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Self::Ssh => "Sign-in",
            Self::Terminal => "Terminal",
            Self::Network => "Network",
            Self::Bookmark => "Bookmark",
        }
    }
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
    /// `None` when it is always in sight.
    fn part(self) -> Option<Part> {
        match self {
            Self::Host | Self::Port | Self::User | Self::Fresh => None,
            Self::Key => Some(Part::Ssh),
            Self::Size | Self::Delay => Some(Part::Terminal),
            Self::Through | Self::Proxy | Self::ProxyPort => Some(Part::Network),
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
    /// The user name is not asked for each time.
    names_user: bool,
    credential: Option<u64>,
    /// A credential that is being made.
    fresh: Option<Fresh>,
    /// `None` when there is no proxy.
    proxy: Option<ProxyKind>,
    /// What is ticked or chosen. The texts in it are old.
    draft: Host,
    wrong: Option<Wrong>,
    entrance: Entrance<Part>,
    _subscriptions: Vec<Subscription>,
}

/// What happens to what was filled in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Save,
    SaveAndOpen,
    Open,
}

/// `address` is already known when somebody has been there.
pub fn add(
    address: Option<Address>,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    open(None, address, workspace.clone(), window, cx);
}

/// Something of this kind, without an address yet.
pub(crate) fn add_as(kind: Kind, workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let workspace = workspace.clone();
    window.defer(cx, move |window, cx| {
        show(None, None, kind, &workspace, window, cx);
    });
}

pub fn edit(host: Host, workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let address = host.is_server().then(|| host.address.clone());
    open(Some(host), address, workspace.clone(), window, cx);
}

/// Later, because whoever asks for it is often the workspace itself, which cannot be read then.
fn open(
    before: Option<Host>,
    address: Option<Address>,
    workspace: Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    window.defer(cx, move |window, cx| {
        show(before, address, Kind::Ssh, &workspace, window, cx)
    });
}

fn show(
    before: Option<Host>,
    address: Option<Address>,
    kind: Kind,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let is_new = before.is_none();
    let form = cx.new(|cx| {
        let mut form = SessionForm::new(before, address, workspace, window, cx);
        if is_new {
            form.become_a(kind);
        }
        form
    });
    let first = form.read(cx).fields.host.clone();
    let workspace = workspace.clone();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (saved, left) = (form.clone(), workspace.clone());
        let usual = if is_new { End::SaveAndOpen } else { End::Save };
        let button = |id: &'static str, label: &'static str, end: End| {
            let form = form.clone();
            let button = Button::new(id).label(label);
            let button = if end == usual {
                button.primary()
            } else {
                button
            };
            button.on_click(move |_, window, cx| {
                if form.update(cx, |form, cx| form.finish(end, window, cx)) {
                    window.close_dialog(cx);
                }
            })
        };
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
                    .child(button("only connect", "Connect without saving", End::Open))
                    .child(button("save", "Save", End::Save))
                    .child(button(
                        "save and connect",
                        "Save and connect",
                        End::SaveAndOpen,
                    )),
            )
            .on_ok(move |_, window, cx| saved.update(cx, |form, cx| form.finish(usual, window, cx)))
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
        address: Option<Address>,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let empty = Address {
            user: None,
            host: String::new(),
            port: 22,
        };
        let draft = before.clone().unwrap_or_else(|| {
            let address = address.clone().unwrap_or_else(|| empty.clone());
            Host::new(String::new(), address)
        });
        let (kind, wsl) = match &draft.what {
            What::Ssh => (Kind::Ssh, None),
            What::Sftp => (Kind::Sftp, None),
            What::Wsl(wsl) => (Kind::Wsl, Some(wsl.clone())),
        };
        let wsl = wsl.unwrap_or_default();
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
            names_user: place.user.is_some() || draft.credential.is_some(),
            credential: draft.credential,
            fresh: None,
            proxy: proxy.map(|proxy| proxy.kind),
            draft,
            wrong: None,
            entrance: Entrance::default(),
            _subscriptions: subscriptions,
        }
    }

    fn become_a(&mut self, kind: Kind) {
        self.kind = kind;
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
    fn finish(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) -> bool {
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
        let before = self.before.take();
        let _ = self.workspace.update(cx, |workspace, cx| {
            if end != End::Open {
                workspace.put_host(before.as_ref(), host.clone(), cx);
            }
            if end == End::Save {
                workspace.focus_active(window, cx);
            } else {
                workspace.open_new(host, window, cx);
            }
        });
        true
    }

    fn fail(&mut self, wrong: Wrong, cx: &mut Context<Self>) {
        if let Some(part) = wrong.0.part() {
            self.part = part;
        }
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

    fn tick(
        id: &'static str,
        label: &'static str,
        is_on: bool,
        set: impl Fn(&mut Self, bool) + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        let form = cx.entity();
        Checkbox::new(id)
            .label(label)
            .checked(is_on)
            .on_click(move |is_on, _, cx| {
                form.update(cx, |form, cx| {
                    set(form, *is_on);
                    form.wrong = None;
                    cx.notify();
                });
            })
            .into_any_element()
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

    fn render_main(&self, cx: &Context<Self>) -> AnyElement {
        if self.kind == Kind::Wsl {
            return self.render_wsl(cx).into_any_element();
        }
        let port = self.field(
            "port",
            "Port",
            Some(Field::Port),
            Input::new(&self.fields.port),
            cx,
        );
        v_flex()
            .gap_3()
            .child(
                Self::row()
                    .child(self.field(
                        "host",
                        "Host",
                        Some(Field::Host),
                        Input::new(&self.fields.host),
                        cx,
                    ))
                    .child(port.flex_none().w(theme::PORT_WIDTH)),
            )
            .child(self.render_who(cx))
            .into_any_element()
    }

    fn render_parts(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let form = cx.entity();
        let parts = self.kind.parts().iter().map(|part| {
            let (part, form) = (*part, form.clone());
            Segment::new(part.name(), self.part == part, move |_, cx| {
                form.update(cx, |form, cx| {
                    form.part = part;
                    cx.notify();
                });
            })
            .named(format!("part {}", part.name()))
            .marked(self.is_changed(part, cx))
        });
        controls::segments("parts", parts).wide()
    }
}

impl Render for SessionForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.part, window, cx);
        let part = match self.part {
            Part::Ssh => self.render_ssh(cx),
            Part::Terminal => self.render_terminal(window, cx),
            Part::Network => self.render_network(cx),
            Part::Bookmark => self.render_bookmark(cx),
        };
        v_flex()
            .id("session form")
            .test_support()
            .gap_4()
            .text_sm()
            .child(Self::choose(
                "kind",
                Kind::ALL,
                self.kind,
                Self::become_a,
                cx,
            ))
            .child(self.render_main(cx))
            .child(self.render_road(cx))
            .child(self.render_parts(cx))
            .child(self.entrance.page(part))
            .when(self.kind == Kind::Sftp, |form| {
                form.child(Self::faint(
                    "It opens the files of the server, without a terminal.",
                    cx,
                ))
            })
    }
}
