//! The servers and the shells of this computer, beside the terminal.

use std::collections::BTreeSet;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    UniformListScrollHandle, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, StyledExt as _,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    relative, uniform_list,
};
use jiff::tz::TimeZone;
use rmote_core::{Change, Color, Host, Program, What};

use crate::{
    actions::{HOSTS, HostDown, HostFold, HostLeave, HostUnfold, HostUp},
    controls::{self, dot},
    library::Library,
    start::ago,
    theme,
    workspace::{Workspace, now},
};

/// The folder of the shells. No folder of servers can have a name like this.
const HERE: &str = "\0";

/// What the user wants. The window does it.
#[derive(Clone)]
pub enum Wish {
    /// On the desktop.
    Shortcut(u64),
    Open(u64),
    OpenAnother(u64),
    Start(Program),
    Add,
    Edit(u64),
    Tunnels(u64),
    Statistics(u64),
    Reconnect(u64),
    Disconnect(u64),
    Delete(u64),
    RenameFolder(SharedString),
    /// Back to where the keys were.
    Leave,
}

#[derive(Clone)]
enum Row {
    Folder {
        name: SharedString,
        count: usize,
        is_open: bool,
    },
    Host(u64),
    Shell(usize),
}

pub struct Sidebar {
    library: Entity<Library>,
    workspace: WeakEntity<Workspace>,
    field: Entity<InputState>,
    /// What can be started here.
    programs: Vec<Program>,
    closed: BTreeSet<String>,
    rows: Vec<Row>,
    /// Where Enter goes.
    chosen: Option<usize>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Wish> for Sidebar {}

/// A folder was opened or closed.
pub struct Folded;

impl EventEmitter<Folded> for Sidebar {}

impl Sidebar {
    pub fn new(
        library: Entity<Library>,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Find a server"));
        let subscriptions = vec![
            cx.observe(&library, |this, _, cx| this.arrange(cx)),
            // The dots and the notes come from its tabs.
            cx.observe(workspace, |_, _, cx| cx.notify()),
            cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.arrange(cx);
                    let is_place = |row: &Row| !matches!(row, Row::Folder { .. });
                    let first = this.rows.iter().position(is_place);
                    this.chosen = first.filter(|_| this.is_searching(cx));
                }
                InputEvent::PressEnter { .. } => this.enter(window, cx),
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
            }),
        ];
        let mut this = Self {
            library,
            workspace: workspace.downgrade(),
            field,
            programs: vec![Program::powershell()],
            closed: BTreeSet::new(),
            rows: Vec::new(),
            chosen: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.arrange(cx);
        this
    }

    pub fn set_programs(&mut self, programs: Vec<Program>, cx: &mut Context<Self>) {
        self.programs = programs;
        self.arrange(cx);
    }

    pub fn closed(&self) -> &BTreeSet<String> {
        &self.closed
    }

    pub fn close_folders(&mut self, closed: BTreeSet<String>, cx: &mut Context<Self>) {
        self.closed = closed;
        self.arrange(cx);
    }

    fn is_searching(&self, cx: &App) -> bool {
        !self.field.read(cx).value().trim().is_empty()
    }

    /// Which rows there are.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).value();
        let is_searching = self.is_searching(cx);
        let hosts = self.library.read(cx).hosts();
        let found = hosts.find(&text);
        let mut rows = Vec::new();
        let within = |folder: Option<&str>| -> Vec<Row> {
            let hosts = found.iter();
            let hosts = hosts.filter(|host| host.folder.as_deref() == folder);
            hosts.map(|host| Row::Host(host.id)).collect()
        };
        rows.extend(within(None));
        let mut folder = |name: &str, inside: Vec<Row>| {
            if is_searching && inside.is_empty() {
                return;
            }
            let is_open = is_searching || !self.closed.contains(name);
            rows.push(Row::Folder {
                name: name.to_owned().into(),
                count: inside.len(),
                is_open,
            });
            if is_open {
                rows.extend(inside);
            }
        };
        for one in hosts.folders() {
            folder(&one.name, within(Some(&one.name)));
        }
        let text = text.trim().to_lowercase();
        let shells = self.programs.iter().enumerate();
        let shells = shells.filter(|(_, program)| program.name.to_lowercase().contains(&text));
        folder(HERE, shells.map(|(ix, _)| Row::Shell(ix)).collect());
        self.rows = rows;
        self.chosen = self.chosen.filter(|ix| *ix < self.rows.len());
        cx.notify();
    }

    fn fold(&mut self, name: &str, is_open: bool, cx: &mut Context<Self>) {
        let has_changed = if is_open {
            self.closed.remove(name)
        } else {
            self.closed.insert(name.to_owned())
        };
        if has_changed {
            self.arrange(cx);
            cx.emit(Folded);
        }
    }

    fn choose(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.chosen = Some(ix);
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.chosen.and_then(|ix| self.rows.get(ix)).cloned();
        match row {
            Some(Row::Folder { name, is_open, .. }) => self.fold(&name, !is_open, cx),
            Some(row) => {
                self.go(&row, cx);
                self.clear(window, cx);
            }
            None => {}
        }
    }

    fn go(&self, row: &Row, cx: &mut Context<Self>) {
        match row {
            Row::Folder { .. } => {}
            Row::Host(id) => cx.emit(Wish::Open(*id)),
            Row::Shell(ix) => {
                if let Some(program) = self.programs.get(*ix) {
                    cx.emit(Wish::Start(program.clone()));
                }
            }
        }
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.field
            .update(cx, |field, cx| field.set_value("", window, cx));
        self.chosen = None;
        self.arrange(cx);
    }

    /// The arrows belong to the text as long as there is some.
    fn fold_chosen(&mut self, is_open: bool, cx: &mut Context<Self>) {
        let row = self.chosen.and_then(|ix| self.rows.get(ix)).cloned();
        match row {
            Some(Row::Folder { name, .. }) if !self.is_searching(cx) => {
                self.fold(&name, is_open, cx);
            }
            Some(Row::Host(_) | Row::Shell(_)) if !is_open && !self.is_searching(cx) => {
                // To the folder it is in.
                let above = self.chosen.unwrap_or_default();
                let folder = self.rows.iter().take(above);
                let is_folder = |row: &Row| matches!(row, Row::Folder { .. });
                if let Some(ix) = folder.clone().rposition(is_folder) {
                    self.choose(ix, cx);
                }
            }
            _ => cx.propagate(),
        }
    }

    fn render_row(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        match &self.rows[ix] {
            Row::Folder {
                name,
                count,
                is_open,
            } => self.render_folder(ix, name, *count, *is_open, cx),
            Row::Host(id) => match self.library.read(cx).hosts().host(*id) {
                Some(host) => self.render_host(ix, host, cx),
                None => div().into_any_element(),
            },
            Row::Shell(program) => self.render_shell(ix, *program, cx),
        }
    }

    fn render_folder(
        &self,
        ix: usize,
        name: &SharedString,
        count: usize,
        is_open: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme();
        let is_here = name == HERE;
        let label = if is_here {
            "This computer".into()
        } else {
            name.clone()
        };
        let working = if is_here { 0 } else { self.working(name, cx) };
        let toggled = name.clone();
        let row = h_flex()
            .id(SharedString::from(format!("folder {label}")))
            .test_support()
            .h(theme::row_height())
            .w_full()
            .px_2p5()
            .gap_1p5()
            .font_semibold()
            .text_color(colors.muted_foreground)
            .when(self.chosen == Some(ix), |row| row.bg(colors.list_active))
            .hover(|row| row.bg(colors.list_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.fold(&toggled, !is_open, cx);
            }))
            .child(
                Icon::new(if is_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(theme::SMALL_ICON),
            )
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                div()
                    .flex_none()
                    .font_normal()
                    .text_size(theme::SMALL_TEXT)
                    .when(working > 0, |count| count.text_color(colors.success))
                    .child(tally(working, count)),
            );
        if is_here {
            return row.into_any_element();
        }
        let (view, library, name) = (cx.entity(), self.library.clone(), name.clone());
        row.context_menu(move |menu, window, cx| {
            folder_menu(menu, &view, &library, &name, window, cx)
        })
        .into_any_element()
    }

    fn render_host(&self, ix: usize, host: &Host, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let id = host.id;
        let color = theme::folder(self.library.read(cx).hosts().color(host));
        let workspace = self.workspace.upgrade();
        let workspace = workspace.as_ref().map(|workspace| workspace.read(cx));
        let connection = workspace.and_then(|workspace| workspace.connection_of(id, cx));
        let is_in_sight =
            workspace.is_some_and(|workspace| workspace.host_in_sight(cx) == Some(id));
        let shape = connection.map_or(controls::Dot::Hollow, |one| one.read(cx).dot());
        let is_lost = connection.is_some_and(|one| one.read(cx).is_lost());
        let is_on = connection.map(|one| !one.read(cx).is_over());
        let note = connection.map(|one| one.read(cx).short_note());
        let color = if is_lost { colors.danger } else { color };
        let hint = SharedString::from(self.hint(host, cx));
        let icon = controls::kind_icon(&host.what);
        // Beside a name that says the same it would only be noise.
        let place = Some(&host.address.host).filter(|place| **place != host.name);
        let place = place.filter(|_| connection.is_none() && !matches!(host.what, What::Wsl(_)));
        let (view, shown) = (cx.entity(), host.clone());
        self.place(ix, is_in_sight, cx)
            .id(("host", id))
            .test_support()
            .when(connection.is_some(), |row| row.font_semibold())
            .tooltip(move |window, cx| controls::hint(hint.clone(), window, cx))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Wish::Open(id))))
            .child(dot(color, shape))
            .child(div().flex_1().min_w_0().truncate().child(host.name.clone()))
            .children(place.map(|place| {
                div()
                    .min_w_0()
                    .max_w(relative(0.45))
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground.opacity(0.7))
                    .child(place.clone())
            }))
            .children(icon.map(|icon| {
                Icon::new(icon)
                    .flex_none()
                    .size(theme::SMALL_ICON)
                    .text_color(colors.muted_foreground)
            }))
            .children(note.map(|note| {
                div()
                    .flex_none()
                    .font_normal()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(if is_lost {
                        colors.danger
                    } else {
                        colors.muted_foreground
                    })
                    .child(note)
            }))
            .context_menu(move |menu, _, _| host_menu(menu, &view, &shown, is_on))
            .into_any_element()
    }

    /// What the list has no room for.
    fn hint(&self, host: &Host, cx: &App) -> String {
        let library = self.library.read(cx);
        let mut lines = vec![match &host.what {
            What::Wsl(wsl) => format!("WSL {}", wsl.system.as_deref().unwrap_or_default())
                .trim()
                .to_owned(),
            _ => host.place(),
        }];
        let workspace = self.workspace.upgrade();
        let rules = workspace.map(|workspace| workspace.read(cx).rules(cx).clone());
        let signs_in = host.credential.zip(rules);
        if let Some(name) =
            signs_in.and_then(|(id, rules)| Some(rules.credential(id)?.name.clone()))
        {
            lines.push(format!("Signs in as {name}"));
        }
        let mut recent = library.hosts().recent().iter();
        if let Some(visit) = recent.find(|one| one.host == Some(host.id)) {
            let ago = ago(visit.at, now(), &TimeZone::system());
            lines.push(format!("Last visit: {ago}"));
        }
        if !host.options.bookmark.note.is_empty() {
            lines.push(host.options.bookmark.note.clone());
        }
        lines.join("\n")
    }

    /// How many servers of a folder work now. While the user searches, only those found count.
    fn working(&self, folder: &str, cx: &App) -> usize {
        let Some(workspace) = self.workspace.upgrade() else {
            return 0;
        };
        let workspace = workspace.read(cx);
        let text = self.field.read(cx).value();
        let found = self.library.read(cx).hosts().find(&text);
        let inside = found.into_iter();
        let inside = inside.filter(|host| host.folder.as_deref().unwrap_or_default() == folder);
        let works = |host: &&Host| {
            let connection = workspace.connection_of(host.id, cx);
            connection.is_some_and(|one| one.read(cx).works())
        };
        inside.filter(works).count()
    }

    /// What stands beside the name of a folder.
    pub fn tally(&self, folder: &str, cx: &App) -> Option<String> {
        self.rows.iter().find_map(|row| match row {
            Row::Folder { name, count, .. } if name == folder => {
                Some(tally(self.working(folder, cx), *count))
            }
            _ => None,
        })
    }

    /// The hint of a server, and how many beside it in its folder work.
    pub fn told_of(&self, id: u64, cx: &App) -> Option<(String, usize)> {
        let host = self.library.read(cx).hosts().host(id)?;
        let folder = host.folder.as_deref().unwrap_or_default();
        Some((self.hint(host, cx), self.working(folder, cx)))
    }

    fn render_shell(&self, ix: usize, program: usize, cx: &Context<Self>) -> AnyElement {
        let Some(program) = self.programs.get(program).cloned() else {
            return div().into_any_element();
        };
        let name = program.name.clone();
        let workspace = self.workspace.upgrade();
        let workspace = workspace.as_ref().map(|workspace| workspace.read(cx));
        let runs = workspace.is_some_and(|workspace| workspace.runs(&name, cx));
        let shape = if runs {
            controls::Dot::Full
        } else {
            controls::Dot::Hollow
        };
        self.place(ix, false, cx)
            .id(SharedString::from(format!("start {name}")))
            .test_support()
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Wish::Start(program.clone()))))
            .child(dot(theme::this_computer(), shape))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .into_any_element()
    }

    /// The row of something that can be opened.
    fn place(&self, ix: usize, is_in_sight: bool, cx: &Context<Self>) -> gpui_kit::Div {
        let colors = cx.theme();
        h_flex()
            .relative()
            .h(theme::row_height())
            .w_full()
            .pl_6()
            .pr_3()
            .gap_2()
            .when(is_in_sight || self.chosen == Some(ix), |row| {
                row.bg(colors.list_active)
            })
            .when(is_in_sight, |row| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(theme::MARK_WIDTH)
                        .bg(colors.list_active_border),
                )
            })
            .hover(|row| row.bg(colors.list_hover))
    }

    /// Why there are no servers.
    fn render_note(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let library = self.library.read(cx);
        let note = |id: &'static str, text: SharedString| {
            v_flex()
                .id(id)
                .test_support()
                .p_3()
                .gap_3()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        if let Some(problem) = library.problem() {
            return Some(note("list problem", problem.clone()).into_any_element());
        }
        if self.is_searching(cx) {
            let nothing = note("nothing found", "Nothing found".into());
            return self.rows.is_empty().then(|| nothing.into_any_element());
        }
        if !library.hosts().hosts().is_empty() {
            return None;
        }
        let add = Button::new("add first")
            .label("Add a server")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Wish::Add)));
        let empty = note("no servers", "No servers yet".into()).child(add);
        Some(empty.into_any_element())
    }
}

