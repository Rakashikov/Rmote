//! The window: its title bar, one tab for every shell, and the status bar.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    Window,
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _, TitleBar, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogId,
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{AppMenuBar, ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        status_bar::StatusBar,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{
    Address, Change, Host, Program, Question, Recent, Secret, Settings, Status, Vault,
};

use crate::{
    actions::{
        CONTEXT, CloseStart, CloseTab, Duplicate, NewConnection, NewTab, NextTab, PreviousTab,
        START,
    },
    connection::{Connection, StatusChanged, seconds_until},
    controls,
    library::{Kept, Library, NotWritten},
    logo::logo,
    questions,
    terminal::{Source, State, Terminal, TerminalEvent},
    terminal_view::TerminalView,
    theme,
    wire::wire,
};

pub struct Workspace {
    menu_bar: Entity<AppMenuBar>,
    /// Has the keys beside the field of the start page.
    focus: FocusHandle,
    /// Where to find servers and keys. `None` on a computer without a home folder.
    settings: Option<Settings>,
    library: Entity<Library>,
    address: Entity<InputState>,
    /// What Enter was pressed on last.
    typed: SharedString,
    /// Why the address cannot be used.
    complaint: Option<SharedString>,
    /// The start page is in sight although there are tabs.
    is_start: bool,
    /// The question that is in sight.
    asking: Option<(Entity<Connection>, DialogId)>,
    tabs: Vec<Tab>,
    active: usize,
    /// With many tabs only some are in sight.
    scroll: ScrollHandle,
    /// What can be started here.
    programs: Vec<Program>,
    _subscriptions: Vec<Subscription>,
}

struct Tab {
    /// Of a program. A server has its own.
    name: SharedString,
    terminal: Entity<Terminal>,
    view: Entity<TerminalView>,
    _subscriptions: Vec<Subscription>,
}

impl Tab {
    fn connection<'a>(&self, cx: &'a App) -> Option<&'a Entity<Connection>> {
        match self.terminal.read(cx).source() {
            Source::Program(_) => None,
            Source::Server(connection) => Some(connection),
        }
    }
}

impl Workspace {
    /// Knows no servers and no keys.
    pub fn new(
        programs: impl IntoIterator<Item = Program>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::with_settings(None, Kept::nowhere(), window, cx);
        for program in programs {
            this.open(program, window, cx);
        }
        this
    }

    pub fn with_settings(
        settings: Option<Settings>,
        kept: Kept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let vault = settings.as_ref().map(|settings| settings.vault.clone());
        let library = cx.new(|cx| Library::new(kept, vault.unwrap_or_else(Vault::in_memory), cx));
        let focus = cx.focus_handle();
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("user@host"));
        let subscription =
            cx.subscribe_in(&address, window, |this, _, event, window, cx| match event {
                // Enter says so, too, without a change.
                InputEvent::Change if this.address.read(cx).value() != this.typed => {
                    this.complaint = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.connect_as_typed(window, cx),
                _ => {}
            });
        let subscriptions = vec![
            subscription,
            cx.observe(&library, |this, library, cx| {
                this.rename_tabs(&library, cx);
                cx.notify();
            }),
            cx.subscribe_in(&library, window, |_, _, NotWritten(why), window, cx| {
                window.push_notification(Notification::warning(why.clone()), cx);
            }),
        ];
        let mut this = Self {
            menu_bar: AppMenuBar::new(cx),
            focus,
            settings,
            library,
            address,
            typed: SharedString::default(),
            complaint: None,
            is_start: false,
            asking: None,
            tabs: Vec::new(),
            active: 0,
            scroll: ScrollHandle::new(),
            programs: vec![Program::powershell()],
            _subscriptions: subscriptions,
        };
        this.focus_active(window, cx);
        this
    }

    pub fn library(&self) -> &Entity<Library> {
        &self.library
    }

