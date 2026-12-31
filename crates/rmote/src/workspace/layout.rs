//! The parts of the window, and how they share it.

use super::*;

/// A panel that takes all of its place is drawn anew only when something in it has changed, and not
/// with every letter in the terminal.
pub(super) fn whole() -> StyleRefinement {
    StyleRefinement::default().size_full()
}

impl Workspace {
    /// Without them, too little of the terminal would be left.
    pub(crate) fn has_room_for_files(&self, window: &Window) -> bool {
        let servers = if self.servers_hidden {
            self.sidebar_width
        } else {
            gpui_kit::Pixels::ZERO
        };
        window.viewport_size().width + servers >= theme::WORDS_WIDTH
    }

    pub(crate) fn shows_files(&self) -> bool {
        !self.files_hidden
    }

    /// Files alone are always in sight.
    pub(crate) fn can_hide_files(&self, cx: &App) -> bool {
        let tab = self.tabs.get(self.active);
        self.is_remote(cx) && tab.is_some_and(|tab| tab.local.is_none())
    }

    pub(super) fn files_in_sight(&self, cx: &App) -> Option<&Entity<FilePanel>> {
        let connection = self.connection(cx);
        let wants = connection.is_none_or(|one| one.read(cx).options().shows_files);
        let is_beside = self.tabs.get(self.active)?.local.is_none();
        self.file_panel(cx)
            .filter(|_| is_beside && self.shows_files() && wants)
    }

    pub(crate) fn toggle_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tabs.get(self.active);
        // Files are all that such a tab has.
        if self.file_panel(cx).is_none() || tab.is_some_and(|tab| tab.local.is_some()) {
            return;
        }
        self.files_hidden = !self.files_hidden;
        self.show_files(window, cx);
        // The panel may have had the keys.
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Somebody has clicked on a path in a terminal.
    pub(super) fn open_path(
        &mut self,
        view: &Entity<TerminalView>,
        wanted: &OpenPath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.panes().find(|pane| pane.view == *view);
        let Some(pane) = pane else {
            return;
        };
        let connection = pane.connection(cx);
        let wants = connection.is_some_and(|one| one.read(cx).options().shows_files);
        let panel = pane.files.clone().filter(|_| wants);
        let Some(panel) = panel else {
            let why = "The files of this server are switched off in its settings.";
            window.push_notification(Notification::info(why), cx);
            return;
        };
        if self.files_hidden {
            self.files_hidden = false;
            self.show_files(window, cx);
        }
        panel.update(cx, |panel, cx| panel.reveal(wanted, window, cx));
        cx.notify();
    }

    /// Nobody asks a server for files that nobody sees.
    pub(super) fn show_files(&self, window: &mut Window, cx: &mut Context<Self>) {
        for tab in self.panes() {
            let connection = tab.connection(cx);
            let wants = connection.is_some_and(|one| one.read(cx).options().shows_files);
            if let Some(panel) = tab.files.clone() {
                let is_shown = tab.local.is_some() || (self.shows_files() && wants);
                panel.update(cx, |panel, cx| panel.show(is_shown, window, cx));
            }
        }
    }