fn wish(view: &Entity<Sidebar>, label: &'static str, wish: Wish) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        view.update(cx, |_, cx| cx.emit(wish.clone()));
    })
}

/// `is_on` is `None` without a tab on this server, and else whether its connection is not over.
fn host_menu(
    menu: PopupMenu,
    view: &Entity<Sidebar>,
    host: &Host,
    is_on: Option<bool>,
) -> PopupMenu {
    let (id, address) = (host.id, host.place());
    let speaks_ssh = matches!(host.what, What::Ssh | What::Sftp);
    let item = |label, icon: IconName, act| wish(view, label, act).icon(Icon::new(icon));
    let open = if is_on == Some(true) {
        "Show Its Tab"
    } else {
        "Connect"
    };
    menu.item(item(open, IconName::SquareTerminal, Wish::Open(id)))
        .item(item(
            "Open in New Tab",
            IconName::Plus,
            Wish::OpenAnother(id),
        ))
        .separator()
        .when(speaks_ssh, |menu| {
            menu.item(item("Tunnels…", IconName::Route, Wish::Tunnels(id)))
        })
        .when(speaks_ssh && is_on == Some(true), |menu| {
            menu.item(item(
                "Statistics…",
                IconName::Activity,
                Wish::Statistics(id),
            ))
        })
        .when(is_on.is_some(), |menu| {
            menu.item(item("Reconnect", IconName::RefreshCw, Wish::Reconnect(id)))
        })
        .when(is_on == Some(true), |menu| {
            menu.item(item("Disconnect", IconName::Unplug, Wish::Disconnect(id)))
        })
        .when(speaks_ssh || is_on.is_some(), PopupMenu::separator)
        .item(item("Edit…", IconName::Pencil, Wish::Edit(id)))
        .item(
            PopupMenuItem::new("Copy Address")
                .icon(Icon::new(IconName::Copy))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(address.clone()));
                }),
        )
        .item(item(
            "Create Desktop Shortcut",
            IconName::ExternalLink,
            Wish::Shortcut(id),
        ))
        .separator()
        .item(item("Delete…", IconName::Trash, Wish::Delete(id)).danger())
}