    /// A server was given another name in the list.
    fn rename_tabs(&self, library: &Entity<Library>, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            let Some(connection) = tab.connection(cx).cloned() else {
                continue;
            };
            let id = connection.read(cx).host();
            let host = id.and_then(|id| library.read(cx).hosts().host(id));
            if let Some(name) = host.map(|host| host.name.clone()) {
                connection.update(cx, |connection, cx| connection.rename(&name, cx));
            }
        }
    }

    /// Asks Windows what can be started. That takes a moment, so it happens beside everything else.
    pub fn read_programs(&mut self, cx: &mut Context<Self>) {
        let reading = cx
            .background_executor()
            .spawn(async { rmote_core::programs() });
        cx.spawn(async move |this, cx| {
            let programs = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.programs = programs;
                cx.notify();
            });
        })
        .detach();
    }

    /// How many tabs there are.
    pub fn count(&self) -> usize {
        self.tabs.len()
    }

    /// The one in sight.
    pub fn terminal(&self) -> Option<&Entity<Terminal>> {
        self.tabs.get(self.active).map(|tab| &tab.terminal)
    }

    pub fn open(&mut self, program: Program, window: &mut Window, cx: &mut Context<Self>) {
        self.open_source(Source::Program(program), window, cx);
    }

    fn connect_as_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.address.read(cx).value();
        if typed.trim().is_empty() {
            return;
        }
        self.typed = typed.clone();
        match typed.parse() {
            Ok(address) => self.connect(address, window, cx),
            Err(error) => {
                let error: rmote_core::AddressError = error;
                self.complaint = Some(error.to_string().into());
                cx.notify();
            }
        }
    }

    /// In a new tab, in the way that the list knows for this address.
    pub fn connect(&mut self, address: Address, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.library.read(cx).hosts();
        let host = hosts.by_address(&address).cloned();
        self.connect_to(address, host, None, window, cx);
    }

    /// To its tab, or in a new one when there is none.
    pub fn open_host(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let is_it = |tab: &Tab| self.host_of(tab, cx) == Some(id);
        // Rather stay where it is than go to another tab of the same server.
        let there = self.tabs.get(self.active).filter(|tab| is_it(tab));
        let there = match there {
            Some(_) => Some(self.active),
            None => self.tabs.iter().position(is_it),
        };
        match there {
            Some(ix) => self.activate(ix, window, cx),
            None => self.connect_host(id, None, window, cx),
        }
    }

    /// `first` is a password that was typed already, and whether it shall be remembered.
    pub fn connect_host(
        &mut self,
        id: u64,
        first: Option<(Secret, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.library.read(cx).hosts().host(id).cloned() {
            self.connect_to(host.address.clone(), Some(host), first, window, cx);
        }
    }

    fn host_of(&self, tab: &Tab, cx: &App) -> Option<u64> {
        tab.connection(cx)?.read(cx).host()
    }

    fn connect_to(
        &mut self,
        address: Address,
        host: Option<Host>,
        first: Option<(Secret, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut settings) = self.settings.clone() else {
            self.complaint = Some("Windows does not say where your home folder is".into());
            cx.notify();
            return;
        };
        self.address
            .update(cx, |address, cx| address.set_value("", window, cx));
        settings.first = first;
        if let Some(host) = &host {
            settings.way = host.way.clone();
        }
        let host = host.map(|host| (host.id, host.name));
        let connection = cx.new(|cx| Connection::open(address, host, settings, cx));
        let library = self.library.clone();
        let mut is_written = false;
        cx.subscribe(&connection, move |_, connection, _: &StatusChanged, cx| {
            let connection = connection.read(cx);
            if connection.works() && !std::mem::replace(&mut is_written, true) {
                let recent = Recent {
                    address: connection.address().clone(),
                    host: connection.host(),
                    at: now(),
                };
                library.update(cx, |library, cx| library.change(Change::Used(recent), cx));
            }
        })
        .detach();
        self.open_source(Source::Server(connection), window, cx);
    }

    /// One more tab like this one. On a server it needs no second sign-in.
    fn duplicate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(ix) {
            let source = tab.terminal.read(cx).source().clone();
            self.open_source(source, window, cx);
        }
    }

    fn open_source(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        let mut subscriptions = Vec::new();
        let name = match &source {
            Source::Program(program) => program.name.clone().into(),
            Source::Server(connection) => {
                subscriptions.push(cx.observe(connection, |_, _, cx| cx.notify()));
                subscriptions.push(cx.subscribe_in(
                    connection,
                    window,
                    |this, connection, _: &StatusChanged, window, cx| {
                        this.withdraw(connection, window, cx);
                        this.ask(window, cx);
                    },
                ));
                SharedString::default()
            }
        };
        let terminal = cx.new(|cx| Terminal::start(source, cx));
        let view = cx.new(|cx| TerminalView::new(terminal.clone(), window, cx));
        subscriptions.push(cx.subscribe(&terminal, |_, _, event, cx| match event {
            TerminalEvent::Title | TerminalEvent::State | TerminalEvent::Size => cx.notify(),
            TerminalEvent::Copy(_) => {}
        }));
        self.tabs.push(Tab {
            name,
            terminal,
            view,
            _subscriptions: subscriptions,
        });
        self.activate(self.tabs.len() - 1, window, cx);
    }

    /// The question that waits in the tab in sight. Those of other tabs wait until they are.
    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_start || self.asking.is_some() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let Some(connection) = tab.connection(cx).cloned() else {
            return;
        };
        if !connection.read(cx).is_expected() {
            return;
        }
        let Some(question) = connection.read(cx).question().cloned() else {
            return;
        };
        let back = tab.view.focus_handle(cx);
        let dialog = questions::ask(&connection, &question, back, window, cx);
        self.asking = Some((connection, dialog));
    }

    /// Its question was answered, or is another one now.
    fn withdraw(
        &mut self,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, dialog)) = self.asking.take_if(|(asking, _)| asking == connection) {
            window.close_dialog_by_id(dialog, cx);
        }
    }

    pub fn waits_for_the_user(&self, ix: usize, cx: &App) -> bool {
        self.tabs
            .get(ix)
            .and_then(|tab| tab.connection(cx))
            .is_some_and(|connection| connection.read(cx).question().is_some())
    }

    fn connection<'a>(&self, cx: &'a App) -> Option<&'a Entity<Connection>> {
        self.tabs.get(self.active)?.connection(cx)
    }

    /// How the server of the tab in sight is.
    pub fn status(&self, cx: &App) -> Option<Status> {
        Some(self.connection(cx)?.read(cx).status().clone())
    }

    /// The same in a few words.
    pub fn note(&self, cx: &App) -> Option<SharedString> {
        Some(self.connection(cx)?.read(cx).note())
    }

    fn is_on_start(&self) -> bool {
        self.is_start || self.tabs.is_empty()
    }

    fn show_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_start = true;
        self.focus_active(window, cx);
        cx.defer_in(window, Self::focus_active);
        cx.notify();
    }

    /// Ends the program in it, too.
    pub fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.tabs.remove(ix);
        // The neighbour comes into sight, or the same tab stays there.
        let is_before = ix < self.active;
        let active = self.active - usize::from(is_before);
        self.activate(active.min(self.tabs.len().saturating_sub(1)), window, cx);
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = ix;
        self.is_start = false;
        self.scroll.scroll_to_item(ix);
        self.focus_active(window, cx);
        // A menu gives the focus back to where it was opened, after it has done what it was asked
        // for. That tab may be out of sight by now, or gone.
        cx.defer_in(window, Self::focus_active);
        self.ask(window, cx);
        cx.notify();
    }

    fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A question keeps the keys.
        if self.asking.is_some() {
            return;
        }
        let focus = match self.tabs.get(self.active) {
            Some(tab) if !self.is_start => tab.view.focus_handle(cx),
            _ => self.address.focus_handle(cx),
        };
        if !focus.contains_focused(window, cx) {
            focus.focus(window, cx);
        }
    }

    /// To the tab so many places further, and around at the end.
    fn step(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.activate((self.active + by) % self.tabs.len(), window, cx);
        }
    }

    fn render_tab(&self, ix: usize, tab: &Tab, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let is_active = ix == self.active && !self.is_on_start();
        let terminal = tab.terminal.read(cx);
        let connection = tab.connection(cx).map(|connection| connection.read(cx));
        let is_full = *terminal.state() == State::Runs && connection.is_none_or(Connection::works);
        let dot_color = if self.waits_for_the_user(ix, cx) {
            colors.warning
        } else if is_full {
            colors.primary
        } else {
            colors.muted_foreground
        };
        let name = connection.map_or_else(|| tab.name.clone(), Connection::name);
        let title = terminal
            .title()
            .or_else(|| connection.map(|connection| connection.address().to_string().into()))
            .unwrap_or_else(|| name.clone());
        let view = cx.entity();
        h_flex()
            .id(("tab", ix))
            .test_support()
            // The title bar moves the window. A tab must not.
            .occlude()
            .relative()
            .h_full()
            .w(theme::TAB_WIDTH)
            .min_w(theme::TAB_LEAST)
            .pl_3()
            .pr_1p5()
            .gap_2()
            .border_r_1()
            .border_color(colors.border)
            .text_sm()
            .map(|row| {
                if is_active {
                    row.bg(colors.list_active).child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(theme::MARK_WIDTH)
                            .bg(colors.list_active_border),
                    )
                } else {
                    row.text_color(colors.muted_foreground)
                        .hover(|row| row.bg(colors.list_hover))
                }
            })
            .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| this.close(ix, window, cx)),
            )
            // Full while the program runs, as the dots of commits in RGit.
            .child(
                div()
                    .flex_none()
                    .size(theme::DOT_SIZE)
                    .rounded_full()
                    .border_1()
                    .border_color(dot_color)
                    .when(is_full, |dot| dot.bg(dot_color)),
            )
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(
                controls::icon(SharedString::from(format!("close {ix}")))
                    .size(theme::SEGMENT_HEIGHT)
                    .icon(IconName::X)
                    .tooltip("Close tab (Ctrl+Shift+W)")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(ix, window, cx);
                    })),
            )
            .context_menu(move |menu, _, _| {
                let (one, other) = (view.clone(), view.clone());
                menu.item(
                    PopupMenuItem::new("Duplicate Tab").on_click(move |_, window, cx| {
                        one.update(cx, |this, cx| this.duplicate(ix, window, cx));
                    }),
                )
                .item(
                    PopupMenuItem::new("Close Tab").on_click(move |_, window, cx| {
                        other.update(cx, |this, cx| this.close(ix, window, cx));
                    }),
                )
            })
    }

    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let programs = self.programs.clone();
        let view = cx.entity();
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, tab)| self.render_tab(ix, tab, cx))
            .collect();
        h_flex()
            .h_full()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .id("tabs")
                    .h_full()
                    .min_w_0()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .children(tabs),
            )
            .child(
                h_flex()
                    .flex_none()
                    .occlude()
                    .px_1()
                    .child(
                        controls::icon("new tab")
                            .icon(IconName::Plus)
                            .tooltip("New PowerShell tab (Ctrl+Shift+T)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open(Program::powershell(), window, cx);
                            })),
                    )
                    .child(
                        controls::icon("shells")
                            .icon(IconName::ChevronDown)
                            .tooltip("Other shells")
                            .dropdown_menu(move |menu, _, _| {
                                let menu = menu
                                    .menu("New Connection", Box::new(NewConnection))
                                    .separator();
                                programs.iter().fold(menu, |menu, program| {
                                    let (view, program) = (view.clone(), program.clone());
                                    menu.item(PopupMenuItem::new(program.name.clone()).on_click(
                                        move |_, window, cx| {
                                            view.update(cx, |this, cx| {
                                                this.open(program.clone(), window, cx);
                                            });
                                        },
                                    ))
                                })
                            }),
                    ),
            )
    }

    /// Where something new begins.
    fn render_start(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let programs = self.programs.iter().map(|program| {
            let started = program.clone();
            h_flex()
                .id(SharedString::from(format!("start {}", program.name)))
                .test_support()
                .h(theme::START_ROW_HEIGHT)
                .px_3()
                .gap_3()
                .rounded(colors.radius)
                .hover(|row| row.bg(colors.list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open(started.clone(), window, cx);
                }))
                .child(
                    gpui_kit::component::Icon::new(IconName::Terminal)
                        .text_color(colors.muted_foreground),
                )
                .child(program.name.clone())
        });
        v_flex()
            .key_context(START)
            .on_action(cx.listener(|this, _: &CloseStart, window, cx| {
                if !this.tabs.is_empty() {
                    this.activate(this.active, window, cx);
                }
            }))
            .size_full()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .w(theme::START_WIDTH)
                    .gap_1()
                    .child(
                        div()
                            .px_3()
                            .pb_2()
                            .text_base()
                            .font_semibold()
                            .child("Connect to a server"),
                    )
                    .child(
                        div()
                            .id("address")
                            .test_support()
                            .px_3()
                            .child(Input::new(&self.address)),
                    )
                    .children(self.complaint.clone().map(|complaint| {
                        div()
                            .id("wrong address")
                            .test_support()
                            .px_3()
                            .text_color(colors.danger)
                            .child(complaint)
                    }))
                    .child(
                        div()
                            .px_3()
                            .pt_6()
                            .pb_2()
                            .text_base()
                            .font_semibold()
                            .child("Start a shell"),
                    )
                    .children(programs),
            )
    }

    /// What happened to the connection, and what can be done about it.
    fn render_lost(&self, tab: &Tab, cx: &Context<Self>) -> Option<AnyElement> {
        let connection = tab.connection(cx)?;
        let was_there = *tab.terminal.read(cx).state() == State::Lost;
        let is_expected = connection.read(cx).is_expected();
        let (id, title, said, again) = match connection.read(cx).status() {
            Status::Asks(question) if !is_expected => {
                return Some(
                    self.render_waiting(question, connection, cx)
                        .into_any_element(),
                );
            }
            Status::Lost { reason, next } => {
                let seconds = seconds_until(*next);
                let said = format!("{reason}. Trying again in {seconds} s.");
                ("connection lost", "Connection lost", said, "Reconnect now")
            }
            Status::Refused { reason } => {
                let said = format!("{reason}.");
                ("not connected", "Not connected", said, "Try again")
            }
            Status::Closed => ("not connected", "Not connected", String::new(), "Try again"),
            Status::Connecting | Status::SigningIn | Status::Asks(_) if was_there => {
                let said = "Trying again…".to_owned();
                ("connection lost", "Connection lost", said, "")
            }
            _ => return None,
        };
        let connection = connection.clone();
        let strip = self
            .strip(id, title, said, cx)
            .when(!again.is_empty(), |strip| {
                strip.child(
                    Button::new("again")
                        .primary()
                        .label(again)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            connection.update(cx, Connection::reconnect);
                            this.focus_active(window, cx);
                        })),
                )
            });
        Some(strip.into_any_element())
    }

    /// The connection is on its way back, but not without the user.
    fn render_waiting(
        &self,
        question: &Question,
        connection: &Entity<Connection>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, said, label) = match question {
            Question::NewKey { .. } | Question::ChangedKey { .. } => (
                "look at the key",
                "The server shows another key than before.",
                "Look at the key",
            ),
            Question::Password { .. } | Question::Passphrase { .. } | Question::Server { .. } => {
                ("sign in", "The server asks who you are.", "Sign in")
            }
        };
        let connection = connection.clone();
        self.strip("connection lost", "Connection lost", said.to_owned(), cx)
            .child(
                Button::new(id)
                    .primary()
                    .label(label)
                    .on_click(move |_, _, cx| connection.update(cx, Connection::expect)),
            )
    }

    fn strip(
        &self,
        id: &'static str,
        title: &'static str,
        said: String,
        cx: &Context<Self>,
    ) -> impl IntoElement + gpui_kit::ParentElement + gpui_kit::prelude::FluentBuilder + use<> {
        let colors = cx.theme();
        let ix = self.active;
        h_flex()
            .id(id)
            .test_support()
            .flex_none()
            .h(theme::LOST_HEIGHT)
            .pl(theme::TERMINAL_EDGE)
            .pr(theme::TERMINAL_EDGE)
            .gap_3()
            .bg(colors.muted)
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex_none()
                    .font_semibold()
                    .text_color(colors.danger)
                    .child(title),
            )
            .child(div().flex_1().min_w_0().truncate().child(said))
            .child(
                Button::new("close lost")
                    .ghost()
                    .label("Close tab")
                    .on_click(cx.listener(move |this, _, window, cx| this.close(ix, window, cx))),
            )
    }

    fn render_active(&self, tab: &Tab, cx: &Context<Self>) -> AnyElement {
        let Some(connection) = tab.connection(cx) else {
            return tab.view.clone().into_any_element();
        };
        v_flex()
            .size_full()
            .child(wire(connection.read(cx), cx))
            .children(self.render_lost(tab, cx))
            .child(div().flex_1().min_h_0().child(tab.view.clone()))
            .into_any_element()
    }

    fn render_status(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let said = match self.tabs.get(self.active) {
            Some(tab) if !self.is_start => {
                let size = tab.terminal.read(cx).size();
                vec![
                    match tab.connection(cx) {
                        Some(_) => "SSH".into(),
                        None => tab.name.clone(),
                    },
                    "UTF-8".into(),
                    format!("{} × {}", size.columns, size.lines).into(),
                ]
            }
            _ => vec![concat!("RMote ", env!("CARGO_PKG_VERSION")).into()],
        };
        StatusBar::new().right(
            h_flex()
                .gap_4()
                .text_size(theme::SMALL_TEXT)
                .text_color(cx.theme().muted_foreground)
                .children(said),
        )
    }
}

