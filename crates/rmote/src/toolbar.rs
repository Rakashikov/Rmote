//! What can be done with the tab in sight, below the title bar.

use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{ActiveTheme as _, Disableable as _, Icon, button::Button, h_flex},
    div,
    prelude::FluentBuilder as _,
};

use crate::{controls, theme, workspace::Workspace};

impl Workspace {
    pub(crate) fn render_toolbar(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        // In a small window the pictures have to do. Every button has a tooltip.
        let has_words = window.viewport_size().width >= theme::WORDS_WIDTH;
        let (has_tab, is_remote) = (self.has_tab(), self.is_remote(cx));
        h_flex()
            .id("toolbar")
            .test_support()
            .flex_none()
            .h(theme::TOOLBAR_HEIGHT)
            .px_2p5()
            .gap_1()
            .border_b_1()
            .border_color(colors.border)
            .child(
                Button::new("new connection")
                    .h(theme::CONTROL_HEIGHT)
                    .icon(IconName::Plus)
                    .tooltip("Add a server and connect to it")
                    .when(has_words, |button| button.label("New connection"))
                    .on_click(cx.listener(|this, _, window, cx| this.add_host(window, cx))),
            )
            .when(has_tab, |bar| {
                bar.child(
                    controls::tool("duplicate")
                        .icon(IconName::Copy)
                        .tooltip("The same in another tab (Ctrl+Shift+D)")
                        .when(has_words, |button| button.label("Duplicate"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.duplicate_active(window, cx);
                        })),
                )
            })
            .when(is_remote, |bar| {
                bar.child(
                    controls::tool("reconnect")
                        .icon(IconName::RefreshCw)
                        .tooltip("End this connection and begin a new one")
                        .when(has_words, |button| button.label("Reconnect"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reconnect_active(window, cx);
                        })),
                )
            })
            .when(self.can_hide_files(cx), |bar| {
                bar.child(
                    controls::tool("toggle files")
                        .icon(IconName::PanelRight)
                        .disabled(!has_words)
                        .tooltip(if has_words {
                            "Show or hide the files of the server (Ctrl+Shift+E)"
                        } else {
                            "A wider window has room for the files of the server"
                        })
                        .when(self.shows_files(), |button| button.bg(colors.list_active))
                        .when(has_words, |button| button.label("Files"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_files(window, cx);
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                h_flex()
                    .id("search")
                    .test_support()
                    .w(theme::SEARCH_WIDTH)
                    .min_w_0()
                    .h(theme::CONTROL_HEIGHT)
                    .px_2p5()
                    .gap_2()
                    .rounded(colors.radius)
                    .border_1()
                    .border_color(colors.input)
                    .bg(colors.muted)
                    .text_color(colors.muted_foreground)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.show_palette(window, cx)))
                    .child(Icon::new(IconName::Search))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child("Find a host or run a command"),
                    )
                    .child(div().flex_none().child("Ctrl K")),
            )
            .child(
                controls::icon("settings")
                    .icon(IconName::Settings)
                    .tooltip("Settings (Ctrl+,)")
                    .on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx))),
            )
    }
}
