//! A tab with several terminals: which one has the keys, and how they are drawn.

use std::{collections::BTreeMap, ops::Deref};

use gpui_kit::{
    AnyElement, App, Context, Entity, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, StyledExt as _, WindowExt as _, button::Button, h_flex,
        menu::ContextMenuExt as _, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    relative,
};

use super::{End, Pane, Workspace, keeping::end_session};
use crate::{
    actions::{
        ClosePane, PaneDown, PaneLeft, PaneRight, PaneUp, SplitDown, SplitDownWith, SplitRight,
        SplitRightWith, ToggleWholeTab, TypeTogether,
    },
    connection::Connection,
    controls::{self, Dot, dot},
    panes::{Edge, MOST, Tree, Way},
    place::{SplitPlace, TabPlace},
    terminal::{Source, State, Terminal},
    theme,
};

const NO_ROOM: &str = "There is no room for another pane";
const TOO_MANY: &str = "A tab holds 8 panes";

/// Stands for the pane in it that has the keys, or gets them when the tab comes into sight.
pub(super) struct Tab {
    /// Never empty.
    pub panes: Vec<Pane>,
    pub tree: Tree,
    pub active: usize,
    /// The active pane hides the others.
    pub is_whole: bool,
    /// How a long command ended while nobody looked: well or not.
    pub news: Option<bool>,
    /// The mouse holds it.
    held: Option<Edge>,
}

impl Deref for Tab {
    type Target = Pane;

    fn deref(&self) -> &Pane {
        &self.panes[self.active]
    }
}

impl Tab {
    pub fn new(pane: Pane) -> Self {
        Self {
            tree: Tree::Pane(pane.id),
            panes: vec![pane],
            active: 0,
            is_whole: false,
            news: None,
            held: None,
        }
    }

    fn of(panes: Vec<Pane>, tree: Tree, active: Option<u64>) -> Option<Self> {
        let first = panes.first()?.id;
        let mut tab = Self {
            tree,
            active: 0,
            panes,
            is_whole: false,
            news: None,
            held: None,
        };
        tab.active = tab.index(active.unwrap_or(first)).unwrap_or_default();
        Some(tab)
    }

    /// Whether this pane is in sight together with the tab.
    pub fn shows(&self, pane: usize) -> bool {
        !self.is_whole || pane == self.active
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.panes.iter().position(|pane| pane.id == id)
    }

    /// In the order in which one reads.
    pub fn in_order(&self) -> impl Iterator<Item = &Pane> {
        let ids = self.tree.ids().into_iter();
        ids.filter_map(|id| self.panes.get(self.index(id)?))
    }

    pub fn turn_to(&mut self, pane: usize) {
        if pane < self.panes.len() && pane != self.active {
            self.active = pane;
            self.is_whole = false;
        }
    }

    /// Why the active pane cannot be split.
    pub fn refusal(&self, is_beside: bool, cx: &App) -> Option<&'static str> {
        if self.local.is_some() {
            return Some("Files alone have no panes");
        }
        if self.panes.len() >= MOST {
            return Some(TOO_MANY);
        }
        let size = self.terminal.read(cx).size();
        let (now, least, share) = if is_beside {
            (size.columns, theme::PANE_COLUMNS, 0)
        } else {
            (size.lines, theme::PANE_LINES, 1)
        };
        let now = if self.is_whole {
            // So much of it is left as soon as the others are there again.
            let places = self.tree.places();
            let place = places.iter().find(|(id, _)| *id == self.id);
            let part = place.map_or(1., |(_, rect)| [rect.width, rect.height][share]);
            f32::from(now) * part
        } else {
            f32::from(now)
        };
        // Each has edges and a head of its own.
        (now < f32::from(least * 2 + theme::PANE_SPARE)).then_some(NO_ROOM)
    }
}

/// What opens a tab again: its active pane, and all of them when there are several.
/// The second is the session in which the active one goes on.
pub(super) type WholeTab = (TabPlace, Option<String>, Option<SplitPlace>);

