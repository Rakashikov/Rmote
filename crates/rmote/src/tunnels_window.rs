//! Ways through the connection: a service of the server here, one of ours there, or all that the
//! server can reach.

use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::DialogEntrance,
        h_flex,
        input::{Input, InputEvent, InputState},
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Change, Course, End, Obstacle, Tunnel, TunnelList, TunnelState, free_port};

use crate::{
    connection::Connection,
    controls::{self, Segment, segments},
    file_panel::bytes,
    popup, theme,
    workspace::Workspace,
};

/// Its name, its port, and from where to look for one here.
type Usual = (&'static str, u16, u16);

const SERVICES: [Usual; 4] = [
    ("PostgreSQL", 5432, 5432),
    ("MySQL", 3306, 3306),
    ("Redis", 6379, 6379),
    ("Web site", 80, 8080),
];
/// A site that is being made here.
const OWN_SITE: (u16, u16) = (3000, 8080);
const PROXY: u16 = 1080;
/// A browser can show what answers there.
const WEB: [u16; 12] = [
    80, 443, 3000, 3001, 5000, 5173, 8000, 8080, 8081, 8443, 8888, 9090,
];

pub(crate) struct TunnelsWindow {
    workspace: WeakEntity<Workspace>,
    connection: Entity<Connection>,
    course: Course,
    name: Entity<InputState>,
    here: Entity<InputState>,
    host: Entity<InputState>,
    there: Entity<InputState>,
    is_shared: bool,
    /// Why it cannot be added.
    complaint: Option<SharedString>,
    /// Looks for a port that nobody has.
    looking: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub(crate) fn show_tunnels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connection = self.connection(cx).filter(|_| self.has_tab()).cloned();
        if let Some(connection) = connection {
            self.show_tunnels_of(connection, window, cx);
        }
    }

    pub(crate) fn show_tunnels_of(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let workspace = cx.weak_entity();
        let shown = cx.new(|cx| TunnelsWindow::new(workspace, connection, window, cx));
        let first = shown.read(cx).there.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .close_button(false)
                .entrance(DialogEntrance::default())
                .w(theme::TUNNELS_WIDTH)
                .p_0()
                // Enter adds what is written.
                .on_ok(|_, _, _| false)
                .child(shown.clone())
        });
        // A menu would take the keys back.
        window.defer(cx, move |window, cx| {
            first.update(cx, |first, cx| first.focus(window, cx));
        });
    }
}

fn port_of(input: &Entity<InputState>, cx: &App) -> Option<u16> {
    let port = input.read(cx).value().trim().parse().ok();
    port.filter(|port| *port > 0)
}

