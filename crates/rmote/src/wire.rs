//! The line between this computer and a server: solid while the connection works, dashed while it
//! does not. The same rule as for the branches in RGit.

use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    TestSupportExt as _,
    component::{ActiveTheme as _, StyledExt as _, h_flex},
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::Status;

use crate::{connection::Connection, theme};

pub fn wire(connection: &Connection, cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let works = connection.works();
    let is_broken = matches!(
        connection.status(),
        Status::Lost { .. } | Status::Refused { .. }
    );
    let color = if is_broken {
        colors.danger
    } else {
        colors.primary
    };
    let dot = |color, is_full: bool| {
        div()
            .flex_none()
            .size(theme::DOT_SIZE)
            .rounded_full()
            .border_1()
            .border_color(color)
            .when(is_full, |dot| dot.bg(color))
    };
    let dashes = if works { 1 } else { theme::WIRE_DASHES };
    let line = h_flex()
        .flex_1()
        .gap(theme::WIRE_GAP)
        .children((0..dashes).map(|_| div().flex_1().h(theme::MARK_WIDTH).bg(color)));
    h_flex()
        .id("wire")
        .test_support()
        .flex_none()
        .h(theme::WIRE_HEIGHT)
        .pl(theme::TERMINAL_EDGE)
        .pr(theme::TERMINAL_EDGE)
        .gap_3()
        .border_b_1()
        .border_color(colors.border)
        .child(
            div()
                .flex_none()
                .text_color(colors.muted_foreground)
                .child("This PC"),
        )
        .child(
            h_flex()
                .flex_none()
                .w(theme::WIRE_WIDTH)
                .child(dot(colors.muted_foreground, false))
                .child(line)
                .child(dot(color, works)),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(connection.name()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(colors.muted_foreground)
                .child(connection.address().to_string()),
        )
        .child(
            div()
                .flex_none()
                .text_color(if is_broken {
                    colors.danger
                } else {
                    colors.muted_foreground
                })
                .child(connection.note()),
        )
}
