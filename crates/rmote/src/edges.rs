//! Narrow bars at both edges of the window. A click hides what is beside them, so that the
//! terminal gets the room.

use gpui_kit::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, Window,
    assets::IconName,
    component::{ActiveTheme as _, Disableable as _, button::Button, v_flex},
    div,
    prelude::FluentBuilder as _,
};

use crate::{controls, theme, workspace::Workspace};

impl Workspace {
    fn edge(cx: &Context<Self>) -> Div {
        v_flex()
            .flex_none()
            .h_full()
            .w(theme::EDGE_WIDTH)
            .py_1p5()
            .gap_1()
            .items_center()
            .border_color(cx.theme().border)
    }

    pub(crate) fn render_left_edge(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_on = self.shows_servers();
        let is_bare = self.is_bare(cx);
        Self::edge(cx)
            .id("left edge")
            .border_r_1()
            .child(
                controls::icon("toggle servers")
                    .icon(IconName::Server)
                    .tooltip(if is_on {
                        "Hide the servers (Ctrl+Shift+B)"
                    } else {
                        "Show the servers (Ctrl+Shift+B)"
                    })
                    .when(is_on, |button| controls::lit(button, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_servers(window, cx);
                    })),
            )
            .child(div().flex_1())
            .child(
                controls::icon("only the middle")
                    .icon(if is_bare {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    })
                    .tooltip(if is_bare {
                        "Bring both sides back (Ctrl+Shift+M)"
                    } else {
                        "Hide both sides (Ctrl+Shift+M)"
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sides(window, cx))),
            )
    }

    /// Only beside something that has files to hide.
    pub(crate) fn render_right_edge(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if !self.reach().can_hide_files {
            return None;
        }
        let has_room = self.has_room_for_files(window);
        let is_on = self.shows_files() && has_room;
        let files: Button = controls::icon("toggle files")
            .icon(IconName::Folder)
            .disabled(!has_room)
            .tooltip(match (has_room, is_on) {
                (false, _) => "A wider window has room for the files of the server",
                (true, true) => "Hide the files of the server (Ctrl+Shift+E)",
                (true, false) => "Show the files of the server (Ctrl+Shift+E)",
            })
            .when(is_on, |button| controls::lit(button, cx))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_files(window, cx)));
        Some(Self::edge(cx).id("right edge").border_l_1().child(files))
    }
}