impl TunnelsWindow {
    fn new(
        workspace: WeakEntity<Workspace>,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let name = field("Name, if it needs one", window, cx);
        let here = field("Port", window, cx);
        let host = field("127.0.0.1", window, cx);
        let there = field("Port", window, cx);
        let mut subscriptions = vec![cx.observe(&connection, |_, _, cx| cx.notify())];
        for input in [&name, &here, &host, &there] {
            subscriptions.push(
                cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                    InputEvent::Change => {
                        this.complaint = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.add(window, cx),
                    _ => {}
                }),
            );
        }
        let mut this = Self {
            workspace,
            connection,
            course: Course::Local,
            name,
            here,
            host,
            there,
            is_shared: false,
            complaint: None,
            looking: None,
            _subscriptions: subscriptions,
        };
        this.fill(SERVICES[0], window, cx);
        this
    }

    fn write(
        input: &Entity<InputState>,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let text = text.into();
        input.update(cx, |input, cx| input.set_value(text, window, cx));
    }

    fn turn_to(&mut self, course: Course, window: &mut Window, cx: &mut Context<Self>) {
        self.course = course;
        self.is_shared = false;
        self.complaint = None;
        match course {
            Course::Local => self.fill(SERVICES[0], window, cx),
            Course::Remote => {
                self.looking = None;
                Self::write(&self.name, "My site", window, cx);
                Self::write(&self.here, OWN_SITE.0.to_string(), window, cx);
                Self::write(&self.there, OWN_SITE.1.to_string(), window, cx);
            }
            Course::Dynamic => {
                Self::write(&self.name, "Browser", window, cx);
                self.look_for(PROXY, window, cx);
            }
        }
        cx.notify();
    }

    fn fill(&mut self, (name, there, here): Usual, window: &mut Window, cx: &mut Context<Self>) {
        self.complaint = None;
        Self::write(&self.name, name, window, cx);
        Self::write(&self.host, "", window, cx);
        Self::write(&self.there, there.to_string(), window, cx);
        self.look_for(here, window, cx);
        cx.notify();
    }

    /// The first one that neither a program here nor another tunnel has.
    fn look_for(&mut self, from: u16, window: &mut Window, cx: &mut Context<Self>) {
        let own: Vec<_> = self
            .tunnels(cx)
            .list
            .iter()
            .filter(|one| one.course != Course::Remote)
            .map(|one| one.here.port)
            .collect();
        Self::write(&self.here, "", window, cx);
        self.looking = Some(cx.spawn_in(window, async move |this, cx| {
            let mut from = from;
            let port = loop {
                match free_port(from).await {
                    Some(port) if own.contains(&port) && port < u16::MAX => from = port + 1,
                    port => break port,
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let is_empty = this.here.read(cx).value().is_empty();
                if let Some(port) = port.filter(|_| is_empty) {
                    Self::write(&this.here, port.to_string(), window, cx);
                }
            });
        }));
    }

    fn tunnels<'a>(&self, cx: &'a App) -> &'a TunnelList {
        self.connection.read(cx).tunnels()
    }

    fn is_listed(&self, cx: &App) -> bool {
        let id = self.connection.read(cx).host();
        let workspace = self.workspace.upgrade();
        id.zip(workspace).is_some_and(|(id, workspace)| {
            let library = workspace.read(cx).library().read(cx);
            library.hosts().host(id).is_some()
        })
    }

    /// Here at once, and in the list of servers if it is there.
    fn change(&mut self, act: impl FnOnce(&mut TunnelList), cx: &mut Context<Self>) {
        let mut tunnels = self.tunnels(cx).clone();
        act(&mut tunnels);
        self.connection.update(cx, |connection, cx| {
            connection.set_tunnels(tunnels.clone(), cx)
        });
        let id = self.connection.read(cx).host();
        if let Some((id, workspace)) = id.zip(self.workspace.upgrade()) {
            let library = workspace.read(cx).library().clone();
            let host = library.read(cx).hosts().host(id).cloned();
            if let Some(mut host) = host {
                host.options.tunnels = tunnels;
                library.update(cx, |library, cx| library.change(Change::Put(host), cx));
            }
        }
        cx.notify();
    }

    /// What is written, or what is wrong with it.
    fn written(&self, cx: &App) -> Result<Tunnel, &'static str> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let here = port_of(&self.here, cx)
            .ok_or("The port of this computer has to be a number from 1 to 65535")?;
        let there = match self.course {
            Course::Dynamic => 0,
            _ => port_of(&self.there, cx)
                .ok_or("The port of the server has to be a number from 1 to 65535")?,
        };
        let host = text(&self.host);
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let host = match self.course {
            Course::Local if !host.is_empty() => host,
            _ => "127.0.0.1",
        };
        if host.contains(|it: char| it.is_whitespace() || it == '/') {
            return Err("The computer has to be a name or an address, without a port");
        }
        let list = &self.tunnels(cx).list;
        let is_same = |one: &&Tunnel| match self.course {
            Course::Remote => one.course == Course::Remote && one.there.port == there,
            _ => one.course != Course::Remote && one.here.port == here,
        };
        if list.iter().any(|one| is_same(&one)) {
            return Err("Another tunnel of this server has this port already");
        }
        Ok(Tunnel {
            id: list.iter().map(|one| one.id).max().unwrap_or_default() + 1,
            name: text(&self.name),
            course: self.course,
            here: End::local(here),
            there: End {
                host: host.to_owned(),
                port: there,
            },
            is_shared: self.is_shared,
            is_on: true,
        })
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.written(cx) {
            Ok(tunnel) => {
                self.change(|tunnels| tunnels.list.push(tunnel), cx);
                self.is_shared = false;
                Self::write(&self.name, "", window, cx);
                Self::write(&self.here, "", window, cx);
                self.looking = None;
            }
            Err(why) => self.complaint = Some(why.into()),
        }
        cx.notify();
    }

    fn change_one(&mut self, id: u64, act: impl FnOnce(&mut Tunnel), cx: &mut Context<Self>) {
        self.change(
            |tunnels| {
                if let Some(one) = tunnels.list.iter_mut().find(|one| one.id == id) {
                    act(one);
                }
            },
            cx,
        );
    }

    fn render_kinds(&self, cx: &Context<Self>) -> AnyElement {
        let this = cx.entity();
        let kinds = [
            (Course::Local, "Reach a service of the server"),
            (Course::Remote, "Show my service to the server"),
            (Course::Dynamic, "Browse through the server"),
        ];
        let kinds = kinds.map(|(course, label)| {
            let this = this.clone();
            Segment::new(label, self.course == course, move |window, cx| {
                this.update(cx, |this, cx| this.turn_to(course, window, cx));
            })
        });
        segments("kind of tunnel", kinds).wide().into_any_element()
    }

    /// Who speaks to whom, with what is written now.
    fn render_road(&self, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let server = self.connection.read(cx).name();
        let port = |input: &Entity<InputState>| {
            port_of(input, cx).map_or_else(|| "…".to_owned(), |port| port.to_string())
        };
        let (here, there) = (port(&self.here), port(&self.there));
        let pc = |port| (IconName::Monitor, format!("This PC, port {port}"));
        let (stops, about) = match self.course {
            Course::Local => {
                let host = self.host.read(cx).value().trim().to_owned();
                let end = if host.is_empty() || host == "127.0.0.1" || host == "localhost" {
                    format!("Its port {there}")
                } else {
                    format!("{host}, port {there}")
                };
                (
                    vec![
                        pc(here),
                        (IconName::Server, server.to_string()),
                        (IconName::Database, end),
                    ],
                    "A database or a site there, as if it were here",
                )
            }
            Course::Remote => (
                vec![
                    (IconName::Server, format!("{server}, port {there}")),
                    pc(here),
                ],
                "A site that you run here, for a test there",
            ),
            Course::Dynamic => (
                vec![
                    pc(here),
                    (IconName::Server, server.to_string()),
                    (IconName::Globe, "Everything it can reach".to_owned()),
                ],
                "As if your browser stood there. Set it as a SOCKS5 proxy",
            ),
        };
        let mut road = h_flex()
            .id("road of the tunnel")
            .test_support()
            .p_2()
            .gap_2()
            .rounded(colors.radius)
            .bg(colors.muted)
            .text_size(theme::SMALL_TEXT);
        for (ix, (icon, text)) in stops.into_iter().enumerate() {
            if ix > 0 {
                road = road.child(
                    Icon::new(IconName::ArrowRight)
                        .flex_none()
                        .size(theme::SMALL_ICON)
                        .text_color(colors.primary),
                );
            }
            road = road.child(
                h_flex()
                    .min_w_0()
                    .gap_1p5()
                    .px_2()
                    .py_1()
                    .rounded(theme::CHIP_RADIUS)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.background)
                    .child(Icon::new(icon).flex_none().size(theme::SMALL_ICON))
                    .child(div().min_w_0().truncate().child(text)),
            );
        }
        v_flex()
            .gap_1()
            .child(road)
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(about),
            )
            .into_any_element()
    }

    fn render_form(&self, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let field = |id: &'static str, label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .id(id)
                .test_support()
                .gap_1()
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(label),
                )
                .child(Input::new(input))
        };
        let port = |id, label, input| field(id, label, input).flex_none().w(theme::TUNNEL_PORT);
        let here = || port("tunnel here", "Port here", &self.here);
        let there = || port("tunnel there", "Port there", &self.there);
        let name = field("tunnel name", "Name", &self.name).flex_1().min_w_0();
        let fields = h_flex().gap_3().items_end();
        let fields = match self.course {
            Course::Local => fields
                .child(there())
                .child(
                    field(
                        "tunnel host",
                        "On which computer, as the server sees it",
                        &self.host,
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .child(here()),
            Course::Remote => fields.child(here()).child(there()),
            Course::Dynamic => fields.child(here()),
        };
        let usual = SERVICES.map(|one| {
            controls::action(SharedString::from(one.0))
                .label(one.0)
                .on_click(cx.listener(move |this, _, window, cx| this.fill(one, window, cx)))
        });
        let who = match self.course {
            Course::Remote => "Let others in its network use it",
            _ => "Let others in my network use it",
        };
        let warning = match self.course {
            Course::Remote => {
                "Everybody who reaches the server reaches this port of your computer. \
                 The server has to allow it (GatewayPorts), else only it can use the port."
            }
            Course::Local => {
                "Everybody in your network reaches this service, without a password of RMote."
            }
            Course::Dynamic => "Everybody in your network can browse as if they were the server.",
        };
        v_flex()
            .gap_3()
            .when(self.course == Course::Local, |form| {
                form.child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child("Usual ones"),
                        )
                        .children(usual),
                )
            })
            .child(
                fields.child(name).child(
                    Button::new("add tunnel")
                        .primary()
                        .icon(IconName::Plus)
                        .label("Add")
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                ),
            )
            .children(self.complaint.clone().map(|why| {
                div()
                    .id("wrong tunnel")
                    .test_support()
                    .text_color(colors.danger)
                    .child(why)
            }))
            .child(
                Checkbox::new("share tunnel")
                    .label(who)
                    .checked(self.is_shared)
                    .on_click(cx.listener(|this, is_on: &bool, _, cx| {
                        this.is_shared = *is_on;
                        cx.notify();
                    })),
            )
            .when(self.is_shared, |form| {
                form.child(
                    h_flex()
                        .id("open door")
                        .test_support()
                        .gap_2()
                        .items_start()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.warning)
                        .child(Icon::new(IconName::TriangleAlert).flex_none())
                        .child(div().flex_1().min_w_0().child(warning)),
                )
            })
            .into_any_element()
    }

    fn render_row(&self, one: &Tunnel, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let (id, key) = (one.id, usize::try_from(one.id).unwrap_or_default());
        let state = self.connection.read(cx).way(id);
        let (words, color, icon) = match &state {
            TunnelState::Off => ("Off".to_owned(), colors.muted_foreground, IconName::Plug),
            TunnelState::Waits => (
                "Waits for the connection".to_owned(),
                colors.muted_foreground,
                IconName::Plug,
            ),
            TunnelState::Works {
                trouble: Some(why), ..
            } => (why.clone(), colors.warning, IconName::TriangleAlert),
            TunnelState::Works {
                visitors, bytes, ..
            } => (works(*visitors, *bytes), theme::succeeded(), IconName::Plug),
            TunnelState::Failed(why) => (told(why), colors.danger, IconName::TriangleAlert),
        };
        let works = matches!(state, TunnelState::Works { .. });
        let port = one.here.port;
        let (way, address) = match one.course {
            Course::Local => (
                format!("{} → {}", one.here, one.there),
                one.here.to_string(),
            ),
            Course::Remote => {
                let there = format!("localhost:{}", one.there.port);
                (format!("{there} there → {}", one.here), there)
            }
            Course::Dynamic => (format!("{} → anywhere", one.here), one.here.to_string()),
        };
        let name = if one.name.is_empty() {
            match one.course {
                Course::Local => format!("Port {}", one.there.port),
                Course::Remote => format!("Port {port} of this computer"),
                Course::Dynamic => "Proxy".to_owned(),
            }
        } else {
            one.name.clone()
        };
        let web =
            (works && one.course == Course::Local && WEB.contains(&one.there.port)).then(|| {
                let is_safe = matches!(one.there.port, 443 | 8443);
                let kind = if is_safe { "https" } else { "http" };
                let page = format!("{kind}://{address}/");
                controls::action(("open tunnel", key))
                    .icon(IconName::ExternalLink)
                    .label("Open")
                    .on_click(move |_, _, cx| cx.open_url(&page))
            });
        let act = match state {
            TunnelState::Failed(Obstacle::Taken {
                free: Some(free), ..
            }) => controls::action(("use free port", key))
                .label(format!("Use {free}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_one(id, |one| one.here.port = free, cx);
                })),
            _ => controls::action(("copy tunnel", key))
                .icon(IconName::Copy)
                .label("Copy address")
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                }),
        };
        h_flex()
            .id(("tunnel", key))
            .test_support()
            .py_2()
            .gap_3()
            .border_b_1()
            .border_color(colors.border)
            .child(popup::tile(icon, color))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_none().font_semibold().child(name))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(colors.mono_font_family.clone())
                                    .font_features(theme::plain_letters())
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(colors.muted_foreground)
                                    .child(way),
                            )
                            .when(one.is_shared, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .text_size(theme::SMALL_TEXT)
                                        .text_color(colors.warning)
                                        .child("Open to the network"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(color)
                            .child(words),
                    ),
            )
            .children(web)
            .child(act)
            .child(
                Switch::new(("switch tunnel", key))
                    .accessibility_label("On")
                    .checked(one.is_on)
                    .on_click(cx.listener(move |this, is_on: &bool, _, cx| {
                        let is_on = *is_on;
                        this.change_one(id, |one| one.is_on = is_on, cx);
                    })),
            )
            .child(
                controls::icon(("delete tunnel", key))
                    .icon(IconName::Trash)
                    .tooltip("Delete")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(|tunnels| tunnels.list.retain(|one| one.id != id), cx);
                    })),
            )
            .into_any_element()
    }

    fn render_foot(&self, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let tunnels = self.tunnels(cx);
        let is_open = tunnels.list.iter().any(|one| one.is_on && one.is_shared);
        let (who, color) = if is_open {
            ("Others in the network can use some of them", colors.warning)
        } else {
            (
                "Only this computer and the server can use them",
                colors.muted_foreground,
            )
        };
        let foot = h_flex()
            .px_4()
            .py_3()
            .gap_4()
            .border_t_1()
            .border_color(colors.border);
        let foot = if self.is_listed(cx) {
            foot.child(
                Checkbox::new("start tunnels")
                    .label("Start them with the connection")
                    .checked(tunnels.starts)
                    .on_click(cx.listener(|this, is_on: &bool, _, cx| {
                        let is_on = *is_on;
                        this.change(|tunnels| tunnels.starts = is_on, cx);
                    })),
            )
        } else {
            foot.child(
                div()
                    .id("tunnels for now")
                    .test_support()
                    .text_color(colors.muted_foreground)
                    .child("This server is not in your list, so they go with its last tab"),
            )
        };
        foot.child(div().flex_1())
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(color)
                    .child(who),
            )
            .into_any_element()
    }
}

