//! The ways to a server, and what it asks and tells on the way.

use super::*;

impl Workspace {
    /// The one that is there, or one that never connects: only its tunnels are looked at.
    pub(super) fn connection_for_tunnels(
        &self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Connection>> {
        if let Some(connection) = self.connection_of(id, cx) {
            return Some(connection.clone());
        }
        let host = self.host(id, cx)?.clone();
        let tunnels = host.options.tunnels.clone();
        let connection = self.connection_to(host.address.clone(), Some(host), true, cx)?;
        connection.update(cx, |connection, cx| connection.set_tunnels(tunnels, cx));
        Some(connection)
    }

    /// Of a tab of this server, best the one in sight.
    pub(crate) fn connection_of<'a>(&self, id: u64, cx: &'a App) -> Option<&'a Entity<Connection>> {
        let (ix, pane) = self.tab_of(id, cx)?;
        self.tabs.get(ix)?.panes.get(pane)?.connection(cx)
    }

    /// The one to this address that belongs to no server of the list.
    pub(crate) fn connection_at<'a>(
        &self,
        address: &Address,
        cx: &'a App,
    ) -> Option<&'a Entity<Connection>> {
        let connections = self.panes().filter_map(|tab| tab.connection(cx));
        let mut there = connections.filter(|one| {
            let one = one.read(cx);
            one.host().is_none() && one.address() == address
        });
        there.next()
    }

    pub(crate) fn reconnect_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_tab()
            && let Some(connection) = self.connection(cx).cloned()
        {
            connection.update(cx, Connection::restart);
            self.focus_active(window, cx);
        }
    }

    /// A server was edited in the list.
    pub(super) fn follow_the_list(
        &mut self,
        library: &Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Several tabs may share a connection, and any of them may hold a file of it.
        let held: Vec<_> = self
            .panes()
            .filter(|tab| AtStake::of(tab, cx) != AtStake::default())
            .filter_map(|tab| tab.connection(cx).cloned())
            .collect();
        let folder = self.folder.clone();
        let ftp_of = |what: &What| ftp_settings(what, folder.as_deref());
        for tab in self.tabs.iter_mut().flat_map(|tab| &mut tab.panes) {
            let hosts = library.read(cx).hosts();
            let Some(host) = tab.host(cx).and_then(|id| hosts.host(id)).cloned() else {
                continue;
            };
            let (route, ftp) = (hosts.route(&host), ftp_of(&host.what));
            match tab.connection(cx).cloned() {
                Some(connection) => {
                    let is_held = held.contains(&connection);
                    let rules = self.keeper.read(cx).rules();
                    let user = host.credential.and_then(|id| rules.credential(id));
                    let user = user.map(|credential| credential.user.clone());
                    connection.update(cx, |connection, cx| {
                        connection.adopt(&host, route, user, ftp, is_held, cx);
                    })
                }
                None => tab.name = host.name.clone().into(),
            }
            let options = host.options.terminal;
            tab.terminal
                .update(cx, |terminal, cx| terminal.set_options(options, cx));
        }
        self.show_files(window, cx);
    }

    pub(crate) fn connect_as_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.address.read(cx).value();
        if typed.trim().is_empty() {
            return;
        }
        self.typed = typed.clone();
        match Host::typed(&typed) {
            Ok(host) => self.connect_again(host, window, cx),
            Err(error) => {
                self.complaint = Some(error.to_string().into());
                cx.notify();
            }
        }
    }

    /// To a server that is perhaps in the list, but nobody has said so.
    pub(crate) fn connect_again(
        &mut self,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(host.what, What::Ftp(_)) {
            self.connect(host.address, window, cx);
            return;
        }
        let listed = self.library.read(cx).hosts().by_address(&host.address);
        let listed = listed.filter(|listed| matches!(listed.what, What::Ftp(_)));
        self.open_new(listed.cloned().unwrap_or(host), window, cx);
    }

    /// In a new tab, in the way that the list knows for this address.
    pub fn connect(&mut self, address: Address, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.library.read(cx).hosts();
        let host = hosts.by_address(&address).cloned();
        self.connect_to(address, host, window, cx);
    }

    /// To its tab, or in a new one when there is none.
    pub fn open_host(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((ix, pane)) = self.tab_of(id, cx) else {
            self.connect_host(id, window, cx);
            return;
        };
        self.go_to(ix, pane, window, cx);
        if let Some(tab) = self.tabs.get(ix).filter(|tab| tab.system.is_some()) {
            // Nothing happens to one that runs.
            tab.terminal.clone().update(cx, Terminal::restart);
        }
        if let Some(connection) = self.connection(cx).cloned() {
            // Nothing happens to one that works.
            connection.update(cx, |connection, cx| {
                if connection.is_over() {
                    connection.reconnect(cx);
                }
            });
        }
    }

    pub(super) fn connect_host(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.library.read(cx).hosts().host(id).cloned() {
            self.open_new(host, window, cx);
        }
    }

    /// Also one that is not in the list.
    pub(super) fn host<'a>(&'a self, id: u64, cx: &'a App) -> Option<&'a Host> {
        let listed = self.library.read(cx).hosts().host(id);
        listed.or_else(|| self.loose.iter().find(|host| host.id == id))
    }

    /// Writes it down. `before` is what it was.
    pub(crate) fn put_host(&mut self, before: Option<&Host>, host: Host, cx: &mut Context<Self>) {
        self.library.update(cx, |library, cx| {
            library.change(Change::Put(host.clone()), cx);
            if let Some(before) = before.filter(|before| before.address != host.address) {
                library.forget(&before.address, cx);
            }
        });
    }

    /// In a tab of its own, whatever it is.
    pub(crate) fn open_new(&mut self, mut host: Host, window: &mut Window, cx: &mut Context<Self>) {
        let listed = self.library.read(cx).hosts().host(host.id);
        if listed != Some(&host) {
            // Changed, but not saved: the list must not make it what it was.
            if listed.is_some() {
                host.id = Host::new(String::new(), host.address.clone()).id;
            }
            self.loose.push(host.clone());
        }
        if let What::Wsl(wsl) = &host.what {
            let source = Source::Program(Program::wsl(wsl));
            self.add_tab(source, Some(host.id), window, cx);
            self.activate(self.tabs.len() - 1, window, cx);
        } else {
            self.connect_to(host.address.clone(), Some(host), window, cx);
        }
    }

    pub(crate) fn connect_to(
        &mut self,
        address: Address,
        host: Option<Host>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = self.connection_to(address, host, false, cx) else {
            self.complaint = Some("Windows does not say where your home folder is".into());
            cx.notify();
            return;
        };
        self.address
            .update(cx, |address, cx| address.set_value("", window, cx));
        self.open_source(Source::Server(connection), window, cx);
    }

    /// `None` when there is no home folder with keys.
    pub(super) fn connection_to(
        &self,
        address: Address,
        host: Option<Host>,
        is_asleep: bool,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Connection>> {
        let mut settings = self.settings.clone()?;
        if let Some(host) = &host {
            settings.way = host.way.clone();
            settings.credential = host.credential;
            settings.compression = host.options.ssh.compression;
            settings.route = self.library.read(cx).hosts().route(host);
            settings.ftp = ftp_settings(&host.what, self.folder.as_deref());
        }
        let credential = settings.credential;
        let user = credential.and_then(|id| Some(self.rules(cx).credential(id)?.user.clone()));
        let connection = cx.new(|cx| {
            let mut connection = if is_asleep {
                Connection::asleep(address, host, settings)
            } else {
                Connection::open(address, host, settings, cx)
            };
            connection.signs_in_as(user);
            connection
        });
        let library = self.library.clone();
        let mut is_written = false;
        cx.subscribe(&connection, move |_, connection, _: &StatusChanged, cx| {
            let connection = connection.read(cx);
            if connection.works() && !std::mem::replace(&mut is_written, true) {
                let hosts = library.read(cx).hosts();
                let host = connection.host().filter(|id| hosts.host(*id).is_some());
                let recent = Recent {
                    address: connection.address().clone(),
                    what: connection.what(),
                    host,
                    at: now(),
                    seen: None,
                };
                library.update(cx, |library, cx| library.change(Change::Used(recent), cx));
            }
        })
        .detach();
        Some(connection)
    }

    /// The question that waits in the tab in sight. Those of other tabs wait until they are.
    pub(super) fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        // Whoever is typing there must not answer by accident.
        if window.has_active_dialog(cx) {
            connection.update(cx, Connection::postpone);
            return;
        }
        let back = tab.focus_handle(cx);
        let dialog = questions::ask(&connection, &question, &self.keeper, back, window, cx);
        self.asking = Some((connection, dialog));
    }

    /// One master password is enough for everything that waits for it.
    pub(super) fn share_the_vault(&self, cx: &mut Context<Self>) {
        let waits = |connection: &Entity<Connection>, cx: &App| {
            let question = connection.read(cx).question();
            matches!(question, Some(Question::Unlock { .. }))
        };
        let connections = self.panes().filter_map(|tab| tab.connection(cx));
        let waiting = connections.filter(|connection| waits(connection, cx));
        let waiting: Vec<_> = waiting.cloned().collect();
        if waiting.is_empty() {
            return;
        }
        let vault = self.keeper.read(cx).vault().clone();
        let looking = cx.background_spawn(async move { vault.is_locked() });
        cx.spawn(async move |_, cx| {
            if !matches!(looking.await, Ok(false)) {
                return;
            }
            cx.update(|cx| {
                for connection in waiting {
                    if waits(&connection, cx) {
                        // Nothing to say: it is unlocked.
                        let nothing = Answer::Secret(String::new().into());
                        connection.update(cx, |connection, cx| connection.answer(nothing, cx));
                    }
                }
            });
        })
        .detach();
    }

    /// The user has said what becomes of the password that worked.
    pub(super) fn keep(&mut self, keep: Keep, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_active(window, cx);
        let connection = self.connection(cx).cloned();
        let offer = connection.and_then(|connection| connection.update(cx, Connection::take_offer));
        if let Some(offer) = offer {
            self.settle(offer, keep, window, cx);
        }
    }

    pub(super) fn settle(
        &self,
        offer: Offer,
        keep: Keep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let one = offer.clone();
        let answering = self
            .keeper
            .update(cx, |keeper, cx| keeper.work(move |_| one.answer(keep), cx));
        cx.spawn_in(window, async move |this, cx| {
            let Err(error) = answering.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| match error {
                VaultError::Locked => {
                    let (view, keeper) = (cx.entity(), this.keeper.clone());
                    let then = move |is_open: bool, window: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| {
                            if is_open {
                                this.settle(offer.clone(), keep, window, cx);
                            }
                            this.focus_active(window, cx);
                        });
                    };
                    let why = "These passwords come from another computer. Enter their master password to save this one.";
                    unlock::ask(why, &keeper, then, window, cx);
                }
                error => {
                    let why = format!("The password was not saved: {error}");
                    window.push_notification(Notification::warning(why), cx);
                }
            });
        })
        .detach();
    }

    /// Its question was answered, or is another one now.
    pub(super) fn withdraw(
        &mut self,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, dialog)) = self.asking.take_if(|(asking, _)| asking == connection) {
            window.close_dialog_by_id(dialog, cx);
        }
    }

    /// Who stands between here and there.
    pub fn between(&self, connection: &Connection, cx: &App) -> Option<SharedString> {
        let host = self.host(connection.host()?, cx)?;
        let network = &host.options.network;
        match (&network.through, &network.proxy) {
            (Some(Through::Host(id)), _) => Some(self.host(*id, cx)?.name.clone().into()),
            (Some(Through::Address(address)), _) => Some(address.to_string().into()),
            (None, Some(proxy)) => Some(format!("proxy {}", proxy.address.host).into()),
            (None, None) => None,
        }
    }

    /// Once for every loss, and only when the user looks elsewhere.
    /// A light for the tab in sight when the server has let the user in.
    pub(super) fn greet(&mut self, connection: &Entity<Connection>, cx: &mut Context<Self>) {
        let one = connection.read(cx);
        let (works, round) = (one.works(), one.round());
        let is_new = works && self.greeted.insert(connection.entity_id(), round) != Some(round);
        if is_new && self.is_in_sight(connection, cx) {
            effects::play(Cue::Connected(effects::place(Spot::Server)), cx);
        }
    }

    pub(super) fn tell_of_loss(
        &mut self,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, one) = (connection.entity_id(), connection.read(cx));
        if one.works() {
            self.lost.remove(&id);
        }
        if !one.is_lost() || !self.lost.insert(id) {
            return;
        }
        let broken = one.host();
        let host = broken.and_then(|id| self.host(id, cx));
        let wants = host.is_some_and(|host| host.options.bookmark.tells_of_loss);
        let tab = self.tabs.get(self.active).filter(|_| !self.is_start);
        let in_sight = tab.is_some_and(|tab| {
            let mut panes = tab.panes.iter().enumerate();
            panes.any(|(ix, pane)| tab.shows(ix) && pane.connection(cx) == Some(connection))
        });
        if wants && !(in_sight && window.is_window_active()) {
            let text = format!("{}: connection lost", one.name());
            window.push_notification(Notification::warning(text).autohide(false), cx);
        }
        self.keeping.broken.extend(broken);
        effects::play(Cue::Lost, cx);
    }

    /// What it asks about the secret that has just worked, and how to say never.
    pub(super) fn offered(
        &self,
        connection: &Connection,
        cx: &App,
    ) -> Option<(String, &'static str)> {
        let offer = connection.offer()?;
        let rules = self.keeper.read(cx).rules();
        let (what, never) = match &offer.entry {
            Entry::Password { user, host, port } => {
                // It may be that of a server in between, or of a proxy.
                let place = if offer.entry.is_at(connection.address()) {
                    connection.name().to_string()
                } else if *port == 22 {
                    host.clone()
                } else {
                    format!("{host}:{port}")
                };
                (
                    format!("password for {user} on {place}"),
                    "Never for this server",
                )
            }
            Entry::Root { user, .. } => (
                format!("password of {user} for sudo"),
                "Never for this server",
            ),
            Entry::Passphrase { file } => {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                (format!("passphrase of {name}"), "Never for this key")
            }
            Entry::Credential(id) => {
                let one = rules.credential(*id);
                let name = one.map_or("", |one| &one.name);
                let what = match one.map(|one| &one.with) {
                    Some(With::Key(_)) => "passphrase",
                    _ => "password",
                };
                (format!("{what} of {name}"), "Never")
            }
        };
        let said = if offer.is_newer {
            format!("Replace the saved {what}?")
        } else {
            format!("Save the {what}?")
        };
        Some((said, never))
    }

    /// The question about saving in the tab in sight.
    pub fn offer_text(&self, cx: &App) -> Option<String> {
        let connection = self.connection(cx)?.read(cx);
        self.offered(connection, cx).map(|(said, _)| said)
    }

    /// Whether the password that has just worked shall be saved.
    pub(super) fn render_offer(
        &self,
        connection: &Connection,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (said, never) = self.offered(connection, cx)?;
        let button = |id: &'static str, label: &'static str, keep: Keep| {
            Button::new(id)
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| this.keep(keep, window, cx)))
        };
        let colors = cx.theme();
        let bar = h_flex()
            .id("save offer")
            .test_support()
            .flex_none()
            .min_h(theme::LOST_HEIGHT)
            .py_1()
            .pl(theme::TERMINAL_EDGE)
            .pr(theme::TERMINAL_EDGE)
            .gap_x_3()
            // Beside wide files the buttons go below the words.
            .flex_wrap()
            .bg(colors.muted)
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex_1()
                    .min_w(theme::NAME_LEAST)
                    .truncate()
                    .child(said),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(button("never save", never, Keep::Never).ghost())
                    .child(button("not now", "Not now", Keep::NotNow).ghost())
                    .child(button("save it", "Save", Keep::Yes).primary()),
            );
        Some(bar.into_any_element())
    }

    /// What happened to the connection, and what can be done about it.
    pub(super) fn render_lost(&self, tab: &Tab, cx: &Context<Self>) -> Option<AnyElement> {
        let connection = tab.connection(cx)?;
        let had_files = |files: &Entity<FilePanel>| files.read(cx).path().is_some();
        let was_there = match (&tab.local, &tab.files) {
            (Some(_), Some(files)) => had_files(files),
            _ => *tab.terminal.read(cx).state() == State::Lost,
        };
        let is_expected = connection.read(cx).is_expected();
        let (id, title, said, again) = match connection.read(cx).status() {
            Status::Asks { question, .. } if !is_expected => {
                return Some(
                    self.render_waiting(question, was_there, connection, cx)
                        .into_any_element(),
                );
            }
            Status::Lost { reason, next } => {
                let seconds = seconds_until(*next);
                let said = format!("{reason}. Trying again in {seconds} s.");
                let title = match tab.terminal.read(cx).kept() {
                    Some(_) => "Connection lost. Your programs go on",
                    None => "Connection lost",
                };
                ("connection lost", title, said, "Reconnect now")
            }
            Status::Refused { reason } => {
                let said = format!("{reason}.");
                ("not connected", "Not connected", said, "Try again")
            }
            Status::Closed if connection.read(cx).is_asleep() => (
                "not connected",
                "Not connected yet",
                String::new(),
                "Connect",
            ),
            Status::Closed => ("not connected", "Not connected", String::new(), "Try again"),
            Status::Connecting | Status::SigningIn | Status::Asks { .. } if was_there => {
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
    pub(super) fn render_waiting(
        &self,
        question: &Question,
        was_there: bool,
        connection: &Entity<Connection>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, said, label) = match question {
            Question::Unencrypted { did_encrypt } => (
                "look at the encryption",
                if *did_encrypt {
                    "The server does not encrypt any more."
                } else {
                    "The server cannot encrypt."
                },
                "Look at it",
            ),
            Question::NewCertificate(_) => (
                "look at the certificate",
                "Windows does not trust the certificate of the server.",
                "Look at the certificate",
            ),
            Question::ChangedCertificate { .. } => (
                "look at the certificate",
                "The server shows another certificate than before.",
                "Look at the certificate",
            ),
            Question::NewKey { .. } if !was_there => (
                "look at the key",
                "RMote does not know this server yet.",
                "Look at the key",
            ),
            Question::NewKey { .. } | Question::ChangedKey { .. } => (
                "look at the key",
                "The server shows another key than before.",
                "Look at the key",
            ),
            Question::Unlock { .. } => (
                "unlock",
                "Your saved passwords come from another computer.",
                "Unlock",
            ),
            Question::User { .. }
            | Question::Password { .. }
            | Question::Passphrase { .. }
            | Question::Server { .. } => ("sign in", "The server asks who you are.", "Sign in"),
        };
        let (strip, title) = if was_there {
            ("connection lost", "Connection lost")
        } else {
            ("not connected", "Not connected yet")
        };
        let connection = connection.clone();
        self.strip(strip, title, said.to_owned(), cx).child(
            Button::new(id)
                .primary()
                .label(label)
                .on_click(move |_, _, cx| connection.update(cx, Connection::expect)),
        )
    }

    pub(super) fn strip(
        &self,
        id: &'static str,
        title: &'static str,
        said: String,
        cx: &Context<Self>,
    ) -> impl IntoElement + gpui_kit::ParentElement + gpui_kit::prelude::FluentBuilder + use<> {
        let colors = cx.theme();
        let ix = self.active;
        // Nothing went wrong with a tab that only waits for its first connection.
        let connection = self.tabs.get(ix).and_then(|tab| tab.connection(cx));
        let is_fine = connection.is_some_and(|connection| {
            let (connection, was_there) = (connection.read(cx), id == "connection lost");
            connection.is_asleep() || connection.question().is_some() && !was_there
        });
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
                    .when(!is_fine, |title| title.text_color(colors.danger))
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
}