/// Seconds since 1970.
fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        // The bar would grow with its tabs and push the buttons of the window out of it.
        let bar = window.viewport_size().width - theme::TITLE_BAR_SIDES;
        let middle = match self.tabs.get(self.active) {
            Some(tab) if !self.is_start => self.render_active(tab, cx),
            _ => self.render_start(cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .key_context(CONTEXT)
            // Beside a tab it would take the keys with every click on the bars around it.
            .when(self.is_on_start(), |this| this.track_focus(&self.focus))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                this.open(Program::powershell(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewConnection, window, cx| {
                this.show_start(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Duplicate, window, cx| {
                if !this.is_start {
                    this.duplicate(this.active, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                // On the start page no tab is in sight.
                if this.is_start {
                    this.activate(this.active, window, cx);
                } else {
                    this.close(this.active, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.step(this.tabs.len().saturating_sub(1), window, cx);
            }))
            .bg(colors.background)
            .text_color(colors.foreground)
            .text_sm()
            .child(
                TitleBar::new().h(theme::TITLE_BAR_HEIGHT).child(
                    h_flex()
                        .h_full()
                        .flex_none()
                        .w(bar)
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .size(theme::LOGO_SIZE)
                                .child(logo(colors.background).size_full()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(theme::MENU_BAR_WIDTH)
                                .child(self.menu_bar.clone()),
                        )
                        .child(self.render_tabs(cx)),
                ),
            )
            .child(div().flex_1().min_h_0().child(middle))
            .child(self.render_status(cx))
    }
}
