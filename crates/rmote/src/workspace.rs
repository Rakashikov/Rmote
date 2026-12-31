//! The window: its title bar, one tab for every shell, and the status bar.

use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, EntityId,
    FocusHandle, Focusable, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Subscription, Task,
    TestSupportExt as _, Window, WindowBounds, WindowOptions,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _, TitleBar, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogId,
        h_flex,
        input::{InputEvent, InputState},
        menu::{AppMenuBar, ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        resizable::{ResizableState, h_resizable, resizable_panel},
        status_bar::StatusBar,
        v_flex,
    },
    div, fill,
    prelude::FluentBuilder as _,
    relative,
};
use rmote_core::{
    Address, Answer, Certificates, Change, Direction, Entry, FtpSettings, Host, Keep, Offer,
    Program, Question, Recent, Settings, Status, Store, Through, Vault, VaultError, What, With,
};

use rmote_terminal::Link;

use crate::{
    actions::{
        CONTEXT, ClosePane, CloseTab, Duplicate, NewConnection, NewTab, NextTab, PreviousTab,
        QuickConnect, Quit, Reach, ShowPalette, ShowPasswords, ShowSettings, ToggleFiles,
    },
    answer::answering,
    block_view::{ended_with, lasts},
    completion_list::Sight,
    connection::{Arrived, Connection, StatusChanged, seconds_until},
    controls::{self, Dot, dot},
    effects::{self, Backdrop, Cue, Effects, Spot},
    file_panel::{FilePanel, Leave, OpenShell, RootWish, bytes},
    file_questions::{self, Stop},
    intro::Intro,
    keeper::{self, Keeper},
    library::{Kept, Library, NotWritten},
    local_files::LocalFiles,
    logo::logo,
    motion::{self, Entrance, Motion, Slider},
    passwords_window::PasswordsWindow,
    place::{Place, TabPlace, WindowPlace},
    questions, raise_dialog, remembering,
    server_list::ServerList,
    session_dialog, settings,
    settings_window::{self, Section},
    sidebar::{Folded, Sidebar, Wish},
    sidebar_questions, snippets,
    terminal::{Finished, Source, State, Terminal, TerminalEvent},
    terminal_view::{Handed, OpenPath, SaveSnippet, TerminalView},
    theme,
    transfer_list::{Downloads, progress, unfinished},
    unlock,
    wire::wire,
};

mod commands;
mod how_it_works;
mod keeping;
mod panes;
mod together;

use together::Together;

use panes::{Tab, WholeTab, kept_by, whole_tabs};

pub struct Workspace {
    menu_bar: Entity<AppMenuBar>,
    reach: Reach,
    /// Where RMote keeps its files.
    folder: Option<PathBuf>,
    /// The last tabs that were closed.
    closed: Vec<WholeTab>,
    servers_hidden: bool,
    /// Has the keys beside the field of the start page.
    focus: FocusHandle,
    /// Where to find servers and keys. `None` on a computer without a home folder.
    settings: Option<Settings>,
    library: Entity<Library>,
    /// Servers that are open without being in the list.
    loose: Vec<Host>,
    /// The next tab is a terminal in this folder of its server.
    begin_with: Option<String>,
    /// Those that the user knows to be lost.
    lost: HashSet<EntityId>,
    /// Those that have had their light, and in which round.
    greeted: HashMap<EntityId, usize>,
    desktop: Option<PathBuf>,
    keeper: Entity<Keeper>,
    passwords: Option<AnyWindowHandle>,
    /// How the servers work, and the windows that show it.
    works: how_it_works::Works,
    sidebar: Entity<Sidebar>,
    /// The width of the sidebar.
    columns: Entity<ResizableState>,
    /// The width of the files.
    file_columns: Entity<ResizableState>,
    /// With which it begins.
    server_list: Entity<ServerList>,
    sidebar_width: Pixels,
    files_width: Pixels,
    /// The user does not want to see the files of servers.
    files_hidden: bool,
    /// Which sides were hidden before both were.
    sides: Option<(bool, bool)>,
    downloads: Entity<Downloads>,
    /// The question whether the transfers may stop is in sight.
    is_asking_to_stop: bool,
    /// Something ends when its files have arrived.
    ending: Option<Task<()>>,
    /// Servers of which the user knows what they are missing.
    advised: HashSet<Option<u64>>,
    /// `None` when nothing is remembered.
    places: Option<Store<Place>>,
    window_place: Option<WindowPlace>,
    /// As it was written last.
    place: Place,
    remembering: Option<Task<()>>,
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
    next_pane: u64,
    together: Together,
    keeping: keeping::Keeping,
    effects: Entity<Effects>,
    /// Behind the start page, and behind everything else.
    backdrops: [Entity<Backdrop>; 2],
    intro: Entity<Intro>,
    /// The start page comes into sight.
    arriving: Entrance<bool>,
    /// The mark of the tab in sight.
    slider: Slider,
    /// Draws again what moves by itself.
    _beating: Task<()>,
    /// With many tabs only some are in sight.
    scroll: ScrollHandle,
    /// What can be started here.
    programs: Vec<Program>,
    _subscriptions: Vec<Subscription>,
}

/// How often it looks whether the files have arrived.
const WAIT_FOR_FILES: Duration = Duration::from_millis(300);

/// What the user wants to be rid of.
#[derive(Clone)]
enum End {
    /// The last one ends with its tab.
    Pane(Entity<Terminal>),
    Tab(Entity<Terminal>),
    /// The tabs on it stay.
    Connection(Entity<Connection>),
    Window,
    Program,
}

/// What is not a transfer, and would be lost all the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AtStake {
    /// Files that are open in programs here.
    pub open: usize,
    /// Those of them with something that the server does not have.
    pub unsent: usize,
    /// Folders where the server copies, packs or deletes.
    pub at_work: usize,
}

