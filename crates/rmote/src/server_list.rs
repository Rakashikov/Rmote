//! All servers below the first button of the toolbar: what is connected comes first, then the folders
//! with their colours, and what can be started on this computer.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, WeakEntity,
    Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, StyledExt as _,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState},
        popover::Popover,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Host, Program, What};

use crate::{
    actions::{HOSTS, HostDown, HostLeave, HostUp},
    controls::{self, Dot, dot},
    sidebar::Wish,
    theme,
    workspace::Workspace,
};

enum Row {
    /// Its colour, if it is a folder.
    Head {
        name: SharedString,
        color: Option<Hsla>,
        count: usize,
    },
    Host(Box<Host>),
    Shell(Program),
}

pub(crate) struct ServerList {
    workspace: WeakEntity<Workspace>,
    field: Entity<InputState>,
    is_open: bool,
    /// Of what can be opened.
    chosen: usize,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

impl EventEmitter<Wish> for ServerList {}

/// What a server is, in one word.
fn kind(what: &What) -> (IconName, &'static str) {
    match what {
        What::Ssh => (IconName::SquareTerminal, "SSH"),
        What::Sftp => (IconName::FolderOpen, "SFTP"),
        What::Ftp(_) => (IconName::Globe, "FTP"),
        What::Wsl(_) => (IconName::Monitor, "WSL"),
    }
}

impl ServerList {
    pub fn new(workspace: &Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Find a server"));
        let subscription = cx.subscribe_in(&field, window, |this, _, event, window, cx| {
            match event {
                InputEvent::Change => this.choose(0, cx),
                InputEvent::PressEnter { .. } => this.enter(window, cx),
                InputEvent::Focus | InputEvent::Blur => {}
            };
        });
        Self {
            workspace: workspace.downgrade(),
            field,
            is_open: false,
            chosen: 0,
            scroll: ScrollHandle::new(),
            _subscription: subscription,
        }
    }

    fn open(&mut self, is_open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.is_open = is_open;
        self.chosen = 0;
        self.field
            .update(cx, |field, cx| field.set_value("", window, cx));
        cx.notify();
    }

    fn fulfil(&mut self, wish: Wish, window: &mut Window, cx: &mut Context<Self>) {
        self.open(false, window, cx);
        cx.emit(wish);
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let workspace = workspace.read(cx);
        let hosts = workspace.library().read(cx).hosts();
        let text = self.field.read(cx).value();
        let found = hosts.find(&text);
        let mut rows = Vec::new();
        let mut group = |name: &str, color, inside: Vec<Row>| {
            if !inside.is_empty() {
                rows.push(Row::Head {
                    name: name.to_owned().into(),
                    color,
                    count: inside.len(),
                });
                rows.extend(inside);
            }
        };
        let works = |host: &Host| {
            let connection = workspace.connection_of(host.id, cx);
            connection.is_some_and(|one| one.read(cx).works())
        };
        let those = |fits: &dyn Fn(&Host) -> bool| -> Vec<Row> {
            let fitting = found.iter().filter(|host| fits(host));
            fitting
                .map(|host| Row::Host(Box::new((*host).clone())))
                .collect()
        };
        group("Connected", None, those(&works));
        let within = |folder: Option<&str>| those(&|host| host.folder.as_deref() == folder);
        group("Servers", None, within(None));
        for folder in hosts.folders() {
            let color = Some(theme::folder(Some(folder.color)));
            group(&folder.name, color, within(Some(&folder.name)));
        }
        let text = text.trim().to_lowercase();
        let shells = workspace.programs().iter();
        let shells = shells.filter(|one| one.name.to_lowercase().contains(&text));
        let shells = shells.map(|one| Row::Shell(one.clone())).collect();
        group("This computer", None, shells);
        rows
    }

    /// `ix` counts only what can be opened.
    fn wish(&self, ix: usize, cx: &App) -> Option<Wish> {
        let mut rows = self.rows(cx).into_iter().filter_map(|row| match row {
            Row::Head { .. } => None,
            Row::Host(host) => Some(Wish::Open(host.id)),
            Row::Shell(program) => Some(Wish::Start(program)),
        });
        rows.nth(ix)
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(wish) = self.wish(self.chosen, cx) {
            self.fulfil(wish, window, cx);
        }
    }

    fn choose(&mut self, ix: usize, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let can_open = |row: &Row| !matches!(row, Row::Head { .. });
        let count = rows.iter().filter(|row| can_open(row)).count();
        self.chosen = ix.min(count.saturating_sub(1));
        let places = rows.iter().enumerate().filter(|(_, row)| can_open(row));
        if let Some((place, _)) = places.clone().nth(self.chosen) {
            // The first one shows its head as well.
            let place = if self.chosen == 0 { 0 } else { place };
            self.scroll.scroll_to_item(place);
        }
        cx.notify();
    }

