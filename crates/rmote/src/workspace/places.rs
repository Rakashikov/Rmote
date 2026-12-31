//! What is remembered of the window until the next time.

use super::*;

impl Workspace {
    /// Servers wait for a click: nothing goes out by itself.
    pub(super) fn restore(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let mut active = 0;
        let tabs = whole_tabs(place.tabs, &place.splits, &place.kept);
        for (ix, tab) in tabs.into_iter().enumerate() {
            let before = self.tabs.len();
            self.reopen(tab, window, cx);
            if self.tabs.len() > before && ix <= place.active {
                active = before;
            }
        }
        if !self.tabs.is_empty() {
            self.activate(active, window, cx);
        }
    }

    /// Also its number, when it is a system on this computer.
    pub(super) fn source_of(
        &self,
        tab: TabPlace,
        is_asleep: bool,
        cx: &mut Context<Self>,
    ) -> Option<(Source, Option<u64>)> {
        // Tabs of one server share a connection, as they did before.
        if is_asleep {
            let mut panes = self.panes();
            let there = panes.find(|pane| pane.local.is_none() && self.place_of(pane, cx) == tab);
            if let Some(connection) = there.and_then(|pane| pane.connection(cx)) {
                return Some((Source::Server(connection.clone()), None));
            }
        }
        let (address, host) = match tab {
            TabPlace::Shell(program) => return Some((Source::Program(program), None)),
            TabPlace::Host(id) => {
                let host = self.library.read(cx).hosts().host(id)?.clone();
                if let What::Wsl(wsl) = &host.what {
                    return Some((Source::Program(Program::wsl(wsl)), Some(id)));
                }
                (host.address.clone(), Some(host))
            }
            TabPlace::Address(address) => (address, None),
            TabPlace::Ftp(address, encryption) => {
                let what = What::Ftp(encryption);
                let name = address.host.clone();
                let host = Host {
                    what,
                    ..Host::new(name, address.clone())
                };
                (address, Some(host))
            }
        };
        let connection = self.connection_to(address, host, is_asleep, cx)?;
        Some((Source::Server(connection), None))
    }

    /// What opens it again.
    pub(super) fn place_of(&self, tab: &Pane, cx: &App) -> TabPlace {
        match tab.terminal.read(cx).source() {
            Source::Program(program) => {
                let hosts = self.library.read(cx).hosts();
                let system = tab.system.filter(|id| hosts.host(*id).is_some());
                system.map_or_else(|| TabPlace::Shell(program.clone()), TabPlace::Host)
            }
            Source::Server(connection) => {
                let connection = connection.read(cx);
                let hosts = self.library.read(cx).hosts();
                let host = connection.host().filter(|id| hosts.host(*id).is_some());
                host.map_or_else(
                    || {
                        let address = connection.address().clone();
                        match connection.ftp() {
                            Some(encryption) => TabPlace::Ftp(address, encryption),
                            None => TabPlace::Address(address),
                        }
                    },
                    TabPlace::Host,
                )
            }
        }
    }

    /// Where the user is now.
    pub(super) fn place(&self, cx: &App) -> Place {
        // Nothing before the first drawing.
        let sidebar = self.columns.read(cx).sizes().first().copied();
        let files = self.file_columns.read(cx).sizes().get(1).copied();
        Place {
            window: self.window_place,
            sidebar: sidebar.map(f32::from).or(self.place.sidebar),
            files_hidden: self.files_hidden,
            servers_hidden: self.servers_hidden,
            downloads: self.downloads.read(cx).0.clone(),
            files_width: files.map(f32::from).or(self.place.files_width),
            closed_folders: self.sidebar.read(cx).closed().clone(),
            tabs: self.tabs.iter().map(|tab| self.place_of(tab, cx)).collect(),
            splits: self.splits(cx),
            kept: kept_by(self.tabs.iter().map(|tab| &**tab), cx),
            active: self.active,
        }
    }

    /// Programs change their titles all the time. Once a second is enough.
    pub(super) fn remember_soon(&mut self, cx: &mut Context<Self>) {
        let Some(places) = self.places.clone().filter(|_| self.remembering.is_none()) else {
            return;
        };
        self.remembering = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let changed = this.update(cx, |this, cx| {
                    let changed = this.changed_place(cx);
                    if changed.is_none() {
                        // Lets go of this very task, so it must have nothing left to do.
                        this.remembering = None;
                    }
                    changed
                });
                let Ok(Some(place)) = changed else {
                    return;
                };
                let places = places.clone();
                let writing = cx.background_executor().spawn(async move {
                    if let Err(error) = places.replace(&place) {
                        tracing::warn!(%error, "the open tabs were not remembered");
                    }
                });
                writing.await;
            }
        }));
    }

    pub(super) fn changed_place(&mut self, cx: &App) -> Option<Place> {
        let place = self.place(cx);
        (place != self.place).then(|| {
            self.place = place.clone();
            place
        })
    }

    /// The program ends, so this has to wait for the disk.
    pub(super) fn remember_now(&mut self, cx: &App) {
        self.remembering = None;
        // The tabs may be on a server that was added just now.
        self.library.read(cx).write_now();
        remembering::write_now(cx);
        let place = self.changed_place(cx);
        if let Some(places) = self.places.take() {
            let written = places.replace(place.as_ref().unwrap_or(&self.place));
            if let Err(error) = written {
                tracing::warn!(%error, "the open tabs were not remembered");
            }
        }
    }
}
