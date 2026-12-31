//! The tabs: opening them, going from one to another, and how they look.

use super::*;

impl Workspace {
    /// Also which of its panes.
    pub(super) fn tab_of(&self, id: u64, cx: &App) -> Option<(usize, usize)> {
        let active = self.tabs.get(self.active);
        if active.is_some_and(|tab| tab.host(cx) == Some(id)) {
            return Some((self.active, active?.active));
        }
        let pane = self.panes().find(|pane| pane.host(cx) == Some(id))?;
        self.find_pane(&pane.terminal)
    }

    pub(crate) fn host_in_sight(&self, cx: &App) -> Option<u64> {
        if self.is_on_start() {
            return None;
        }
        self.tabs.get(self.active)?.host(cx)
    }

    /// Whether a shell of this computer with this name is open.
    pub(crate) fn runs(&self, name: &str, cx: &App) -> bool {
        self.panes().any(|tab| {
            let is_open = *tab.terminal.read(cx).state() == State::Runs;
            let is_plain = tab.connection(cx).is_none() && tab.system.is_none();
            is_open && is_plain && tab.name == name
        })
    }

    pub(crate) fn duplicate_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_tab() {
            self.duplicate(self.active, window, cx);
        }
    }

    pub(crate) fn leave_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.activate(self.active, window, cx);
        }
    }

    pub(crate) fn name_of_tab(&self, cx: &App) -> SharedString {
        let tab = self.tabs.get(self.active);
        let connection = tab.and_then(|tab| tab.connection(cx));
        let own = tab.map(|tab| tab.name.clone()).unwrap_or_default();
        connection.map_or(own, |one| one.read(cx).name())
    }

    pub fn open(&mut self, program: Program, window: &mut Window, cx: &mut Context<Self>) {
        self.open_source(Source::Program(program), window, cx);
    }

    /// One more tab like this one. On a server it needs no second sign-in.
    pub(super) fn duplicate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(ix) {
            let (source, system) = (tab.terminal.read(cx).source().clone(), tab.system);
            self.add_tab(source, system, window, cx);
            self.activate(self.tabs.len() - 1, window, cx);
        }
    }

    pub(super) fn open_source(
        &mut self,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_tab(source, None, window, cx);
        self.activate(self.tabs.len() - 1, window, cx);
    }

    pub(super) fn add_tab(
        &mut self,
        source: Source,
        system: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.new_pane(source, system, window, cx);
        self.tabs.push(Tab::new(pane));
    }

    pub(super) fn new_pane(
        &mut self,
        source: Source,
        system: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        let begin_with = self.begin_with.take();
        let id = match &source {
            Source::Program(_) => system,
            Source::Server(connection) => connection.read(cx).host(),
        };
        let host = id.and_then(|id| self.host(id, cx));
        let is_sftp = host.is_some_and(|host| host.what == What::Sftp)
            || matches!(&source, Source::Server(one) if one.read(cx).ftp().is_some());
        let mut local = None;
        let options = host.map(|host| host.options.terminal.clone());
        let system_name = host
            .filter(|_| system.is_some())
            .map(|host| host.name.clone());
        let mut subscriptions = Vec::new();
        let mut files = None;
        let name = match &source {
            Source::Program(program) => system_name.unwrap_or(program.name.clone()).into(),
            Source::Server(connection) => {
                subscriptions.push(cx.observe(connection, |_, _, cx| cx.notify()));
                subscriptions.push(cx.subscribe(connection, |_, connection, arrived, cx| {
                    let Arrived { direction, name } = arrived;
                    let (is_down, name) = (*direction == Direction::Down, name.clone());
                    cx.spawn(async move |this, cx| {
                        // A small file is there before its row was drawn once.
                        cx.background_executor().timer(motion::BEAT * 2).await;
                        let _ = this.update(cx, |this, cx| {
                            if this.is_in_sight(&connection, cx) {
                                let ends = this.ends_of_transfers(&name, cx);
                                let [from, to] = if is_down { ends } else { [ends[1], ends[0]] };
                                effects::play(Cue::Arrived(from, to), cx);
                            }
                        });
                    })
                    .detach();
                }));
                subscriptions.push(cx.subscribe_in(
                    connection,
                    window,
                    |this, connection, _: &StatusChanged, window, cx| {
                        this.greet(connection, cx);
                        this.raise_when_wanted(connection, window, cx);
                        this.withdraw(connection, window, cx);
                        this.tell_of_loss(connection, window, cx);
                        this.look_for_sessions(connection, window, cx);
                        this.ask(window, cx);
                        this.share_the_vault(cx);
                    },
                ));
                let mut others = self.panes();
                let other = others.find(|tab| tab.connection(cx) == Some(connection));
                // Another tab on this server stays what it is, also when the list says something new.
                let is_sftp = other.map_or(is_sftp, |tab| tab.local.is_some());
                let is_sftp = is_sftp && begin_with.is_none();
                local = other.and_then(|tab| tab.local.clone()).filter(|_| is_sftp);
                let panel = other.and_then(|tab| tab.files.clone()).unwrap_or_else(|| {
                    let wants = connection.read(cx).options().shows_files;
                    let is_shown = is_sftp || (self.shows_files() && wants);
                    let connection = connection.clone();
                    let downloads = self.downloads.clone();
                    let source = Source::Server(connection.clone());
                    let panel =
                        cx.new(|cx| FilePanel::new(connection, downloads, is_shown, window, cx));
                    // Once, however many tabs share it.
                    let wants_shell =
                        move |this: &mut Self,
                              _: &Entity<FilePanel>,
                              wanted: &OpenShell,
                              window: &mut Window,
                              cx: &mut Context<Self>| {
                            this.begin_with = wanted.0.command_to_go();
                            this.open_source(source.clone(), window, cx);
                        };
                    cx.subscribe_in(&panel, window, wants_shell).detach();
                    let wants_root = |this: &mut Self,
                                      panel: &Entity<FilePanel>,
                                      wish: &RootWish,
                                      window: &mut Window,
                                      cx: &mut Context<Self>| {
                        let connection = panel.read(cx).connection.clone();
                        match wish {
                            RootWish::Raise => this.raise_rights(&connection, window, cx),
                            RootWish::Never => this.never_offer_root(&connection, cx),
                        }
                    };
                    cx.subscribe_in(&panel, window, wants_root).detach();
                    panel
                });
                subscriptions.push(cx.subscribe_in(
                    &panel,
                    window,
                    |this, _, _: &Leave, window, cx| {
                        this.focus_active(window, cx);
                    },
                ));
                if is_sftp && local.is_none() {
                    let (server, folder) = (panel.clone(), self.downloads.read(cx).0.clone());
                    let here = cx.new(|cx| LocalFiles::new(folder, server, window, cx));
                    panel.update(cx, |panel, _| panel.beside = Some(here.downgrade()));
                    local = Some(here);
                }
                if let Some(local) = &local {
                    subscriptions.push(cx.observe(local, |_, _, cx| cx.notify()));
                    subscriptions.push(cx.observe(&panel, |_, _, cx| cx.notify()));
                }
                files = Some(panel);
                SharedString::default()
            }
        };
        let terminal = cx.new(|cx| {
            let mut terminal = Terminal::start(source, options.unwrap_or_default(), cx);
            terminal.begin_with(begin_with);
            terminal
        });
        let view = cx.new(|cx| TerminalView::new(terminal.clone(), window, cx));
        subscriptions.push(cx.subscribe_in(&view, window, Self::open_path));
        subscriptions.push(cx.subscribe_in(
            &view,
            window,
            |this, _, SaveSnippet(command), window, cx| {
                this.show_snippets(Some(command.clone()), window, cx);
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &view,
            window,
            |this, view, Handed(typed), window, cx| {
                let terminal = view.read(cx).terminal().clone();
                this.hand_on(&terminal, typed.clone(), window, cx);
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &terminal,
            window,
            |this, terminal, event, window, cx| match event {
                TerminalEvent::Title | TerminalEvent::Size => cx.notify(),
                TerminalEvent::State => {
                    this.follow_together(window, cx);
                    cx.notify();
                }
                TerminalEvent::Folder(path) => {
                    this.follow_shell(terminal, path, window, cx);
                    // It stands above a pane.
                    cx.notify();
                }
                TerminalEvent::Advice(what) => {
                    // Once for every server is enough.
                    let host = match terminal.read(cx).source() {
                        Source::Server(connection) => connection.read(cx).host(),
                        Source::Program(_) => None,
                    };
                    if this.advised.insert(host) {
                        window.push_notification(Notification::info(what.clone()), cx);
                    }
                }
                TerminalEvent::Trouble(why) => {
                    window.push_notification(Notification::warning(why.clone()), cx);
                }
                TerminalEvent::Arrived(Some(seen)) => {
                    let Source::Server(connection) = terminal.read(cx).source() else {
                        return;
                    };
                    let address = connection.read(cx).address().clone();
                    let saw = Change::Saw(address, seen.clone());
                    this.library
                        .update(cx, |library, cx| library.change(saw, cx));
                }
                TerminalEvent::Finished(finished) => {
                    this.tell_of_end(terminal, finished, window, cx);
                }
                TerminalEvent::Back(lines) => this.say_back(terminal, *lines, cx),
                TerminalEvent::NotKept(why) => this.say_not_kept(terminal, why, window, cx),
                TerminalEvent::Copy(_) | TerminalEvent::Arrived(None) => {}
            },
        ));
        self.next_pane += 1;
        Pane {
            id: self.next_pane,
            name,
            system,
            terminal,
            view,
            files,
            local,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn is_on_start(&self) -> bool {
        self.is_start || self.tabs.is_empty()
    }

    pub(crate) fn show_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_start = true;
        self.focus_active(window, cx);
        cx.defer_in(window, Self::focus_after_menu);
        cx.notify();
    }

    pub(super) fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = ix;
        self.is_start = false;
        if let Some(tab) = self.tabs.get_mut(ix) {
            tab.news = None;
        }
        self.scroll.scroll_to_item(ix);
        self.focus_active(window, cx);
        // A menu gives the focus back to where it was opened, after it has done what it was asked
        // for. That tab may be out of sight by now, or gone.
        cx.defer_in(window, Self::focus_after_menu);
        self.ask(window, cx);
        cx.notify();
    }

    /// To the tab so many places further, and around at the end.
    pub(super) fn step(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.activate((self.active + by) % self.tabs.len(), window, cx);
        }
    }

    /// How far the files of a tab are, from 0 to 1. `None` when nothing is on its way.
    pub fn progress(&self, ix: usize, cx: &App) -> Option<f32> {
        let mut panes = self.tabs.get(ix)?.panes.iter();
        panes.find_map(|pane| progress(pane.connection(cx)?.read(cx).transfers()))
    }

    pub fn waits_for_the_user(&self, ix: usize, cx: &App) -> bool {
        let mut panes = self.tabs.get(ix).into_iter().flat_map(|tab| &tab.panes);
        panes.any(|pane| {
            let connection = pane.connection(cx);
            connection.is_some_and(|one| one.read(cx).question().is_some())
        })
    }

    pub(super) fn render_tab(
        &self,
        ix: usize,
        tab: &Tab,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let is_active = ix == self.active && !self.is_on_start();
        let connection = tab.connection(cx).map(|connection| connection.read(cx));
        let host = tab.host(cx).and_then(|id| self.host(id, cx));
        let own = host.and_then(|host| host.options.bookmark.color);
        let (dot_color, shape) = self.dot_of(tab, cx);
        let name = tab.title(cx);
        let progress = self.progress(ix, cx);
        let waits = self.waits_for_the_user(ix, cx);
        let hears = tab
            .panes
            .iter()
            .any(|pane| self.is_together(&pane.terminal));
        let icon = if tab.local.is_some() {
            Some(IconName::FolderOpen)
        } else if connection.is_none() {
            Some(IconName::SquareTerminal)
        } else {
            None
        };
        let title = self.hint(ix, cx);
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
                    row.bg(colors.list_active).child(self.slider.target())
                } else {
                    row.text_color(colors.muted_foreground)
                        .hover(|row| row.bg(colors.list_hover))
                }
            })
            // A colour of its own is seen on every tab.
            .children(own.map(|own| {
                div()
                    .id(("tab colour", ix))
                    .test_support()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(theme::MARK_WIDTH)
                    .bg(theme::folder(Some(own)))
            }))
            .tooltip(move |window, cx| controls::hint(title.clone(), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| this.close(ix, window, cx)),
            )
            .children(progress.map(|part| {
                div()
                    .id(("tab progress", ix))
                    .test_support()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w(relative(part.max(0.02)))
                    .h(theme::MARK_WIDTH)
                    .bg(colors.primary)
            }))
            .child(dot(dot_color, shape))
            .children(icon.map(|icon| {
                Icon::new(icon)
                    .flex_none()
                    .size(theme::SMALL_ICON)
                    .text_color(colors.muted_foreground)
            }))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .children((tab.panes.len() > 1).then(|| {
                div()
                    .id(("panes of tab", ix))
                    .test_support()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(tab.panes.len().to_string())
            }))
            .children(tab.news.map(|is_well| {
                let color = if is_well {
                    theme::succeeded()
                } else {
                    theme::failed()
                };
                div()
                    .id(("tab news", ix))
                    .test_support()
                    .child(dot(color, Dot::Full))
            }))
            .children(hears.then(|| {
                Icon::new(IconName::RadioTower)
                    .flex_none()
                    .size(theme::SMALL_ICON)
                    .text_color(colors.warning)
            }))
            .children(waits.then(|| {
                Icon::new(IconName::CircleQuestionMark)
                    .flex_none()
                    .size(theme::SMALL_ICON)
                    .text_color(colors.warning)
            }))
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

    /// What a tab says of itself when the mouse stands on it.
    pub fn hint(&self, ix: usize, cx: &App) -> SharedString {
        let Some(tab) = self.tabs.get(ix) else {
            return SharedString::default();
        };
        let host = tab.host(cx).and_then(|id| self.host(id, cx));
        let bookmark = host.map(|host| &host.options.bookmark);
        let is_locked = bookmark.is_some_and(|bookmark| bookmark.locks_title);
        let title = tab.terminal.read(cx).title().filter(|_| !is_locked);
        let address = || {
            let connection = tab.connection(cx)?.read(cx);
            Some(connection.place().into())
        };
        let title = title.or_else(address).unwrap_or_else(|| tab.name.clone());
        match bookmark.map(|bookmark| bookmark.note.as_str()) {
            Some(note) if !note.is_empty() => format!("{title}\n{note}").into(),
            _ => title,
        }
    }

    pub(super) fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let programs = self.programs.clone();
        let mark = cx.theme().primary;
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
                    .relative()
                    .h_full()
                    .min_w_0()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .child(self.slider.mark(move |bounds, window| {
                        let line = gpui_kit::size(bounds.size.width, theme::MARK_WIDTH);
                        window.paint_quad(fill(Bounds::new(bounds.origin, line), mark));
                    }))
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
                                    .menu("Quick Connect", Box::new(QuickConnect))
                                    .menu("New Connection…", Box::new(NewConnection))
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
}
