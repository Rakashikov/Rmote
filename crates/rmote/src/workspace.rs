//! The window: its title bar, one tab for every shell, and the status bar.

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _, TitleBar, h_flex,
        menu::{AppMenuBar, DropdownMenu as _, PopupMenuItem},
        status_bar::StatusBar,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::Program;

use crate::{
    actions::{CONTEXT, CloseTab, NewTab, NextTab, PreviousTab},
    controls,
    logo::logo,
    terminal::{State, Terminal, TerminalEvent},
    terminal_view::TerminalView,
    theme,
};

pub struct Workspace {
    menu_bar: Entity<AppMenuBar>,
    /// Has the keys while there is no tab.
    focus: FocusHandle,
    tabs: Vec<Tab>,
    active: usize,
    /// With many tabs only some are in sight.
    scroll: ScrollHandle,
    /// What can be started here.
    programs: Vec<Program>,
}

struct Tab {
    name: SharedString,
    terminal: Entity<Terminal>,
    view: Entity<TerminalView>,
    _subscription: Subscription,
}

impl Workspace {
    pub fn new(
        programs: impl IntoIterator<Item = Program>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            menu_bar: AppMenuBar::new(cx),
            focus,
            tabs: Vec::new(),
            active: 0,
            scroll: ScrollHandle::new(),
            programs: vec![Program::powershell()],
        };
        for program in programs {
            this.open(program, window, cx);
        }
        this
    }

    /// Asks Windows what can be started. That takes a moment, so it happens beside everything else.
    pub fn read_programs(&mut self, cx: &mut Context<Self>) {
        let reading = cx
            .background_executor()
            .spawn(async { rmote_core::programs() });
        cx.spawn(async move |this, cx| {
            let programs = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.programs = programs;
                cx.notify();
            });
        })
        .detach();
    }

    /// How many tabs there are.
    pub fn count(&self) -> usize {
        self.tabs.len()
    }

    /// The one in sight.
    pub fn terminal(&self) -> Option<&Entity<Terminal>> {
        self.tabs.get(self.active).map(|tab| &tab.terminal)
    }

    pub fn open(&mut self, program: Program, window: &mut Window, cx: &mut Context<Self>) {
        let name = program.name.clone().into();
        let terminal = cx.new(|cx| Terminal::start(program, cx));
        let view = cx.new(|cx| TerminalView::new(terminal.clone(), window, cx));
        let subscription = cx.subscribe(&terminal, |_, _, event, cx| match event {
            TerminalEvent::Title | TerminalEvent::State | TerminalEvent::Size => cx.notify(),
            TerminalEvent::Copy(_) => {}
        });
        self.tabs.push(Tab {
            name,
            terminal,
            view,
            _subscription: subscription,
        });
        self.activate(self.tabs.len() - 1, window, cx);
    }

    /// Ends the program in it, too.
    pub fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.tabs.remove(ix);
        // The neighbour comes into sight, or the same tab stays there.
        let is_before = ix < self.active;
        let active = self.active - usize::from(is_before);
        self.activate(active.min(self.tabs.len().saturating_sub(1)), window, cx);
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = ix;
        self.scroll.scroll_to_item(ix);
        self.focus_active(window, cx);
        // A menu gives the focus back to where it was opened, after it has done what it was asked
        // for. That tab may be out of sight by now, or gone.
        cx.defer_in(window, Self::focus_active);
        cx.notify();
    }

    fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = match self.tabs.get(self.active) {
            Some(tab) => tab.view.focus_handle(cx),
            None => self.focus.clone(),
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
        let is_active = ix == self.active;
        let runs = *tab.terminal.read(cx).state() == State::Runs;
        let title = tab.terminal.read(cx).title();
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
                    row.bg(colors.list_active).child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(theme::MARK_WIDTH)
                            .bg(colors.list_active_border),
                    )
                } else {
                    row.text_color(colors.muted_foreground)
                        .hover(|row| row.bg(colors.list_hover))
                }
            })
            .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| this.close(ix, window, cx)),
            )
            // Full while the program runs, as the dots of commits in RGit.
            .child(
                div()
                    .flex_none()
                    .size(theme::DOT_SIZE)
                    .rounded_full()
                    .border_1()
                    .map(|dot| {
                        if runs {
                            dot.border_color(colors.primary).bg(colors.primary)
                        } else {
                            dot.border_color(colors.muted_foreground)
                        }
                    }),
            )
            .child(div().flex_1().min_w_0().truncate().child(tab.name.clone()))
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
    }

    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let programs = self.programs.clone();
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
                    .h_full()
                    .min_w_0()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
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

    /// Without a tab there is the choice of what to start.
    fn render_start(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let programs = self.programs.iter().map(|program| {
            let started = program.clone();
            h_flex()
                .id(SharedString::from(format!("start {}", program.name)))
                .test_support()
                .h(theme::START_ROW_HEIGHT)
                .px_3()
                .gap_3()
                .rounded(colors.radius)
                .hover(|row| row.bg(colors.list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open(started.clone(), window, cx);
                }))
                .child(
                    gpui_kit::component::Icon::new(IconName::Terminal)
                        .text_color(colors.muted_foreground),
                )
                .child(program.name.clone())
        });
        v_flex().size_full().items_center().justify_center().child(
            v_flex()
                .w(theme::START_WIDTH)
                .gap_1()
                .child(
                    div()
                        .px_3()
                        .pb_2()
                        .text_base()
                        .font_semibold()
                        .child("Start a shell"),
                )
                .children(programs),
        )
    }

    fn render_status(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let said = match self.tabs.get(self.active) {
            Some(tab) => {
                let size = tab.terminal.read(cx).size();
                vec![
                    tab.name.clone(),
                    "UTF-8".into(),
                    format!("{} × {}", size.columns, size.lines).into(),
                ]
            }
            None => vec![concat!("RMote ", env!("CARGO_PKG_VERSION")).into()],
        };
        StatusBar::new().right(
            h_flex()
                .gap_4()
                .text_size(theme::SMALL_TEXT)
                .text_color(cx.theme().muted_foreground)
                .children(said),
        )
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        // The bar would grow with its tabs and push the buttons of the window out of it.
        let bar = window.viewport_size().width - theme::TITLE_BAR_SIDES;
        let middle = match self.tabs.get(self.active) {
            Some(tab) => tab.view.clone().into_any_element(),
            None => self.render_start(cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .key_context(CONTEXT)
            // Beside a tab it would take the keys with every click on the bars around it.
            .when(self.tabs.is_empty(), |this| this.track_focus(&self.focus))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                this.open(Program::powershell(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close(this.active, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.step(this.tabs.len().saturating_sub(1), window, cx);
            }))
            .bg(colors.background)
            .text_color(colors.foreground)
            .text_sm()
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
            .child(div().flex_1().min_h_0().child(middle))
            .child(self.render_status(cx))
    }
}
