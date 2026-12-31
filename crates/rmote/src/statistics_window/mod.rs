//! Everything about how one server works, in a window of its own.

mod keys;
pub(crate) mod menus;
mod pages;
mod processes;
mod tables;

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _, TitleBar, h_flex,
        input::{InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};

use crate::{
    actions, controls,
    graph::{Graph, Line, MOST},
    motion::{self, Entrance, Slider},
    settings::{self, Held},
    statistics::{Page, Sight, Statistics, Track},
    theme,
};

use menus::Wanted;
use processes::{Listed, Order};

impl Page {
    pub const ALL: [Self; 9] = [
        Self::Overview,
        Self::Processor,
        Self::Memory,
        Self::Processes,
        Self::Disks,
        Self::Network,
        Self::Services,
        Self::Containers,
        Self::System,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Processor => "Processor",
            Self::Memory => "Memory",
            Self::Processes => "Processes",
            Self::Disks => "Disks",
            Self::Network => "Network",
            Self::Services => "Services",
            Self::Containers => "Containers",
            Self::System => "System",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Overview => IconName::LayoutDashboard,
            Self::Processor => IconName::Cpu,
            Self::Memory => IconName::MemoryStick,
            Self::Processes => IconName::List,
            Self::Disks => IconName::HardDrive,
            Self::Network => IconName::Network,
            Self::Services => IconName::Cog,
            Self::Containers => IconName::Container,
            Self::System => IconName::Server,
        }
    }

    fn has_graphs(self) -> bool {
        matches!(
            self,
            Self::Overview | Self::Processor | Self::Memory | Self::Disks | Self::Network
        )
    }
}

/// How far back the graphs go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Short,
    Middle,
    Long,
}

impl Span {
    const ALL: [Self; 3] = [Self::Short, Self::Middle, Self::Long];

    fn name(self) -> &'static str {
        match self {
            Self::Short => "2 min",
            Self::Middle => "10 min",
            Self::Long => "1 hour",
        }
    }

    fn seconds(self) -> f64 {
        match self {
            Self::Short => 120.,
            Self::Middle => 600.,
            Self::Long => 3600.,
        }
    }
}

pub struct StatisticsWindow {
    statistics: Entity<Statistics>,
    page: Page,
    span: Span,
    /// The right end of the graphs in this picture.
    end: f64,
    slider: Slider,
    backdrop: Entity<crate::effects::Backdrop>,
    entrance: Entrance<Page>,
    focus: FocusHandle,
    itself: AnyWindowHandle,
    search: Entity<InputState>,
    order: Order,
    only_mine: bool,
    /// The programs that fit, in their order, until something changes.
    listed: Option<Listed>,
    /// Its number, and when it began.
    chosen: Option<(u32, u64)>,
    /// The chosen service or container, by its name.
    picked: Option<String>,
    /// What came of the last order.
    notice: Option<SharedString>,
    /// Good news goes by itself.
    passing: Option<Task<()>>,
    /// What root could do instead.
    root_wish: Option<menus::Order>,
    is_acting: bool,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 4],
}