    /// The button. What it opens hangs below it.
    pub fn below(this: &Entity<Self>, button: Button, cx: &App) -> impl IntoElement + use<> {
        let (view, list) = (this.clone(), this.clone());
        let state = this.read(cx);
        Popover::new("servers popover")
            .open(state.is_open)
            .track_focus(&state.field.focus_handle(cx))
            .p_0()
            .on_open_change(move |is_open, window, cx| {
                let is_open = *is_open;
                view.update(cx, |this, cx| this.open(is_open, window, cx));
            })
            .trigger(button)
            .content(move |_, _, _| list.clone())
    }

    fn render_head(name: &SharedString, color: Option<Hsla>, count: usize, cx: &App) -> AnyElement {
        let colors = cx.theme();
        h_flex()
            .flex_none()
            .h(theme::row_height())
            .px_3()
            .gap_2()
            .font_semibold()
            .text_size(theme::SMALL_TEXT)
            .text_color(color.unwrap_or(colors.muted_foreground))
            .children(color.map(|_| Icon::new(IconName::Folder).size(theme::SMALL_ICON)))
            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
            .child(
                div()
                    .font_normal()
                    .text_color(colors.muted_foreground)
                    .child(count.to_string()),
            )
            .into_any_element()
    }

    fn render_place(
        &self,
        ix: usize,
        name: String,
        mark: (Hsla, Dot),
        (icon, word): (IconName, &'static str),
        address: Option<String>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme();
        let small = || {
            div()
                .flex_none()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
        };
        h_flex()
            .id(("server in list", ix))
            .test_support()
            .flex_none()
            .h(theme::row_height())
            .mx_1()
            .pl_4()
            .pr_2()
            .gap_2()
            .rounded(theme::CHIP_RADIUS)
            .when(ix == self.chosen, |row| row.bg(colors.list_active))
            .hover(|row| row.bg(colors.list_hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(wish) = this.wish(ix, cx) {
                    this.fulfil(wish, window, cx);
                }
            }))
            .child(dot(mark.0, mark.1))
            .child(
                Icon::new(icon)
                    .flex_none()
                    .size(theme::SMALL_ICON)
                    .text_color(colors.muted_foreground),
            )
            .child(div().flex_1().min_w_0().truncate().child(name))
            .children(address.map(|address| {
                small()
                    .max_w(theme::SERVER_ADDRESS)
                    .truncate()
                    .font_family(colors.mono_font_family.clone())
                    .child(address)
            }))
            .child(small().w(theme::SERVER_KIND).text_right().child(word))
            .into_any_element()
    }

    fn render_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let workspace = workspace.read(cx);
        let hosts = workspace.library().read(cx).hosts();
        let mut ix = 0;
        let mut rows = Vec::new();
        for row in self.rows(cx) {
            rows.push(match row {
                Row::Head { name, color, count } => Self::render_head(&name, color, count, cx),
                Row::Host(host) => {
                    let connection = workspace.connection_of(host.id, cx);
                    let shape = connection.map_or(Dot::Hollow, |one| one.read(cx).dot());
                    let mark = (theme::folder(hosts.color(&host)), shape);
                    let address = match &host.what {
                        What::Wsl(_) => None,
                        _ => Some(host.address.host.clone()).filter(|one| *one != host.name),
                    };
                    ix += 1;
                    self.render_place(ix - 1, host.name, mark, kind(&host.what), address, cx)
                }
                Row::Shell(program) => {
                    let mark = (theme::this_computer(), Dot::Hollow);
                    let kind = (IconName::SquareTerminal, "Shell");
                    ix += 1;
                    self.render_place(ix - 1, program.name, mark, kind, None, cx)
                }
            });
        }
        rows
    }
}

impl Render for ServerList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.render_rows(cx);
        let colors = cx.theme();
        let is_empty = rows.is_empty();
        v_flex()
            .id("server list")
            .test_support()
            .key_context(HOSTS)
            .w(theme::SERVER_LIST_WIDTH)
            .on_action(cx.listener(|this, _: &HostDown, _, cx| this.choose(this.chosen + 1, cx)))
            .on_action(cx.listener(|this, _: &HostUp, _, cx| {
                this.choose(this.chosen.saturating_sub(1), cx);
            }))
            .on_action(cx.listener(|this, _: &HostLeave, window, cx| {
                this.fulfil(Wish::Leave, window, cx);
            }))
            .child(
                div()
                    .id("find server")
                    .test_support()
                    .p_2()
                    .child(Input::new(&self.field).prefix(Icon::new(IconName::Search))),
            )
            .when(is_empty, |list| {
                list.child(
                    div()
                        .px_3()
                        .pb_3()
                        .text_color(colors.muted_foreground)
                        .child("Nothing found"),
                )
            })
            .child(
                v_flex()
                    .id("servers in list")
                    .max_h(theme::SERVER_LIST_HEIGHT)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pb_1()
                    .children(rows),
            )
            .child(
                div().p_1().border_t_1().border_color(colors.border).child(
                    controls::tool("new server in list")
                        .w_full()
                        .justify_start()
                        .icon(IconName::Plus)
                        .label("New server…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.fulfil(Wish::Add, window, cx);
                        })),
                ),
            )
    }
}