impl AtStake {
    fn of(pane: &Pane, cx: &App) -> Self {
        let Some(files) = &pane.files else {
            return Self::default();
        };
        let files = files.read(cx);
        Self {
            open: files.edited(),
            unsent: files.unsent(),
            at_work: files.is_at_work().into(),
        }
    }
}

/// One terminal of a tab, or the files that are all there is in it.
struct Pane {
    /// By which its tab knows where it is.
    id: u64,
    /// Of a program. A server has its own.
    name: SharedString,
    /// Its number in the list, when it is a system on this computer.
    system: Option<u64>,
    terminal: Entity<Terminal>,
    view: Entity<TerminalView>,
    /// The files of its server.
    files: Option<Entity<FilePanel>>,
    /// Those of this computer. Only a tab without a terminal has them: it is never drawn, so no
    /// shell begins.
    local: Option<Entity<LocalFiles>>,
    _subscriptions: Vec<Subscription>,
}

impl Pane {
    /// Its number in the list.
    fn host(&self, cx: &App) -> Option<u64> {
        let connection = self.connection(cx);
        self.system
            .or_else(|| connection.and_then(|one| one.read(cx).host()))
    }

    /// What has its keys.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.local {
            Some(local) => local.focus_handle(cx),
            None => self.view.focus_handle(cx),
        }
    }

    pub fn connection<'a>(&self, cx: &'a App) -> Option<&'a Entity<Connection>> {
        match self.terminal.read(cx).source() {
            Source::Program(_) => None,
            Source::Server(connection) => Some(connection),
        }
    }
}

