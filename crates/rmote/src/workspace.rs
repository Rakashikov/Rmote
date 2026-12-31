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
mod connecting;
mod ending;
mod how_it_works;
mod keeping;
mod layout;
mod panes;
mod places;
mod root;
mod tabs;
mod together;

pub(crate) use ending::AtStake;
use ending::End;
use layout::whole;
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

    /// Of the server of the tab in sight, also when they are hidden.
    pub fn file_panel(&self, _: &App) -> Option<&Entity<FilePanel>> {
        let tab = self.tabs.get(self.active).filter(|_| !self.is_start);
        tab?.files.as_ref()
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

    /// The colour of the folder that the server is in.
    pub(crate) fn color_of(&self, connection: &Connection, cx: &App) -> Hsla {
        let hosts = self.library.read(cx).hosts();
        let host = connection.host().and_then(|id| self.host(id, cx));
        theme::folder(host.and_then(|host| hosts.color(host)))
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

    pub fn keeper(&self) -> &Entity<Keeper> {
        &self.keeper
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