pub(super) fn whole_tabs(
    tabs: Vec<TabPlace>,
    splits: &BTreeMap<usize, SplitPlace>,
    kept: &BTreeMap<usize, String>,
) -> Vec<WholeTab> {
    let split = |ix: usize| splits.get(&ix).filter(|split| split.is_sound()).cloned();
    let tabs = tabs.into_iter().enumerate();
    tabs.map(|(ix, tab)| (tab, kept.get(&ix).cloned(), split(ix)))
        .collect()
}

/// In which sessions they go on, by their place among them.
pub(super) fn kept_by<'a>(
    panes: impl Iterator<Item = &'a Pane>,
    cx: &App,
) -> BTreeMap<usize, String> {
    let words = panes.map(|pane| pane.terminal.read(cx).kept().map(str::to_owned));
    let words = words.enumerate();
    words.filter_map(|(ix, word)| Some((ix, word?))).collect()
}

impl Pane {
    pub fn title(&self, cx: &App) -> SharedString {
        let connection = self.connection(cx);
        connection.map_or_else(|| self.name.clone(), |one| one.read(cx).name())
    }
}

impl Workspace {
    /// Those of all tabs.
    pub(super) fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.tabs.iter().flat_map(|tab| &tab.panes)
    }

    /// Its tab, and where in it.
    pub(super) fn find_pane(&self, terminal: &Entity<Terminal>) -> Option<(usize, usize)> {
        self.tabs.iter().enumerate().find_map(|(ix, tab)| {
            let mut panes = tab.panes.iter();
            Some((ix, panes.position(|pane| pane.terminal == *terminal)?))
        })
    }

    /// Those of the tab in sight.
    pub fn terminals(&self) -> Vec<Entity<Terminal>> {
        let tab = self.tabs.get(self.active);
        let panes = tab.into_iter().flat_map(Tab::in_order);
        panes.map(|pane| pane.terminal.clone()).collect()
    }

    pub(super) fn go_to(
        &mut self,
        ix: usize,
        pane: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tabs.get_mut(ix) {
            tab.turn_to(pane);
        }
        self.activate(ix, window, cx);
    }

    /// The user has gone to another pane of the tab in sight.
    fn turn_to(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if let Some(pane) = tab.index(id).filter(|pane| *pane != tab.active) {
            tab.turn_to(pane);
            self.ask(window, cx);
            cx.notify();
        }
    }

    /// Another terminal of the same kind beside or below the active one. A server needs no second
    /// sign-in for it.
    pub(crate) fn split(&mut self, is_beside: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may_split(is_beside, window, cx) {
            return;
        }
        let tab = &self.tabs[self.active];
        let (source, system) = (tab.terminal.read(cx).source().clone(), tab.system);
        self.put_beside(source, system, is_beside, window, cx);
    }

    fn put_beside(
        &mut self,
        source: Source,
        system: Option<u64>,
        is_beside: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.new_pane(source, system, window, cx);
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.tree.split(tab.id, pane.id, is_beside);
            tab.panes.push(pane);
            tab.active = tab.panes.len() - 1;
            tab.is_whole = false;
        }
        self.activate(self.active, window, cx);
    }

    /// The same with a shell of this computer.
    pub(crate) fn split_with_program(
        &mut self,
        program: rmote_core::Program,
        is_beside: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.may_split(is_beside, window, cx) {
            self.put_beside(Source::Program(program), None, is_beside, window, cx);
        }
    }

    /// The same with a server of the list. One that is connected needs no second sign-in.
    pub(crate) fn split_with_host(
        &mut self,
        id: u64,
        is_beside: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.may_split(is_beside, window, cx) {
            return;
        }
        let open = self.connection_of(id, cx).cloned();
        let source = match open.filter(|connection| !connection.read(cx).is_over()) {
            Some(connection) => Some((Source::Server(connection), None)),
            None => self.source_of(TabPlace::Host(id), false, cx),
        };
        if let Some((source, system)) = source {
            self.put_beside(source, system, is_beside, window, cx);
        }
    }

    fn may_split(&self, is_beside: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.tabs.get(self.active).filter(|_| !self.is_start) else {
            return false;
        };
        let refusal = tab.refusal(is_beside, cx);
        if let Some(why) = refusal {
            window.push_notification(why, cx);
        }
        refusal.is_none()
    }

    pub(super) fn whole_place_of(&self, tab: &Tab, cx: &App) -> WholeTab {
        let kept = tab.terminal.read(cx).kept().map(str::to_owned);
        (self.place_of(tab, cx), kept, self.split_of(tab, cx))
    }

    fn split_of(&self, tab: &Tab, cx: &App) -> Option<SplitPlace> {
        let index = |id: u64| tab.index(id).unwrap_or_default() as u64;
        (tab.panes.len() > 1).then(|| SplitPlace {
            panes: tab.panes.iter().map(|one| self.place_of(one, cx)).collect(),
            tree: tab.tree.renamed(&index),
            active: tab.active,
            kept: kept_by(tab.panes.iter(), cx),
        })
    }

    pub(super) fn splits(&self, cx: &App) -> BTreeMap<usize, SplitPlace> {
        let tabs = self.tabs.iter().enumerate();
        tabs.filter_map(|(ix, tab)| Some((ix, self.split_of(tab, cx)?)))
            .collect()
    }

    /// A tab from before. Its servers wait for a click.
    pub(super) fn reopen(
        &mut self,
        (tab, kept, split): WholeTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(split) = split else {
            if let Some((source, system)) = self.source_of(tab, true, cx) {
                self.add_tab(source, system, window, cx);
                if let Some((tab, kept)) = self.tabs.last().zip(kept) {
                    let terminal = tab.terminal.clone();
                    terminal.update(cx, |terminal, _| terminal.come_back_to(kept));
                }
            }
            return;
        };
        // Panes on one server have one connection.
        let mut known: Vec<(TabPlace, Source)> = Vec::new();
        let mut panes = Vec::new();
        for (ix, place) in split.panes.into_iter().enumerate() {
            let one = known.iter().find(|(other, _)| *other == place);
            let source = match one {
                Some((_, source @ Source::Server(_))) => Some((source.clone(), None)),
                _ => self.source_of(place.clone(), true, cx),
            };
            panes.push(source.map(|(source, system)| {
                known.push((place, source.clone()));
                let pane = self.new_pane(source, system, window, cx);
                if let Some(kept) = split.kept.get(&ix).cloned() {
                    pane.terminal
                        .update(cx, |terminal, _| terminal.come_back_to(kept));
                }
                pane
            }));
        }
        // A server that is no longer in the list has none. Its number is one that no pane has.
        let ids: Vec<u64> = panes
            .iter()
            .map(|one| one.as_ref().map_or(0, |one| one.id))
            .collect();
        let mut tree = split
            .tree
            .renamed(&|ix| match usize::try_from(ix).map(|ix| ids.get(ix)) {
                Ok(Some(id)) => *id,
                _ => 0,
            });
        while tree.remove(0) {}
        let active = ids.get(split.active).copied();
        let panes: Vec<_> = panes.into_iter().flatten().collect();
        // With nobody left there is nothing to come back to.
        if let Some(tab) = Tab::of(panes, tree, active) {
            self.tabs.push(tab);
        }
    }

    fn go(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active).filter(|_| !self.is_start) else {
            return;
        };
        let next = tab.tree.next_to(tab.id, way);
        if let Some(pane) = next.and_then(|id| tab.index(id)) {
            tab.turn_to(pane);
            self.activate(self.active, window, cx);
        }
    }

    pub(crate) fn toggle_whole(&mut self, cx: &mut Context<Self>) {
        let tab = self.tabs.get_mut(self.active).filter(|_| !self.is_start);
        if let Some(tab) = tab.filter(|tab| tab.panes.len() > 1) {
            tab.is_whole = !tab.is_whole;
            cx.notify();
        }
    }

    pub(super) fn close_pane(
        &mut self,
        terminal: Entity<Terminal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end = End::Pane(terminal.clone());
        if self.may_leave(&end, window, cx) && self.may_end(end, window, cx) {
            self.close_pane_now(&terminal, window, cx);
        }
    }

    pub(super) fn close_pane_now(
        &mut self,
        terminal: &Entity<Terminal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((ix, gone)) = self.find_pane(terminal) else {
            return;
        };
        let tab = &mut self.tabs[ix];
        if tab.panes.len() == 1 {
            self.close_now(ix, window, cx);
            return;
        }
        let (id, active) = (tab.panes[gone].id, tab.id);
        let place = tab.tree.ids().iter().position(|one| *one == id);
        tab.tree.remove(id);
        let ids = tab.tree.ids();
        // The one that was before it gets the keys, if it had them.
        let before = place.unwrap_or_default().saturating_sub(1);
        let next = if active == id {
            ids.get(before).copied()
        } else {
            Some(active)
        };
        tab.active = 0;
        let pane = tab.panes.remove(gone);
        end_session(&pane, cx);
        tab.active = next.and_then(|id| tab.index(id)).unwrap_or_default();
        tab.is_whole = false;
        self.follow_together(window, cx);
        if ix == self.active && !self.is_start {
            self.activate(ix, window, cx);
        }
        cx.notify();
    }

    pub(super) fn listen_for_panes<E: InteractiveElement>(&self, root: E, cx: &Context<Self>) -> E {
        root.on_action(cx.listener(|this, _: &SplitRight, window, cx| {
            this.split(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
            this.split(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SplitRightWith, window, cx| {
            this.choose_pane(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SplitDownWith, window, cx| {
            this.choose_pane(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &TypeTogether, window, cx| {
            this.toggle_together(window, cx);
        }))
        .on_action(cx.listener(|this, _: &PaneLeft, window, cx| this.go(Way::Left, window, cx)))
        .on_action(cx.listener(|this, _: &PaneRight, window, cx| this.go(Way::Right, window, cx)))
        .on_action(cx.listener(|this, _: &PaneUp, window, cx| this.go(Way::Up, window, cx)))
        .on_action(cx.listener(|this, _: &PaneDown, window, cx| this.go(Way::Down, window, cx)))
        .on_action(cx.listener(|this, _: &ToggleWholeTab, _, cx| this.toggle_whole(cx)))
    }

    /// Whose it is, and whether it works.
    pub(super) fn dot_of(&self, pane: &Pane, cx: &App) -> (Hsla, Dot) {
        let colors = cx.theme();
        let connection = pane.connection(cx).map(|connection| connection.read(cx));
        let is_running = pane.local.is_some() || *pane.terminal.read(cx).state() == State::Runs;
        let is_full = is_running && connection.is_none_or(Connection::works);
        let shape = match connection {
            _ if is_full => Dot::Full,
            Some(connection) if !connection.works() => connection.dot(),
            _ => Dot::Hollow,
        };
        let host = pane.host(cx).and_then(|id| self.host(id, cx));
        let own = host.and_then(|host| host.options.bookmark.color);
        let color = match connection {
            // White belongs to no folder.
            Some(connection) if connection.question().is_some() => colors.foreground,
            Some(connection) if connection.is_lost() => colors.danger,
            Some(connection) => self.color_of(connection, cx),
            None => own.map_or_else(theme::this_computer, |own| theme::folder(Some(own))),
        };
        (color, shape)
    }

    pub(super) fn render_panes(&self, tab: &Tab, cx: &Context<Self>) -> AnyElement {
        if tab.panes.len() == 1 && !self.is_together(&tab.terminal) {
            return tab.view.clone().into_any_element();
        }
        if tab.is_whole {
            let place = v_flex().size_full().p(theme::PANE_GAP);
            return place
                .child(self.render_pane(tab.active, tab, cx))
                .into_any_element();
        }
        let ids = tab.tree.places().into_iter();
        let panes = ids.filter_map(|(id, rect)| {
            let place = div()
                .absolute()
                .left(relative(rect.x))
                .top(relative(rect.y))
                .w(relative(rect.width))
                .h(relative(rect.height))
                .p(theme::PANE_GAP);
            Some(place.child(self.render_pane(tab.index(id)?, tab, cx)))
        });
        let edges = tab.tree.edges().into_iter().enumerate();
        let edges = edges.map(|(ix, edge)| Self::render_edge(ix, edge, tab, cx));
        let (moving, ending) = (cx.entity(), cx.entity());
        let least = tab
            .view
            .read(cx)
            .room_for(theme::PANE_COLUMNS, theme::PANE_LINES);
        div()
            .id("panes")
            .relative()
            .size_full()
            .children(panes)
            .children(edges)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if !phase.bubble() {
                                return;
                            }
                            let at = event.position - bounds.origin;
                            let part = |at, all| f32::from(at) / f32::from(all);
                            let at = [
                                part(at.x, bounds.size.width),
                                part(at.y, bounds.size.height),
                            ];
                            let least = [
                                part(least.width, bounds.size.width),
                                part(least.height, bounds.size.height),
                            ];
                            let is_held = event.pressed_button == Some(MouseButton::Left);
                            moving.update(cx, |this, cx| this.move_edge(at, least, is_held, cx));
                        });
                        window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                            ending.update(cx, |this, _| this.let_go());
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .into_any_element()
    }

    fn move_edge(&mut self, at: [f32; 2], least: [f32; 2], is_held: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if !is_held {
            // It went up where the window could not see it.
            tab.held = None;
        }
        if let Some(edge) = &tab.held {
            let way = usize::from(!edge.is_beside);
            tab.tree.move_edge(edge, at[way], least[way]);
            cx.notify();
        }
    }

    fn let_go(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.held = None;
        }
    }

    fn render_edge(
        ix: usize,
        edge: Edge,
        tab: &Tab,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let color = cx.theme().primary;
        let is_held = tab
            .held
            .as_ref()
            .is_some_and(|held| (&held.path, held.after) == (&edge.path, edge.after));
        let (rect, half) = (edge.rect, theme::PANE_EDGE / 2.);
        div()
            .id(("pane edge", ix))
            .test_support()
            .absolute()
            .left(relative(rect.x))
            .top(relative(rect.y))
            .occlude()
            .map(|line| {
                if edge.is_beside {
                    line.ml(-half)
                        .w(theme::PANE_EDGE)
                        .h(relative(rect.height))
                        .cursor_col_resize()
                } else {
                    line.mt(-half)
                        .h(theme::PANE_EDGE)
                        .w(relative(rect.width))
                        .cursor_row_resize()
                }
            })
            .hover(|line| line.bg(color.opacity(0.35)))
            .when(is_held, |line| line.bg(color.opacity(0.6)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui_kit::MouseDownEvent, _, cx| {
                    let Some(tab) = this.tabs.get_mut(this.active) else {
                        return;
                    };
                    if event.click_count == 2 {
                        tab.tree.even_out(&edge);
                        tab.held = None;
                    } else {
                        tab.held = Some(edge.clone());
                    }
                    cx.notify();
                }),
            )
    }

    fn render_pane(&self, ix: usize, tab: &Tab, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let pane = &tab.panes[ix];
        let (id, is_active) = (pane.id, ix == tab.active);
        v_flex()
            .id(("pane", id))
            .size_full()
            .overflow_hidden()
            .rounded(colors.radius)
            .border_1()
            .border_color(if self.is_together(&pane.terminal) {
                colors.warning
            } else if is_active {
                colors.primary
            } else {
                colors.border
            })
            .child(self.render_head(pane, tab, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .capture_any_mouse_down(
                        cx.listener(move |this, _, window, cx| this.turn_to(id, window, cx)),
                    )
                    .child(pane.view.clone()),
            )
    }

    fn render_head(&self, pane: &Pane, tab: &Tab, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let (color, shape) = self.dot_of(pane, cx);
        let place = tab.in_order().position(|one| one.id == pane.id);
        let place = place.unwrap_or_default();
        let (id, terminal) = (pane.id, pane.terminal.clone());
        let terminal_here = pane.terminal.read(cx);
        let folder = terminal_here.folder();
        let folder = folder.map(|path| String::from_utf8_lossy(&path).into_owned());
        let connection = pane.connection(cx).map(|one| one.read(cx));
        let note = match connection.filter(|one| !one.works()) {
            Some(connection) => Some(connection.short_note()),
            None => matches!(terminal_here.state(), State::Ended { .. }).then(|| "ended".into()),
        };
        let quiet = |text: SharedString| {
            div()
                .min_w_0()
                .truncate()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .child(text)
        };
        let view = cx.entity();
        h_flex()
            .id(("pane head", place))
            .test_support()
            .flex_none()
            .h(theme::PANE_HEAD)
            .pl_2p5()
            .pr_1()
            .gap_2()
            .bg(colors.muted)
            .border_b_1()
            .border_color(colors.border)
            .on_click(
                cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                    this.turn_to(id, window, cx);
                    this.focus_active(window, cx);
                    if event.click_count() == 2 {
                        this.toggle_whole(cx);
                    }
                }),
            )
            .child(dot(color, shape))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .child(pane.title(cx)),
            )
            .children(
                folder.map(|folder| {
                    quiet(folder.into()).font_family(colors.mono_font_family.clone())
                }),
            )
            .child(div().flex_1())
            .children(note.map(quiet))
            .children(self.render_part(pane, place, cx))
            .child(
                controls::icon(("close pane", place))
                    .flex_none()
                    .size(theme::SEGMENT_HEIGHT)
                    .icon(IconName::X)
                    .tooltip("Close pane (Ctrl+Shift+W)")
                    .on_click(cx.listener({
                        let terminal = terminal.clone();
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_pane(terminal.clone(), window, cx);
                        }
                    })),
            )
            .context_menu(move |menu, window, cx| {
                // What the menu does is meant for this one.
                view.update(cx, |this, cx| {
                    this.turn_to(id, window, cx);
                    this.focus_active(window, cx);
                });
                let is_whole = view.read(cx).reach().is_whole;
                menu.menu("Split Right", Box::new(SplitRight))
                    .menu("Split Down", Box::new(SplitDown))
                    .menu("Split Right With…", Box::new(SplitRightWith))
                    .menu("Split Down With…", Box::new(SplitDownWith))
                    .separator()
                    .menu_with_check(
                        "One Pane in the Whole Tab",
                        is_whole,
                        Box::new(ToggleWholeTab),
                    )
                    .separator()
                    .menu("Close Pane", Box::new(ClosePane))
            })
    }

    pub(crate) fn tools_of_panes(&self, cx: &Context<Self>) -> Vec<Button> {
        let Some(tab) = self.tabs.get(self.active) else {
            return Vec::new();
        };
        let tool = |id: &'static str, icon, hint: &'static str, is_beside: bool| {
            let refusal = tab.refusal(is_beside, cx);
            controls::tool(id)
                .icon(icon)
                .disabled(refusal.is_some())
                .tooltip(refusal.unwrap_or(hint))
                .on_click(cx.listener(move |this, _, window, cx| this.split(is_beside, window, cx)))
        };
        vec![
            tool(
                "split right",
                IconName::SquareSplitHorizontal,
                "Split right (Alt+Shift++)",
                true,
            ),
            tool(
                "split down",
                IconName::SquareSplitVertical,
                "Split down (Alt+Shift+-)",
                false,
            ),
        ]
    }
}