    pub(super) fn render_active(
        &self,
        tab: &Tab,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(connection) = tab.connection(cx) else {
            return self.render_panes(tab, cx);
        };
        v_flex()
            .size_full()
            .child(wire(
                connection.read(cx),
                self.color_of(connection.read(cx), cx),
                self.between(connection.read(cx), cx),
                window,
                cx,
            ))
            .children(self.render_lost(tab, cx))
            .children(self.render_offer(connection.read(cx), cx))
            .children(self.render_back(&tab.terminal, cx))
            .children(self.render_wish_to_keep(tab, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .map(|middle| match (&tab.local, &tab.files) {
                        (Some(local), Some(files)) => {
                            middle.child(self.render_both(local, files, cx))
                        }
                        _ => middle.child(self.render_panes(tab, cx)),
                    }),
            )
            .children(self.statistics_bar(cx))
            .into_any_element()
    }

    /// The server and this computer, as places in the window. With the files of both sides in sight
    /// these are the rows of the file.
    pub(super) fn ends_of_transfers(&self, name: &str, cx: &App) -> [Option<Point<Pixels>>; 2] {
        let tab = self.tabs.get(self.active);
        match tab.map(|tab| (&tab.files, &tab.local)) {
            Some((Some(files), Some(local))) => {
                [files.read(cx).place_of(name), local.read(cx).place_of(name)]
            }
            _ => [Spot::Server, Spot::Transfers].map(effects::place),
        }
    }

    /// This computer, the server, and what goes between them.
    pub(super) fn render_both(
        &self,
        local: &Entity<LocalFiles>,
        files: &Entity<FilePanel>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let can_send = local.read(cx).can_send(cx);
        let server = files.read(cx);
        let has_picked = !server.picked().is_empty() && server.connection.read(cx).works();
        let can_fetch = has_picked && local.read(cx).path().is_some();
        let (from, to) = (local.clone(), files.clone());
        h_flex()
            .size_full()
            .items_stretch()
            .child(div().flex_1().min_w_0().child(local.clone()))
            .child(
                v_flex()
                    .flex_none()
                    .justify_center()
                    .gap_2()
                    .px_1()
                    .border_l_1()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(
                        answering(
                            "send",
                            IconName::ArrowRight,
                            controls::icon("send")
                                .tooltip("Upload what is picked on this computer")
                                .disabled(!can_send),
                        )
                        .on_click(move |_, window, cx| {
                            from.update(cx, |local, cx| local.send(window, cx));
                        }),
                    )
                    .child(
                        answering(
                            "fetch",
                            IconName::ArrowLeft,
                            controls::icon("fetch")
                                .tooltip("Download what is picked on the server")
                                .disabled(!can_fetch),
                        )
                        .on_click(move |_, window, cx| {
                            to.update(cx, |files, cx| files.download(false, window, cx));
                        }),
                    ),
            )
            .child(div().flex_1().min_w_0().child(files.clone()))
    }

    /// What goes on everywhere.
    pub fn summary(&self, cx: &App) -> String {
        let connections = self.ended_by(&End::Window, cx);
        let works = |connection: &&Entity<Connection>| connection.read(cx).works();
        let count = |count: usize, one: &str, more: &str| match count {
            0 => None,
            1 => Some(format!("1 {one}")),
            count => Some(format!("{count} {more}")),
        };
        let connected = connections.iter().filter(works).count();
        let parts = [
            count(connected, "server connected", "servers connected"),
            count(
                unfinished(&connections, cx),
                "transfer running",
                "transfers running",
            ),
        ];
        let speed: u64 = connections
            .iter()
            .flat_map(|one| one.read(cx).transfers())
            .map(|one| match one.state {
                rmote_core::State::Runs { per_second, .. } => per_second,
                _ => 0,
            })
            .sum();
        let speed = (speed > 0).then(|| format!("{}/s", bytes(speed)));
        let parts = parts.into_iter().chain([speed]);
        parts.flatten().collect::<Vec<_>>().join(", ")
    }

    pub(super) fn render_status(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let said = match self.tabs.get(self.active) {
            Some(tab) if !self.is_start && tab.local.is_some() => {
                let is_ftp = tab
                    .connection(cx)
                    .is_some_and(|one| one.read(cx).ftp().is_some());
                let is_secret = tab.files.as_ref().and_then(|one| one.read(cx).is_secret());
                vec![match (is_ftp, is_secret) {
                    (false, _) => "SFTP".into(),
                    (true, Some(true)) => "FTPS".into(),
                    (true, _) => "FTP".into(),
                }]
            }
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
        let left = div()
            .id("status")
            .test_support()
            .text_size(theme::SMALL_TEXT)
            .text_color(cx.theme().muted_foreground)
            .child(self.summary(cx));
        StatusBar::new().left(left).right(
            h_flex()
                .gap_4()
                .text_size(theme::SMALL_TEXT)
                .text_color(cx.theme().muted_foreground)
                .children(said),
        )
    }
}