impl StatisticsWindow {
    pub fn new(
        statistics: Entity<Statistics>,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        statistics.update(cx, |this, cx| this.show_page(Some(page), cx));
        cx.on_release(|this: &mut Self, cx| {
            this.statistics
                .update(cx, |this, cx| this.show_page(None, cx));
        })
        .detach();
        Self {
            page,
            span: Span::Short,
            end: 0.,
            slider: Slider::default(),
            entrance: Entrance::default(),
            backdrop: crate::effects::Backdrop::new(false, cx),
            focus,
            itself: window.window_handle(),
            order: Order::Processor,
            only_mine: false,
            listed: None,
            chosen: None,
            picked: None,
            notice: None,
            passing: None,
            root_wish: None,
            is_acting: false,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: [
                cx.observe(&statistics, |_, _, cx| cx.notify()),
                cx.observe_global::<Held>(|_, cx| cx.notify()),
                cx.observe_window_visibility(window, |this: &mut Self, sight, _, cx| {
                    let page = sight.is_visible().then_some(this.page);
                    let statistics = this.statistics.clone();
                    statistics.update(cx, |this, cx| this.show_page(page, cx));
                }),
                cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }),
            ],
            search,
            statistics,
        }
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            self.forget_notice();
            self.picked = None;
            self.scroll = UniformListScrollHandle::new();
            let search = self.search.clone();
            search.update(cx, |search, cx| search.set_value("", window, cx));
        }
        self.statistics
            .update(cx, |this, cx| this.show_page(Some(page), cx));
        cx.notify();
    }

    fn known<'a>(&self, cx: &'a App) -> &'a Statistics {
        self.statistics.read(cx)
    }

    fn line(&self, name: &'static str, color: gpui_kit::Hsla, track: Track, cx: &App) -> Line {
        Line {
            name,
            color,
            // A little more: while the graph glides on, its left end is further back.
            points: self
                .known(cx)
                .track(track, self.span.seconds() + theme::GRAPH_GAP, MOST),
        }
    }

    fn graph(
        &self,
        id: &'static str,
        lines: Vec<Line>,
        most: Option<f64>,
        tell: fn(f64) -> String,
    ) -> AnyElement {
        Graph {
            id: id.into(),
            lines,
            span: self.span.seconds(),
            end: self.end,
            most,
            height: theme::GRAPH_HEIGHT,
            tell,
        }
        .into_any_element()
    }

    fn render_pages(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (view, itself) = (cx.entity(), self.itself);
        let statistics = self.known(cx);
        let failed = statistics.services.known().is_some_and(|services| {
            let mut all = services.all.iter();
            all.any(|one| one.state == "failed")
        });
        let is_full = statistics.rooms().is_some_and(|rooms| {
            let mut places = rooms.places.iter();
            places.any(|one| one.room.percent() >= crate::statistics::DISK[0])
        });
        let pages = Page::ALL.map(|page| {
            let view = view.clone();
            controls::Page {
                id: page.name().into(),
                icon: page.icon(),
                label: page.name(),
                is_shown: self.page == page,
                is_marked: match page {
                    Page::Processor => statistics.is_overloaded(),
                    Page::Disks => is_full,
                    Page::Services => failed,
                    _ => false,
                },
                note: None,
                pick: Box::new(move |cx| {
                    // It has to clear a field, and that needs the window.
                    let view = view.clone();
                    cx.defer(move |cx| {
                        let _ = itself.update(cx, |_, window, cx| {
                            view.update(cx, |this, cx| this.show(page, window, cx));
                        });
                    });
                }),
            }
        });
        controls::pages(&self.slider, pages, cx)
    }

    fn render_head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let statistics = self.known(cx);
        let colors = cx.theme();
        let state = match (statistics.works(cx), statistics.sight()) {
            (false, _) => match statistics.last() {
                Some(last) => format!("No connection, last seen {last}"),
                None => "No connection".to_owned(),
            },
            (true, Sight::Waiting) => "Looking…".to_owned(),
            (true, Sight::Known) => match self.page {
                Page::Services | Page::Containers => "Every 10 seconds, while it is in sight",
                Page::System => "Every minute, while it is in sight",
                _ => "",
            }
            .to_owned(),
            (true, Sight::Silent) => "The server is slow to answer".to_owned(),
            (true, Sight::Full) => "The server allows no more sessions".to_owned(),
            (true, Sight::Unknown) => String::new(),
        };
        let quiet = |text: &'static str| {
            div()
                .flex_none()
                .text_color(colors.muted_foreground)
                .child(text)
        };
        let every = settings::get(cx).window_looks_every;
        let statistics = self.statistics.clone();
        let paces = controls::action("refresh every")
            .label(format!("{every} s"))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                [1, 2, 5, 10, 30].into_iter().fold(menu, |menu, pace| {
                    let statistics = statistics.clone();
                    let item = PopupMenuItem::new(format!("{pace} s")).checked(pace == every);
                    menu.item(item.on_click(move |_, _, cx| {
                        settings::change(cx, move |choices| choices.window_looks_every = pace);
                        statistics.update(cx, |this, cx| this.change_pace(cx));
                    }))
                })
            });
        let (view, span) = (cx.entity(), self.span);
        let spans = controls::action("show last")
            .label(span.name())
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                Span::ALL.into_iter().fold(menu, |menu, one| {
                    let view = view.clone();
                    let item = PopupMenuItem::new(one.name()).checked(one == span);
                    menu.item(item.on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| {
                            this.span = one;
                            cx.notify();
                        });
                    }))
                })
            });
        let has_pace = !matches!(self.page, Page::Services | Page::Containers | Page::System);
        h_flex()
            .flex_none()
            .gap_3()
            .h(theme::CONTROL_HEIGHT)
            .child(div().font_semibold().child(self.page.name()))
            .child(
                div()
                    .id("statistics state")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.muted_foreground)
                    .child(state),
            )
            .when(has_pace, |head| {
                head.child(quiet("Refresh every")).child(paces)
            })
            .when(self.page.has_graphs(), |head| {
                head.child(quiet("Show last")).child(spans)
            })
    }

    fn render_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.known(cx).sight() == Sight::Unknown {
            return div()
                .id("statistics unknown")
                .test_support()
                .text_color(cx.theme().muted_foreground)
                .child("This server does not tell its statistics. RMote reads them on Linux.")
                .into_any_element();
        }
        // These are lists that fill the window, and scroll by themselves.
        match self.page {
            Page::Processes => return self.render_processes(cx),
            Page::Services => return self.render_services(cx),
            Page::Containers => return self.render_containers(cx),
            _ => {}
        }
        let parts = match self.page {
            Page::Processor => self.processor(cx),
            Page::Memory => self.memory(cx),
            Page::Disks => self.disks(cx),
            Page::Network => self.network(cx),
            Page::System => self.system(cx),
            _ => self.overview(cx),
        };
        v_flex()
            .id(SharedString::from(format!("page {}", self.page.name())))
            .test_support()
            .size_full()
            .overflow_y_scroll()
            .child(
                self.entrance.page(
                    v_flex()
                        .gap_4()
                        .pb_4()
                        // The bar for scrolling stands over it.
                        .pr_3()
                        .children(parts),
                ),
            )
            .into_any_element()
    }
}