fn folder_menu(
    menu: PopupMenu,
    view: &Entity<Sidebar>,
    library: &Entity<Library>,
    name: &SharedString,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (colored, removed) = (library.clone(), library.clone());
    let (one, other) = (name.to_string(), name.to_string());
    menu.item(wish(view, "Rename…", Wish::RenameFolder(name.clone())))
        .submenu("Color", window, cx, move |menu, _, _| {
            Color::ALL.into_iter().fold(menu, |menu, color| {
                let (library, name) = (colored.clone(), one.clone());
                let row = move |_: &mut Window, _: &mut App| {
                    h_flex()
                        .gap_2()
                        .child(dot(theme::folder(Some(color)), controls::Dot::Full))
                        .child(format!("{color:?}"))
                };
                menu.item(PopupMenuItem::element(row).on_click(move |_, _, cx| {
                    let change = Change::ColorFolder(name.clone(), color);
                    library.update(cx, |library, cx| library.change(change, cx));
                }))
            })
        })
        .separator()
        // The servers stay, so nothing is lost.
        .item(
            PopupMenuItem::new("Remove Folder").on_click(move |_, _, cx| {
                let change = Change::RemoveFolder(other.clone());
                removed.update(cx, |library, cx| library.change(change, cx));
            }),
        )
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let rows = uniform_list(
            "hosts",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|ix| this.render_row(ix, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        v_flex()
            .id("sidebar")
            .test_support()
            .key_context(HOSTS)
            .size_full()
            .on_action(cx.listener(|this, _: &HostDown, _, cx| {
                let next = this.chosen.map_or(0, |ix| ix + 1);
                if next < this.rows.len() {
                    this.choose(next, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &HostUp, _, cx| {
                if let Some(ix) = this.chosen.and_then(|ix| ix.checked_sub(1)) {
                    this.choose(ix, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &HostFold, _, cx| this.fold_chosen(false, cx)))
            .on_action(cx.listener(|this, _: &HostUnfold, _, cx| this.fold_chosen(true, cx)))
            .on_action(cx.listener(|this, _: &HostLeave, window, cx| {
                if this.is_searching(cx) || this.chosen.is_some() {
                    this.clear(window, cx);
                } else {
                    cx.emit(Wish::Leave);
                }
            }))
            .child(
                h_flex()
                    .flex_none()
                    .h(theme::SIDEBAR_HEADER)
                    .pl_2()
                    .pr_1p5()
                    .gap_1()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(
                        div()
                            .id("find host")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.field).h(theme::SIDEBAR_FIELD)),
                    )
                    .child(
                        controls::icon("add host")
                            .icon(IconName::Plus)
                            .tooltip("Add a server")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Wish::Add))),
                    ),
            )
            .children(self.render_note(cx))
            .child(div().flex_1().min_h_0().py_1().child(rows))
    }
}

fn tally(working: usize, count: usize) -> String {
    if working > 0 {
        format!("{working} of {count}")
    } else {
        count.to_string()
    }
}
