//! The statistics of the servers: the bar below the tab in sight, and a window for each server.

use std::collections::HashMap;

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, EntityId, WeakEntity, Window,
    WindowBounds, WindowOptions, component::TitleBar,
};

use super::Workspace;
use crate::{
    connection::Connection,
    settings,
    settings_window::Section,
    statistics::{Page, Statistics},
    statistics_bar::{Customize, ShowPage, StatisticsBar},
    statistics_window::{StatisticsWindow, menus::Wanted},
    terminal::Source,
    terminal_view::{OpenPath, Reveal},
    theme,
};

#[derive(Default)]
pub(super) struct Works {
    /// By the connection.
    bars: HashMap<EntityId, Entity<StatisticsBar>>,
    windows: HashMap<EntityId, (AnyWindowHandle, WeakEntity<StatisticsWindow>)>,
    /// Windows on their way, and the page that was asked for last.
    opening: HashMap<EntityId, Page>,
}

impl Workspace {
    /// The server of the tab in sight. The start page has none.
    fn server_in_sight(&self, cx: &App) -> Option<Entity<Connection>> {
        let connection = self.connection(cx)?;
        let is_told = self.reach().has_tab && connection.read(cx).ftp().is_none();
        is_told.then(|| connection.clone())
    }

    fn bar_of(
        &mut self,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<StatisticsBar> {
        if let Some(bar) = self.works.bars.get(&connection.entity_id()) {
            return bar.clone();
        }
        let statistics = cx.new(|cx| Statistics::new(connection, cx));
        let bar = cx.new(|cx| StatisticsBar::new(statistics, cx));
        let id = connection.entity_id();
        cx.subscribe_in(&bar, window, move |this, _, ShowPage(page), window, cx| {
            this.show_works(id, *page, window, cx);
        })
        .detach();
        cx.subscribe_in(&bar, window, |this, _, _: &Customize, window, cx| {
            this.show_settings_of(Section::Statistics, window, cx);
        })
        .detach();
        self.works.bars.insert(id, bar.clone());
        bar
    }

    /// Only the server in sight is asked. Those whose last tab was closed are forgotten.
    pub(super) fn follow_statistics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let held: Vec<_> = self
            .panes()
            .filter_map(|pane| Some(pane.connection(cx)?.entity_id()))
            .collect();
        self.works.bars.retain(|id, _| held.contains(id));
        let is_wanted = settings::get(cx).shows_statistics && window.visibility().is_visible();
        let shown = self.server_in_sight(cx).filter(|_| is_wanted);
        if let Some(connection) = &shown {
            self.bar_of(connection, window, cx);
        }
        let shown = shown.map(|connection| connection.entity_id());
        let is_split = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.panes.len() > 1);
        for (id, bar) in &self.works.bars {
            bar.update(cx, |bar, cx| bar.name_itself(is_split, cx));
            let statistics = bar.read(cx).statistics().clone();
            statistics.update(cx, |this, cx| this.show_in_bar(shown == Some(*id), cx));
        }
    }

    pub(super) fn statistics_bar(&self, cx: &App) -> Option<Entity<StatisticsBar>> {
        let connection = self.server_in_sight(cx)?;
        let bar = self.works.bars.get(&connection.entity_id());
        bar.filter(|_| settings::get(cx).shows_statistics).cloned()
    }

    /// The window of the server in sight. `None` leaves the page that it shows.
    pub(crate) fn show_statistics(
        &mut self,
        page: Option<Page>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = self.server_in_sight(cx) else {
            return;
        };
        self.show_statistics_of(&connection, page, window, cx);
    }

    pub(crate) fn show_statistics_of(
        &mut self,
        connection: &Entity<Connection>,
        page: Option<Page>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bar_of(connection, window, cx);
        let id = connection.entity_id();
        let known = self.works.windows.get(&id);
        let known = known.and_then(|(_, view)| Some(view.upgrade()?.read(cx).page()));
        let page = page.or(known).unwrap_or(Page::Overview);
        self.show_works(id, page, window, cx);
    }

    /// What the window of a server wants from this one, which comes to the front for it.
    fn do_beside(
        &mut self,
        id: EntityId,
        wanted: &Wanted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_it = |pane: &&super::Pane| {
            let connection = pane.connection(cx);
            connection.is_some_and(|connection| connection.entity_id() == id)
        };
        // The one with the keys, if it is one of several.
        let active = self.tabs.get(self.active).map(|tab| &**tab);
        let Some(pane) = active
            .filter(|pane| is_it(pane))
            .or_else(|| self.panes().find(is_it))
        else {
            return;
        };
        let (connection, view) = (pane.connection(cx).cloned(), pane.view.clone());
        let Some((tab, pane)) = self.find_pane(&pane.terminal.clone()) else {
            return;
        };
        self.go_to(tab, pane, window, cx);
        window.activate_window();
        match wanted {
            Wanted::Folder(path) => {
                let wanted = OpenPath {
                    path: path.clone(),
                    is_folder: true,
                    act: Reveal::Show,
                };
                self.open_path(&view, &wanted, window, cx);
            }
            Wanted::Shell(command) => {
                if let Some(connection) = connection {
                    self.begin_with = Some(command.clone());
                    self.open_source(Source::Server(connection), window, cx);
                }
            }
        }
    }

    fn show_works(
        &mut self,
        id: EntityId,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((there, view)) = self.works.windows.get(&id) {
            let view = view.clone();
            let raised = there.update(cx, |_, window, cx| {
                window.activate_window();
                view.update(cx, |this, cx| this.show(page, window, cx))
            });
            if matches!(raised, Ok(Ok(()))) {
                return;
            }
        }
        let Some(bar) = self.works.bars.get(&id) else {
            return;
        };
        // A second click comes before the window does.
        if self.works.opening.insert(id, page).is_some() {
            return;
        }
        let statistics = bar.read(cx).statistics().clone();
        let name = statistics.read(cx).name(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, theme::statistics_size(), cx)),
            window_min_size: Some(theme::window_least()),
            ..TitleBar::window_options()
        };
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title(&format!("Statistics of {name}"));
            cx.new(|cx| StatisticsWindow::new(statistics, page, window, cx))
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = opening.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let wanted = this.works.opening.remove(&id);
                let Ok((there, view)) = opened else {
                    return;
                };
                cx.subscribe_in(
                    &view,
                    window,
                    move |this, _, wanted: &Wanted, window, cx| {
                        this.do_beside(id, wanted, window, cx);
                    },
                )
                .detach();
                this.works.windows.insert(id, (there, view.downgrade()));
                if let Some(wanted) = wanted.filter(|wanted| *wanted != page) {
                    this.show_works(id, wanted, window, cx);
                }
            });
        })
        .detach();
    }

    /// How the server in sight works.
    pub fn statistics(&self, cx: &App) -> Option<Entity<Statistics>> {
        let connection = self.server_in_sight(cx)?;
        let bar = self.works.bars.get(&connection.entity_id())?;
        Some(bar.read(cx).statistics().clone())
    }

    /// Those that are open.
    pub fn statistics_windows(&self) -> Vec<AnyWindowHandle> {
        self.works
            .windows
            .values()
            .map(|(there, _)| *there)
            .collect()
    }
}