impl gpui_kit::EventEmitter<Wanted> for StatisticsWindow {}

impl Focusable for StatisticsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for StatisticsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.page, window, cx);
        let (end, is_gliding) = self.known(cx).gliding_end();
        self.end = if motion::is_smooth(cx) && self.page.has_graphs() {
            if is_gliding {
                window.request_animation_frame();
            }
            end
        } else {
            self.known(cx).end()
        };
        let name = self.known(cx).name(cx);
        let page = self.render_page(cx);
        let colors = cx.theme();
        v_flex()
            .id("statistics window")
            .size_full()
            .key_context(actions::STATISTICS)
            .map(|window| Self::listen(window, cx))
            .track_focus(&self.focus)
            .bg(colors.background)
            .text_color(colors.foreground)
            .text_sm()
            .relative()
            .child(crate::effects::Backdrop::behind(&self.backdrop))
            .child(
                TitleBar::new()
                    .h(theme::TITLE_BAR_HEIGHT)
                    .child(div().font_medium().child(format!("Statistics of {name}"))),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .p_4()
                    .gap_5()
                    .items_stretch()
                    .child(self.render_pages(cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_4()
                            .child(self.render_head(cx))
                            .children(self.render_notice(cx))
                            .child(div().flex_1().min_h_0().child(page)),
                    ),
            )
    }
}