fn works(visitors: usize, count: u64) -> String {
    let mut words = match visitors {
        0 => "Working, quiet".to_owned(),
        1 => "Working, 1 connection".to_owned(),
        count => format!("Working, {count} connections"),
    };
    if count > 0 {
        words += &format!(", {}", bytes(count));
    }
    words
}

fn told(why: &Obstacle) -> String {
    match why {
        Obstacle::Taken {
            port,
            free: Some(free),
        } => format!("Port {port} is taken here. {free} is free"),
        Obstacle::Taken { port, free: None } => format!("Port {port} is taken here"),
        Obstacle::Forbidden(port @ ..1024) => {
            format!("The server does not open port {port}. Below 1024 only root may")
        }
        Obstacle::Forbidden(port) => {
            format!(
                "The server does not open port {port}. It is taken, or not allowed. RMote asks again"
            )
        }
        Obstacle::Refused => "The server allows no tunnels (AllowTcpForwarding)".to_owned(),
        Obstacle::Other(why) => why.clone(),
    }
}

impl Render for TunnelsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.connection.read(cx).name();
        let list = &self.tunnels(cx).list;
        let rows: Vec<_> = list.iter().map(|one| self.render_row(one, cx)).collect();
        let has_rows = !rows.is_empty();
        let about = if self.connection.read(cx).works() {
            "Safe ways through the connection that you have already"
        } else if self.tunnels(cx).starts {
            "Not connected. What is on here opens when you connect"
        } else {
            "Not connected. You can prepare them here"
        };
        let colors = cx.theme();
        v_flex()
            .id("tunnels")
            .test_support()
            .w_full()
            .child(
                v_flex()
                    .p_4()
                    .gap_3()
                    .child(controls::subject(
                        IconName::Route,
                        colors.link,
                        format!("Tunnels of {name}").into(),
                        about.into(),
                        cx,
                    ))
                    .child(self.render_kinds(cx))
                    .child(self.render_road(cx))
                    .child(self.render_form(cx)),
            )
            .when(has_rows, |page| {
                page.child(
                    v_flex()
                        .id("list of tunnels")
                        .max_h(theme::TUNNELS_LIST)
                        .overflow_y_scroll()
                        .px_4()
                        .children(rows),
                )
            })
            .child(self.render_foot(cx))
    }
}