/// What a server of FTP needs beside everything else.
fn ftp_settings(what: &What, folder: Option<&Path>) -> Option<FtpSettings> {
    let What::Ftp(encryption) = what else {
        return None;
    };
    let folder = folder.unwrap_or(Path::new(""));
    Some(FtpSettings {
        encryption: *encryption,
        certificates: Certificates::new(folder.join("certificates.json")),
    })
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
        let (places, place) = (kept.places.clone(), kept.place.clone());
        settings::begin(kept.choices.clone(), kept.choices_store.clone(), cx);
        remembering::begin(kept.folder.as_deref(), cx);
        snippets::begin(kept.folder.as_deref(), cx);
        let kept_desktop = kept.desktop.clone();
        let kept_folder = kept.folder.clone();
        let vault = settings.as_ref().map(|settings| settings.vault.clone());
        let keys = settings.as_ref().map(|settings| settings.keys.clone());
        let vault = vault.unwrap_or_else(Vault::in_memory);
        let keeper = cx.new(|cx| Keeper::new(vault.clone(), cx));
        let library = cx.new(|cx| Library::new(kept, vault, cx));
        library
            .read(cx)
            .adopt_secrets(&keys.unwrap_or_default(), cx);
        let focus = cx.focus_handle();
        let address =
            cx.new(|cx| InputState::new(window, cx).placeholder("user@host or user@host:port"));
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
        let columns = cx.new(|_| ResizableState::default());
        let file_columns = cx.new(|_| ResizableState::default());
        let downloads = cx.new(|_| Downloads(place.downloads.clone()));
        let this = cx.entity();
        let itself = this.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let may_close = itself.update(cx, |this, cx| this.may_end(End::Window, window, cx));
            may_close.unwrap_or(true)
        });
        // Reaches the program, and not this view, when a dialog has the keys.
        let (itself, here) = (this.downgrade(), window.window_handle());
        App::on_action(cx, move |_: &Quit, cx| {
            let itself = itself.clone();
            cx.defer(move |cx| {
                let asked = here.update(cx, |_, window, cx| {
                    itself.update(cx, |this, cx| this.quit(window, cx))
                });
                if !matches!(asked, Ok(Ok(()))) {
                    cx.quit();
                }
            });
        });
        let sidebar = cx.new(|cx| Sidebar::new(library.clone(), &this, window, cx));
        let server_list = cx.new(|cx| ServerList::new(&this, window, cx));
        let subscriptions = vec![
            subscription,
            cx.subscribe_in(&server_list, window, |this, _, wish, window, cx| {
                this.fulfil(wish, window, cx);
            }),
            // Keys that go to a terminal count as well.
            cx.observe_keystrokes(|this, _, _, cx| {
                motion::touch(cx);
                this.intro.update(cx, Intro::skip);
            }),
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    motion::touch(cx);
                }
            }),
            // A small window at the bottom of the screen asks no server how it works.
            cx.observe_window_visibility(window, |this, _, window, cx| {
                this.follow_statistics(window, cx);
            }),
            cx.subscribe_in(&sidebar, window, |this, _, wish, window, cx| {
                this.fulfil(wish, window, cx);
            }),
            cx.subscribe(&sidebar, |this, _, _: &Folded, cx| this.remember_soon(cx)),
            cx.observe(&columns, |this, _, cx| this.remember_soon(cx)),
            cx.observe(&downloads, |this, _, cx| this.remember_soon(cx)),
            cx.observe(&file_columns, |this, _, cx| this.remember_soon(cx)),
            cx.observe_window_bounds(window, |this, window, cx| {
                if let Some(place) = WindowPlace::of(window, cx) {
                    this.window_place = Some(place);
                    this.remember_soon(cx);
                }
            }),
            cx.observe_self(Self::remember_soon),
            // The window can go alone, or with the whole program.
            cx.on_release(|this, cx| {
                this.remember_now(cx);
                if let Some(there) = this.passwords {
                    let _ = there.update(cx, |_, window, _| window.remove_window());
                }
            }),
            cx.on_app_quit(|this, cx| {
                this.remember_now(cx);
                async {}
            }),
            cx.observe_in(&library, window, |this, library, window, cx| {
                this.follow_the_list(&library, window, cx);
                cx.notify();
            }),
            cx.subscribe(&keeper, |this, _, _: &keeper::Changed, cx| {
                this.share_the_vault(cx)
            }),
            cx.subscribe_in(&library, window, |_, _, NotWritten(why), window, cx| {
                window.push_notification(Notification::warning(why.clone()), cx);
            }),
        ];
        let beating = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(motion::BEAT).await;
                let beaten = this.update(cx, |this: &mut Self, cx| {
                    if this.is_moving(cx) && motion::is_awake(cx) {
                        if this.is_on_start() {
                            this.backdrops[0].update(cx, Backdrop::drift);
                        } else if motion::level(cx) == Motion::Wild {
                            this.backdrops[1].update(cx, Backdrop::drift);
                        }
                        cx.notify();
                    }
                });
                if beaten.is_err() {
                    return;
                }
            }
        });
        let mut this = Self {
            menu_bar: AppMenuBar::new(cx),
            reach: Reach::default(),
            folder: kept_folder,
            closed: Vec::new(),
            servers_hidden: place.servers_hidden,
            focus,
            settings,
            library,
            loose: Vec::new(),
            begin_with: None,
            lost: HashSet::new(),
            greeted: HashMap::new(),
            desktop: kept_desktop,
            keeper,
            passwords: None,
            works: how_it_works::Works::default(),
            sidebar,
            server_list,
            columns,
            file_columns,
            places,
            sidebar_width: theme::sidebar_width(place.sidebar),
            files_width: theme::files_width(place.files_width),
            files_hidden: place.files_hidden,
            sides: None,
            downloads,
            is_asking_to_stop: false,
            ending: None,
            advised: HashSet::new(),
            window_place: place.window,
            place: place.clone(),
            remembering: None,
            address,
            typed: SharedString::default(),
            complaint: None,
            is_start: false,
            asking: None,
            tabs: Vec::new(),
            active: 0,
            next_pane: 0,
            together: Together::default(),
            keeping: keeping::Keeping::default(),
            effects: Effects::install(cx),
            backdrops: [true, false].map(|is_on_start| Backdrop::new(is_on_start, cx)),
            intro: cx.new(|_| Intro::new()),
            arriving: Entrance::default(),
            slider: Slider::default(),
            _beating: beating,
            scroll: ScrollHandle::new(),
            programs: vec![Program::powershell()],
            _subscriptions: subscriptions,
        };
        this.sidebar.update(cx, |sidebar, cx| {
            sidebar.close_folders(place.closed_folders.clone(), cx);
        });
        if settings::get(cx).reopens {
            this.restore(place, window, cx);
        } else {
            this.closed = whole_tabs(place.tabs, &place.splits, &place.kept);
        }
        motion::touch(cx);
        this.focus_active(window, cx);
        this
    }

    /// Servers wait for a click: nothing goes out by itself.
    fn restore(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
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
    fn source_of(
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
    fn place_of(&self, tab: &Pane, cx: &App) -> TabPlace {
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
    fn place(&self, cx: &App) -> Place {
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
    fn remember_soon(&mut self, cx: &mut Context<Self>) {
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

    fn changed_place(&mut self, cx: &App) -> Option<Place> {
        let place = self.place(cx);
        (place != self.place).then(|| {
            self.place = place.clone();
            place
        })
    }

    /// The program ends, so this has to wait for the disk.
    fn remember_now(&mut self, cx: &App) {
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

    /// The window with everything that is remembered for signing in.
    pub(crate) fn show_passwords(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(there) = self.passwords {
            let raised = there.update(cx, |_, window, _| window.activate_window());
            if raised.is_ok() {
                // Another window of RMote may have changed the list meanwhile.
                self.keeper.update(cx, |keeper, cx| keeper.look(cx));
                return;
            }
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, theme::passwords_size(), cx)),
            window_min_size: Some(theme::window_least()),
            ..TitleBar::window_options()
        };
        let (keeper, library) = (self.keeper.clone(), self.library.clone());
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("Passwords");
            cx.new(|cx| PasswordsWindow::new(keeper, library, window, cx))
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok((there, _)) = opening.await {
                let _ = this.update(cx, |this, _| this.passwords = Some(there));
            }
        })
        .detach();
    }

    pub(crate) fn show_settings(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings_of(Section::Appearance, window, cx);
    }

    pub(crate) fn show_settings_of(
        &self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (keeper, this) = (self.keeper.clone(), cx.entity().downgrade());
        window.defer(cx, move |window, cx| {
            settings_window::open(section, keeper, this, window, cx);
        });
    }

    /// The window of the passwords, while there is one.
    pub fn passwords(&self) -> Option<AnyWindowHandle> {
        self.passwords
    }

    pub fn library(&self) -> &Entity<Library> {
        &self.library
    }

    pub(crate) fn address(&self) -> &Entity<InputState> {
        &self.address
    }

    pub(crate) fn complaint(&self) -> Option<&SharedString> {
        self.complaint.as_ref()
    }

    pub(crate) fn programs(&self) -> &[Program] {
        &self.programs
    }

    /// Whether a tab is in sight.
    pub(crate) fn has_tab(&self) -> bool {
        !self.is_on_start()
    }

    pub(crate) fn is_remote(&self, cx: &App) -> bool {
        self.has_tab() && self.connection(cx).is_some()
    }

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

    /// Of the server of the tab in sight, also when they are hidden.
    pub fn file_panel(&self, _: &App) -> Option<&Entity<FilePanel>> {
        let tab = self.tabs.get(self.active).filter(|_| !self.is_start);
        tab?.files.as_ref()
    }

    /// Files alone are always in sight.
    pub(crate) fn can_hide_files(&self, cx: &App) -> bool {
        let tab = self.tabs.get(self.active);
        self.is_remote(cx) && tab.is_some_and(|tab| tab.local.is_none())
    }

    fn files_in_sight(&self, cx: &App) -> Option<&Entity<FilePanel>> {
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
    fn open_path(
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

    /// What is underlined under the mouse.
    pub fn link(&self, cx: &App) -> Option<Link> {
        self.tabs
            .get(self.active)?
            .view
            .read(cx)
            .lit_link(cx)
            .cloned()
    }

    /// Where a cell of the terminal is in the window.
    pub fn cell(&self, line: u16, column: u16, cx: &App) -> Option<Point<Pixels>> {
        self.tabs
            .get(self.active)?
            .view
            .read(cx)
            .middle(line, column)
    }

    /// Nobody asks a server for files that nobody sees.
    fn show_files(&self, window: &mut Window, cx: &mut Context<Self>) {
        for tab in self.panes() {
            let connection = tab.connection(cx);
            let wants = connection.is_some_and(|one| one.read(cx).options().shows_files);
            if let Some(panel) = tab.files.clone() {
                let is_shown = tab.local.is_some() || (self.shows_files() && wants);
                panel.update(cx, |panel, cx| panel.show(is_shown, window, cx));
            }
        }
    }

    pub(crate) fn add_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        session_dialog::add(None, &cx.entity(), window, cx);
    }

    /// What was chosen in the list of servers.
    fn fulfil(&mut self, wish: &Wish, window: &mut Window, cx: &mut Context<Self>) {
        let host = |id: &u64, cx: &App| self.library.read(cx).hosts().host(*id).cloned();
        match wish {
            Wish::Open(id) => self.open_host(*id, window, cx),
            Wish::OpenAnother(id) => match self.connection_of(*id, cx).cloned() {
                // It needs no second sign-in.
                Some(connection) if !connection.read(cx).is_over() => {
                    self.open_source(Source::Server(connection), window, cx);
                }
                _ => self.connect_host(*id, window, cx),
            },
            Wish::Tunnels(id) => {
                if let Some(connection) = self.connection_for_tunnels(*id, cx) {
                    self.show_tunnels_of(connection, window, cx);
                }
            }
            Wish::Statistics(id) => {
                if let Some(connection) = self.connection_of(*id, cx).cloned() {
                    self.show_statistics_of(&connection, None, window, cx);
                }
            }
            Wish::Reconnect(id) => {
                if let Some(connection) = self.connection_of(*id, cx).cloned() {
                    connection.update(cx, Connection::restart);
                }
            }
            Wish::Disconnect(id) => {
                if let Some(connection) = self.connection_of(*id, cx).cloned() {
                    self.disconnect_from(connection, window, cx);
                }
            }
            Wish::Shortcut(id) => {
                if let Some(host) = host(id, cx) {
                    self.make_shortcut(&host, window, cx);
                }
            }
            Wish::Start(program) => self.open(program.clone(), window, cx),
            Wish::Add => self.add_host(window, cx),
            Wish::Edit(id) => {
                if let Some(host) = host(id, cx) {
                    session_dialog::edit(host, &cx.entity(), window, cx);
                }
            }
            Wish::Delete(id) => {
                if let Some(host) = host(id, cx) {
                    let library = self.library.clone();
                    sidebar_questions::delete(&host, &library, &cx.entity(), window, cx);
                }
            }
            Wish::RenameFolder(name) => {
                sidebar_questions::rename_folder(name.clone(), &cx.entity(), window, cx);
            }
            Wish::Leave => self.focus_active(window, cx),
        }
    }

    /// The files of this server become those of root.
    fn raise_rights(
        &mut self,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if connection.read(cx).ftp().is_some() {
            raise_dialog::over_ssh(connection, &cx.entity(), window, cx);
            return;
        }
        let (of, view) = (connection.clone(), cx.entity().downgrade());
        let attempt = move |raised, cx: &mut App| {
            let raising = of.update(cx, |it, cx| it.raise(raised, cx));
            let (view, of) = (view.clone(), of.clone());
            cx.spawn(async move |cx| {
                raising.await?;
                // The button above the files is enough from now on.
                let _ = view.update(cx, |this, cx| this.never_offer_root(&of, cx));
                Ok(())
            })
        };
        let why = "You can see and change every file on the server, through sudo. The terminal \
                   stays as it is.";
        raise_dialog::raise(connection, why, std::rc::Rc::new(attempt), window, cx);
    }

    /// Whoever came over SSH only for that is asked for nothing more, if the password fits.
    fn raise_when_wanted(
        &mut self,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_time =
            connection.update(cx, |it, _| it.works() && std::mem::take(&mut it.wants_root));
        if is_time {
            self.raise_rights(connection, window, cx);
        }
    }

    fn never_offer_root(&mut self, connection: &Entity<Connection>, cx: &mut Context<Self>) {
        let id = connection.read(cx).host();
        let host = id.and_then(|id| self.library.read(cx).hosts().host(id));
        if let Some(mut host) = host.filter(|host| host.options.ssh.offers_root).cloned() {
            host.options.ssh.offers_root = false;
            self.library
                .update(cx, |library, cx| library.change(Change::Put(host), cx));
        }
    }

    /// The same machine, as somebody who signs in over SSH. The files are those of root there.
    pub(crate) fn open_as_root(
        &mut self,
        name: &str,
        address: Address,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut host = Host::new(format!("{name} as root"), address);
        host.what = What::Sftp;
        self.open_new(host, window, cx);
        if let Some(connection) = self.connection(cx).cloned() {
            connection.update(cx, |it, _| it.wants_root = true);
        }
    }

    /// The one that is there, or one that never connects: only its tunnels are looked at.
    fn connection_for_tunnels(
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

    pub(crate) fn make_shortcut(&self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        let (folder, name, id) = (self.desktop.clone(), host.name.clone(), host.id);
        let making = cx.background_executor().spawn(async move {
            let unknown = || io::Error::other("Windows does not say where the desktop is");
            let folder = folder.ok_or_else(unknown)?;
            rmote_core::shortcut(&folder, &name, &std::env::current_exe()?, id)
        });
        cx.spawn_in(window, async move |_, cx| {
            let made = making.await;
            let _ = cx.update(|window, cx| {
                window.push_notification(
                    match made {
                        Ok(_) => Notification::success("The shortcut is on your desktop."),
                        Err(error) => {
                            Notification::warning(format!("There is no shortcut: {error}"))
                        }
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// A shortcut has asked for it.
    pub fn visit(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.library.read(cx).hosts().host(id).is_some() {
            self.connect_host(id, window, cx);
        } else {
            let text = "The server of this shortcut is not in the list any more.";
            window.push_notification(Notification::warning(text), cx);
        }
    }

    /// Once for every loss, and only when the user looks elsewhere.
    /// A light for the tab in sight when the server has let the user in.
    fn greet(&mut self, connection: &Entity<Connection>, cx: &mut Context<Self>) {
        let one = connection.read(cx);
        let (works, round) = (one.works(), one.round());
        let is_new = works && self.greeted.insert(connection.entity_id(), round) != Some(round);
        if is_new && self.is_in_sight(connection, cx) {
            effects::play(Cue::Connected(effects::place(Spot::Server)), cx);
        }
    }

    fn is_in_sight(&self, connection: &Entity<Connection>, cx: &App) -> bool {
        !self.is_start && self.connection(cx) == Some(connection)
    }

    /// A command that took its time is over, and the user is somewhere else.
    fn tell_of_end(
        &mut self,
        terminal: &Entity<Terminal>,
        finished: &Finished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((ix, pane)) = self.find_pane(terminal) else {
            return;
        };
        let is_active = window.is_window_active();
        let in_sight = !self.is_start && ix == self.active && self.tabs[ix].shows(pane);
        let long = settings::get(cx).tells_after;
        let is_long = long.is_some_and(|long| finished.lasted.as_secs() >= long.into());
        if !is_long || in_sight && is_active {
            return;
        }
        let is_well = finished.code.is_none_or(|code| code == 0);
        let tab = &mut self.tabs[ix];
        // The one in sight is seen as soon as the user comes back.
        tab.news = (!in_sight).then_some(is_well);
        let name = tab.panes[pane].title(cx);
        let took = lasts(finished.lasted).unwrap_or_default();
        let command = finished.command.lines().next().unwrap_or_default();
        let command: String = command.chars().take(60).collect();
        let text = match finished.code {
            Some(code @ 1..) => format!("{name}: {command}\n{}, {took}", ended_with(code)),
            _ => format!("{name}: {command}\nDone in {took}"),
        };
        let (view, terminal) = (cx.entity(), terminal.clone());
        let note = if is_well {
            Notification::success(text)
        } else {
            Notification::warning(text)
        };
        let note = note.on_click(move |_, window, cx| {
            view.update(cx, |this, cx| {
                if let Some((ix, pane)) = this.find_pane(&terminal) {
                    this.go_to(ix, pane, window, cx);
                }
            });
        });
        window.push_notification(note, cx);
        if !is_active {
            window.request_attention();
        }
        cx.notify();
    }

    fn tell_of_loss(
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

    /// Something lives by itself: a server that works, or the light on the start page.
    fn is_moving(&self, cx: &App) -> bool {
        let works = |tab: &Tab| {
            tab.connection(cx)
                .is_some_and(|connection| connection.read(cx).works())
        };
        if self.is_on_start() {
            motion::is_vivid(cx)
        } else {
            motion::is_smooth(cx) && self.tabs.get(self.active).is_some_and(works)
        }
    }

    /// The window opens. Never when something else shall be seen at once.
    pub fn begin(&self, cx: &mut App) {
        self.intro.update(cx, Intro::begin);
    }

    pub fn effects(&self) -> &Entity<Effects> {
        &self.effects
    }

    /// Behind the start page, and behind everything else.
    pub fn backdrops(&self) -> &[Entity<Backdrop>; 2] {
        &self.backdrops
    }

    pub fn is_opening(&self, cx: &App) -> bool {
        !self.intro.read(cx).is_over()
    }

    pub(crate) fn server_list(&self) -> &Entity<ServerList> {
        &self.server_list
    }

    pub fn sidebar(&self) -> &Entity<Sidebar> {
        &self.sidebar
    }

    pub(crate) fn arriving(&self) -> &Entrance<bool> {
        &self.arriving
    }

    pub(crate) fn rules<'a>(&self, cx: &'a App) -> &'a rmote_core::Passwords {
        self.keeper.read(cx).rules()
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

    /// How far the files of a tab are, from 0 to 1. `None` when nothing is on its way.
    pub fn progress(&self, ix: usize, cx: &App) -> Option<f32> {
        let mut panes = self.tabs.get(ix)?.panes.iter();
        panes.find_map(|pane| progress(pane.connection(cx)?.read(cx).transfers()))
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

    /// Also which of its panes.
    fn tab_of(&self, id: u64, cx: &App) -> Option<(usize, usize)> {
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

    pub(crate) fn reconnect_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_tab()
            && let Some(connection) = self.connection(cx).cloned()
        {
            connection.update(cx, Connection::restart);
            self.focus_active(window, cx);
        }
    }

    pub(crate) fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // On the start page no tab is in sight.
        if self.is_start {
            self.leave_start(window, cx);
        } else if self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.panes.len() > 1)
        {
            let terminal = self.tabs[self.active].terminal.clone();
            self.close_pane(terminal, window, cx);
        } else {
            self.close(self.active, window, cx);
        }
    }

    pub(crate) fn leave_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.activate(self.active, window, cx);
        }
    }

    /// The colour of the folder that the server is in.
    pub(crate) fn color_of(&self, connection: &Connection, cx: &App) -> Hsla {
        let hosts = self.library.read(cx).hosts();
        let host = connection.host().and_then(|id| self.host(id, cx));
        theme::folder(host.and_then(|host| hosts.color(host)))
    }

    /// Asks first when something would be lost.
    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_end(End::Program, window, cx) {
            cx.quit();
        }
    }

    /// A server was edited in the list.
    fn follow_the_list(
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

    /// Where the shell is, the files are. Only when the user wants that.
    fn follow_shell(
        &self,
        terminal: &Entity<Terminal>,
        path: &[u8],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let in_sight = self.tabs.get(self.active).filter(|_| !self.is_start);
        let Some(tab) = in_sight.filter(|tab| tab.terminal == *terminal) else {
            return;
        };
        let connection = tab.connection(cx);
        let wants = connection.is_some_and(|one| one.read(cx).options().follows_folder);
        if let Some(panel) = tab.files.clone().filter(|_| wants) {
            panel.update(cx, |panel, cx| {
                panel.follow_shell(path.to_vec(), window, cx)
            });
        }
    }

    /// Asks Windows what can be started. That takes a moment, so it happens beside everything else.
    pub fn read_programs(&mut self, cx: &mut Context<Self>) {
        let reading = cx
            .background_executor()
            .spawn(async { rmote_core::programs() });
        cx.spawn(async move |this, cx| {
            let programs = reading.await;
            let _ = this.update(cx, |this, cx| this.set_programs(programs, cx));
        })
        .detach();
    }

    /// What can be started on this computer.
    pub fn set_programs(&mut self, programs: Vec<Program>, cx: &mut Context<Self>) {
        self.programs.clone_from(&programs);
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.set_programs(programs, cx));
        cx.notify();
    }

    /// How many tabs there are.
    pub fn count(&self) -> usize {
        self.tabs.len()
    }

    /// The one in sight.
    pub fn terminal(&self) -> Option<&Entity<Terminal>> {
        self.tabs.get(self.active).map(|tab| &tab.terminal)
    }

    /// Of the tab in sight. Files alone have none.
    pub(crate) fn active_view(&self) -> Option<Entity<TerminalView>> {
        let tab = self.tabs.get(self.active).filter(|_| !self.is_start)?;
        tab.local.is_none().then(|| tab.view.clone())
    }

    /// What stands after the cursor in grey.
    pub fn suggested(&self, cx: &App) -> Option<String> {
        let view = self.active_view()?;
        view.read(cx).suggested().map(str::to_owned)
    }

    /// The list at the cursor.
    pub fn completions(&self, cx: &App) -> Option<Sight> {
        self.active_view()?.read(cx).completions(cx)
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

    fn connect_host(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.library.read(cx).hosts().host(id).cloned() {
            self.open_new(host, window, cx);
        }
    }

    /// Also one that is not in the list.
    fn host<'a>(&'a self, id: u64, cx: &'a App) -> Option<&'a Host> {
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
    fn connection_to(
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

    /// One more tab like this one. On a server it needs no second sign-in.
    fn duplicate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(ix) {
            let (source, system) = (tab.terminal.read(cx).source().clone(), tab.system);
            self.add_tab(source, system, window, cx);
            self.activate(self.tabs.len() - 1, window, cx);
        }
    }

    fn open_source(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        self.add_tab(source, None, window, cx);
        self.activate(self.tabs.len() - 1, window, cx);
    }

    fn add_tab(
        &mut self,
        source: Source,
        system: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.new_pane(source, system, window, cx);
        self.tabs.push(Tab::new(pane));
    }

    fn new_pane(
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
        // Whoever is typing there must not answer by accident.
        if window.has_active_dialog(cx) {
            connection.update(cx, Connection::postpone);
            return;
        }
        let back = tab.focus_handle(cx);
        let dialog = questions::ask(&connection, &question, &self.keeper, back, window, cx);
        self.asking = Some((connection, dialog));
    }

    pub fn keeper(&self) -> &Entity<Keeper> {
        &self.keeper
    }

    /// One master password is enough for everything that waits for it.
    fn share_the_vault(&self, cx: &mut Context<Self>) {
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
    fn keep(&mut self, keep: Keep, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_active(window, cx);
        let connection = self.connection(cx).cloned();
        let offer = connection.and_then(|connection| connection.update(cx, Connection::take_offer));
        if let Some(offer) = offer {
            self.settle(offer, keep, window, cx);
        }
    }

    fn settle(&self, offer: Offer, keep: Keep, window: &mut Window, cx: &mut Context<Self>) {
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
        let mut panes = self.tabs.get(ix).into_iter().flat_map(|tab| &tab.panes);
        panes.any(|pane| {
            let connection = pane.connection(cx);
            connection.is_some_and(|one| one.read(cx).question().is_some())
        })
    }

    pub fn connection<'a>(&self, cx: &'a App) -> Option<&'a Entity<Connection>> {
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

    /// What the server of the tab in sight is called.
    pub fn name(&self, cx: &App) -> Option<SharedString> {
        Some(self.connection(cx)?.read(cx).name())
    }

    fn is_on_start(&self) -> bool {
        self.is_start || self.tabs.is_empty()
    }

    pub(crate) fn show_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_start = true;
        self.focus_active(window, cx);
        cx.defer_in(window, Self::focus_after_menu);
        cx.notify();
    }

    /// Ends the program in it, too.
    pub fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        let end = End::Tab(tab.terminal.clone());
        if self.may_leave(&end, window, cx) && self.may_end(end, window, cx) {
            self.close_now(ix, window, cx);
        }
    }

    /// Whether this one goes with it.
    fn is_ended(&self, end: &End, pane: &Pane, cx: &App) -> bool {
        match end {
            End::Pane(terminal) => pane.terminal == *terminal,
            End::Tab(terminal) => {
                let tab = self
                    .find_pane(terminal)
                    .and_then(|(ix, _)| self.tabs.get(ix));
                tab.is_some_and(|tab| tab.panes.iter().any(|one| one.id == pane.id))
            }
            End::Connection(connection) => pane.connection(cx) == Some(connection),
            End::Window | End::Program => true,
        }
    }

    /// What of its files would end with it. Panes that stay keep those of their server.
    fn held_by(&self, end: &End, cx: &App) -> AtStake {
        let connections = self.ended_by(end, cx);
        let ended = self.panes().filter(|pane| match end {
            End::Pane(_) => {
                let connection = pane.connection(cx);
                self.is_ended(end, pane, cx)
                    && connection.is_some_and(|one| connections.contains(one))
            }
            _ => self.is_ended(end, pane, cx),
        });
        // Panes on one connection show the same files.
        let mut counted = Vec::new();
        ended.fold(AtStake::default(), |all, pane| {
            let files = pane.files.as_ref().map(Entity::entity_id);
            if files.is_some_and(|files| counted.contains(&files)) {
                return all;
            }
            counted.extend(files);
            let one = AtStake::of(pane, cx);
            AtStake {
                open: all.open + one.open,
                unsent: all.unsent + one.unsent,
                at_work: all.at_work + one.at_work,
            }
        })
    }

    /// Whose transfers would stop.
    fn ended_by(&self, end: &End, cx: &App) -> Vec<Entity<Connection>> {
        let ended = self.panes().filter(|pane| self.is_ended(end, pane, cx));
        let connections = ended.filter_map(|pane| pane.connection(cx).cloned());
        let mut connections: Vec<_> = connections.collect();
        connections.sort_unstable_by_key(Entity::entity_id);
        connections.dedup();
        if let End::Tab(_) | End::Pane(_) = end {
            // It goes on in another one.
            connections.retain(|connection| {
                let mut others = self.panes().filter(|pane| !self.is_ended(end, pane, cx));
                !others.any(|pane| pane.connection(cx) == Some(connection))
            });
        }
        connections
    }

    /// Whether nothing is lost. Otherwise it asks, and does it later.
    /// Whether the user wants to be asked before this tab goes.
    fn is_missed(&self, end: &End, cx: &App) -> bool {
        if !matches!(end, End::Tab(_) | End::Pane(_)) {
            return false;
        }
        let works = |terminal: &Terminal| match terminal.source() {
            Source::Program(_) => false,
            // It has just been asked about, or lives on.
            Source::Server(_) if terminal.kept().or(terminal.ending()).is_some() => false,
            Source::Server(connection) => connection.read(cx).works(),
        };
        let mut ended = self.panes().filter(|pane| self.is_ended(end, pane, cx));
        settings::get(cx).asks_before_closing && ended.any(|pane| works(pane.terminal.read(cx)))
    }

    fn may_end(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let connections = self.ended_by(&end, cx);
        let count = unfinished(&connections, cx);
        let held = self.held_by(&end, cx);
        if count == 0 && held == AtStake::default() && !self.is_missed(&end, cx) {
            return true;
        }
        if std::mem::replace(&mut self.is_asking_to_stop, true) {
            return false;
        }
        let view = cx.entity();
        let then = move |stop: Stop, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.is_asking_to_stop = false;
                this.focus_active(window, cx);
                this.ending = None;
                match stop {
                    Stop::Now => this.end(end.clone(), window, cx),
                    Stop::WhenDone => this.end_when_done(end.clone(), window, cx),
                    Stop::Not => this.stay(&end, cx),
                }
            });
        };
        file_questions::stop(connections, held, then, window, cx);
        false
    }

    /// Waits for the files on their way. Something that fails keeps it open, so that it is seen.
    fn end_when_done(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) {
        let connections = self.ended_by(&end, cx);
        let before = connections
            .iter()
            .flat_map(|connection| connection.read(cx).transfers());
        let before = before.filter(|one| matches!(one.state, rmote_core::State::Failed(_)));
        let before: Vec<_> = before.map(|one| one.id).collect();
        window.push_notification(
            Notification::info("It closes as soon as the files have arrived."),
            cx,
        );
        self.ending = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(WAIT_FOR_FILES).await;
                let is_over = this.update_in(cx, |this, window, cx| {
                    let connections = this.ended_by(&end, cx);
                    let held = this.held_by(&end, cx);
                    if unfinished(&connections, cx) + held.at_work > 0 {
                        return false;
                    }
                    let transfers = connections
                        .iter()
                        .flat_map(|connection| connection.read(cx).transfers());
                    let mut failed = transfers.filter(|one| {
                        matches!(one.state, rmote_core::State::Failed(_))
                            && !before.contains(&one.id)
                    });
                    if held.unsent > 0 {
                        this.stay(&end, cx);
                        let why =
                            "What you have edited is not on the server yet, so nothing was closed.";
                        window.push_notification(Notification::warning(why), cx);
                    } else if let Some(one) = failed.next() {
                        let why = format!("{} did not arrive, so nothing was closed.", one.name);
                        this.stay(&end, cx);
                        window.push_notification(Notification::warning(why), cx);
                    } else {
                        this.end(end.clone(), window, cx);
                    }
                    true
                });
                if is_over.unwrap_or(true) {
                    return;
                }
            }
        }));
    }

    fn end(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) {
        let connections = self.ended_by(&end, cx);
        let stopping = connections.iter().filter_map(|connection| {
            let stopping = connection.read(cx).queue()?.stop();
            Some(cx.background_executor().spawn(stopping))
        });
        let stopping: Vec<_> = stopping.collect();
        if let End::Tab(terminal) = &end
            && let Some((ix, _)) = self.find_pane(terminal)
        {
            self.close_now(ix, window, cx);
        }
        if let End::Pane(terminal) = &end {
            self.close_pane_now(terminal, window, cx);
        }
        cx.spawn_in(window, async move |_, cx| {
            for one in stopping {
                one.await;
            }
            // Until now they were needed to clean up.
            let _ = cx.update(|window, cx| {
                drop(connections);
                match end {
                    End::Tab(_) | End::Pane(_) => {}
                    End::Connection(connection) => {
                        connection.update(cx, Connection::disconnect);
                    }
                    End::Window => window.remove_window(),
                    End::Program => cx.quit(),
                }
            });
        })
        .detach();
    }

    fn close_now(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let closed = self.tabs.get(ix).map(|tab| self.whole_place_of(tab, cx));
        for pane in self.tabs.remove(ix).panes {
            keeping::end_session(&pane, window, cx);
        }
        self.follow_together(window, cx);
        if let Some(closed) = closed {
            self.keep_closed(closed);
        }
        // The neighbour comes into sight, or the same tab stays there.
        let is_before = ix < self.active;
        let active = self.active - usize::from(is_before);
        self.activate(active.min(self.tabs.len().saturating_sub(1)), window, cx);
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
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

    /// A dialog that was opened meanwhile keeps the keys.
    fn focus_after_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_dialog(cx) {
            self.focus_active(window, cx);
        }
    }

    pub(crate) fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A question keeps the keys.
        if self.asking.is_some() {
            return;
        }
        let focus = match self.tabs.get(self.active) {
            Some(tab) if !self.is_start => tab.focus_handle(cx),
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

    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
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

    /// What happened to the connection, and what can be done about it.
    fn render_lost(&self, tab: &Tab, cx: &Context<Self>) -> Option<AnyElement> {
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

    /// What it asks about the secret that has just worked, and how to say never.
    fn offered(&self, connection: &Connection, cx: &App) -> Option<(String, &'static str)> {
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
    fn render_offer(&self, connection: &Connection, cx: &Context<Self>) -> Option<AnyElement> {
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

    /// The connection is on its way back, but not without the user.
    fn render_waiting(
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

    fn strip(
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

    fn render_active(&self, tab: &Tab, window: &Window, cx: &Context<Self>) -> AnyElement {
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
    fn ends_of_transfers(&self, name: &str, cx: &App) -> [Option<Point<Pixels>>; 2] {
        let tab = self.tabs.get(self.active);
        match tab.map(|tab| (&tab.files, &tab.local)) {
            Some((Some(files), Some(local))) => {
                [files.read(cx).place_of(name), local.read(cx).place_of(name)]
            }
            _ => [Spot::Server, Spot::Transfers].map(effects::place),
        }
    }

    /// This computer, the server, and what goes between them.
    fn render_both(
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
            count(connected, "host connected", "hosts connected"),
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

    fn render_status(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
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

/// Seconds since 1970.
pub(crate) fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A panel that takes all of its place is drawn anew only when something in it has changed, and not
/// with every letter in the terminal.
fn whole() -> StyleRefinement {
    StyleRefinement::default().size_full()
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        effects::forget_place(Spot::Server);
        self.follow_reach(window, cx);
        self.arriving.update(self.is_on_start(), window, cx);
        self.follow_statistics(window, cx);
        let colors = cx.theme();
        // The bar would grow with its tabs and push the buttons of the window out of it.
        let bar = window.viewport_size().width - theme::TITLE_BAR_SIDES;
        let middle = match self.tabs.get(self.active) {
            Some(tab) if !self.is_start => self.render_active(tab, window, cx),
            _ => self.render_start(window, cx).into_any_element(),
        };
        let width = window.viewport_size().width - theme::EDGE_WIDTH * 2.;
        let has_room = self.has_room_for_files(window);
        let files = self.files_in_sight(cx).filter(|_| has_room).cloned();
        let sidebar = self.columns.read(cx).sizes().first().copied();
        let sidebar = if self.servers_hidden {
            gpui_kit::Pixels::ZERO
        } else {
            sidebar.unwrap_or(self.sidebar_width)
        };
        let rest = width - sidebar - theme::MIDDLE_LEAST;
        let files_most = rest.clamp(theme::FILES_LEAST, theme::FILES_MOST);
        // Until somebody has moved the edge, a small window leaves the terminal more.
        let files_width = if self.place.files_width.is_none() {
            let most = rest + theme::MIDDLE_LEAST - theme::MIDDLE_USUAL;
            self.files_width.min(most.max(theme::FILES_USUAL))
        } else {
            self.files_width
        };
        if files.is_none() {
            effects::forget_place(Spot::Transfers);
        }
        // A group of their own: a panel that comes into sight later would lose its width.
        let middle = match files {
            Some(files) => h_resizable("file columns")
                .with_state(&self.file_columns)
                .child(resizable_panel().child(middle))
                .child(
                    resizable_panel()
                        .size(files_width)
                        .size_range(theme::FILES_LEAST..files_most)
                        .fixed()
                        .child(files.cached(whole())),
                )
                .into_any_element(),
            None => middle,
        };
        self.listen(v_flex(), cx)
            .size_full()
            .key_context(CONTEXT)
            // Beside a tab it would take the keys with every click on the bars around it.
            .when(self.is_on_start(), |this| this.track_focus(&self.focus))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                this.open(Program::powershell(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &QuickConnect, window, cx| {
                this.show_start(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowPasswords, window, cx| {
                this.show_passwords(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                this.show_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowPalette, window, cx| {
                this.show_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Quit, window, cx| this.quit(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleFiles, window, cx| {
                this.toggle_files(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Duplicate, window, cx| {
                this.duplicate_active(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                this.close_active(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if this.has_tab() {
                    this.close(this.active, window, cx);
                } else {
                    this.leave_start(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.step(this.tabs.len().saturating_sub(1), window, cx);
            }))
            .on_mouse_move(|_, _, cx| motion::touch(cx))
            .capture_any_mouse_down(|event, _, cx| {
                motion::touch(cx);
                effects::click(event.position, cx);
            })
            .relative()
            .bg(colors.background)
            .text_color(colors.foreground)
            .text_sm()
            .child(Backdrop::behind(
                &self.backdrops[usize::from(!self.is_on_start())],
            ))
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
                                .relative()
                                .child(self.intro.read(cx).target())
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
            .child(self.render_toolbar(window, cx))
            .children(self.render_together(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.render_left_edge(cx))
                    .child(div().flex_1().min_w_0().h_full().map(|place| {
                        if self.servers_hidden {
                            return place.child(middle);
                        }
                        place.child(
                            h_resizable("columns")
                                .with_state(&self.columns)
                                .child(
                                    resizable_panel()
                                        .size(self.sidebar_width)
                                        .size_range(theme::SIDEBAR_LEAST..theme::SIDEBAR_MOST)
                                        .fixed()
                                        .child(self.sidebar.clone().cached(whole())),
                                )
                                .child(resizable_panel().child(middle)),
                        )
                    }))
                    .children(self.render_right_edge(window, cx)),
            )
            .child(self.render_status(cx))
            .child(self.effects.clone())
            .child(self.intro.clone())
    }
}
