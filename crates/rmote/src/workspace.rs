//! The window: its title bar, one tab for every shell, and the status bar.

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Window,
    component::{
        ActiveTheme as _, TitleBar, h_flex, menu::AppMenuBar, status_bar::StatusBar, v_flex,
    },
    div,
};

use rmote_core::Program;

use crate::{actions::CONTEXT, logo::logo, terminal::Terminal, terminal_view::TerminalView, theme};

pub struct Workspace {
    menu_bar: Entity<AppMenuBar>,
    focus: FocusHandle,
    view: Option<Entity<TerminalView>>,
}

impl Workspace {
    pub fn new(
        programs: impl IntoIterator<Item = Program>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let view = programs.into_iter().next().map(|program| {
            let terminal = cx.new(|cx| Terminal::start(program, cx));
            cx.new(|cx| TerminalView::new(terminal, window, cx))
        });
        match &view {
            Some(view) => view.focus_handle(cx).focus(window, cx),
            None => focus.focus(window, cx),
        }
        Self {
            menu_bar: AppMenuBar::new(cx),
            focus,
            view,
        }
    }

    /// The one in sight.
    pub fn terminal(&self, cx: &App) -> Option<Entity<Terminal>> {
        Some(self.view.as_ref()?.read(cx).terminal().clone())
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        v_flex()
            .size_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .bg(colors.background)
            .text_color(colors.foreground)
            .text_sm()
            .child(
                TitleBar::new().h(theme::TITLE_BAR_HEIGHT).child(
                    h_flex()
                        .h_full()
                        .min_w_0()
                        .flex_1()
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
                        ),
                ),
            )
            .child(div().flex_1().min_h_0().children(self.view.clone()))
            .child(
                StatusBar::new().right(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(concat!("RMote ", env!("CARGO_PKG_VERSION"))),
                ),
            )
    }
}
