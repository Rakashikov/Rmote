//! The line between this computer and a server: solid while the connection works, dashed while it
//! does not. The same rule as for the branches in RGit. The dashes run while it is on its way.

use std::time::Duration;

use gpui_kit::{
    App, Bounds, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    SharedString, Styled as _, TestSupportExt as _, Window, canvas,
    component::{ActiveTheme as _, StyledExt as _, h_flex},
    div, fill, point,
    prelude::FluentBuilder as _,
    size,
};
use rmote_core::Status;

use crate::{
    connection::Connection,
    controls::{Dot, dot},
    effects::{self, Spot},
    light,
    motion::{self, Motion},
    theme,
};

/// How long a dash needs to the place of the next one.
const STEP: Duration = Duration::from_millis(320);
/// How long a light needs along the line.
const WAY: Duration = Duration::from_millis(2600);
/// How long a breath takes.
const BREATH: Duration = Duration::from_millis(3200);

/// From 0 to 1, again and again.
fn round(length: Duration) -> f32 {
    (motion::clock().as_secs_f32() / length.as_secs_f32()).fract()
}

/// `color` is that of the folder the server is in, `through` the one in between.
pub fn wire(
    connection: &Connection,
    color: Hsla,
    through: Option<SharedString>,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let works = connection.works();
    let is_broken = matches!(
        connection.status(),
        Status::Lost { .. } | Status::Refused { .. }
    );
    let is_on_its_way = matches!(connection.status(), Status::Connecting | Status::SigningIn);
    let color = if is_broken { colors.danger } else { color };
    let runs = is_on_its_way && motion::is_smooth(cx) && motion::is_awake(cx);
    if runs {
        window.request_animation_frame();
    }
    let shift = if runs { round(STEP) } else { 0. };
    let level = motion::level(cx);
    let comet = (works && level == Motion::Wild).then(|| round(WAY));
    let breath = (works && motion::is_smooth(cx)).then(|| round(BREATH));
    let line = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            paint(window, bounds, color, works, shift);
            if let Some(part) = comet {
                light::comet(window, bounds, part, theme::bright());
            }
        },
    )
    .flex_1()
    .h_full();
    let end = div()
        .relative()
        .flex_none()
        .child(effects::mark(Spot::Server))
        .children(breath.map(|breath| {
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let part = (breath * std::f32::consts::TAU).sin().mul_add(0.5, 0.5);
                    let radius = theme::DOT_SIZE * (0.9 + part * 0.7);
                    light::halo(window, bounds.center(), radius, color.opacity(0.5 + part));
                },
            )
            .absolute()
            .size_full()
        }))
        .child(dot(color, connection.dot()));
    let quiet = |text: SharedString| {
        div()
            .flex_none()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(text)
    };
    let since = connection.since().map(lasting);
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
                .h_full()
                .w(theme::WIRE_WIDTH)
                .child(dot(colors.muted_foreground, Dot::Hollow))
                .child(line)
                .child(end),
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
                .child(match through {
                    Some(through) => format!("{} through {through}", connection.address()),
                    None => connection.address().to_string(),
                }),
        )
        .children(since.map(|since| quiet(since.into())))
        .child(
            h_flex()
                .flex_none()
                .gap_1p5()
                .when(works, |note| {
                    note.child(dot(speed_color(connection, cx), Dot::Full))
                })
                .text_color(if is_broken {
                    colors.danger
                } else {
                    colors.muted_foreground
                })
                .child(connection.note()),
        )
}

/// Green while typing feels like at home, amber when it lags, and coral when it hurts.
pub fn speed_color(connection: &Connection, cx: &App) -> Hsla {
    let colors = cx.theme();
    match connection.status() {
        Status::Works {
            answers_in: Some(time),
        } => match time.as_millis() {
            0..120 => colors.success,
            120..400 => colors.warning,
            _ => colors.danger,
        },
        _ => colors.muted_foreground,
    }
}

/// How long something lasts already, in two units at most.
pub fn lasting(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    let (days, hours) = (minutes / 1440, minutes / 60 % 24);
    match (days, hours, minutes % 60) {
        (0, 0, 0) => "just now".to_owned(),
        (0, 0, minutes) => format!("for {minutes} min"),
        (0, hours, minutes) => format!("for {hours} h {minutes} min"),
        (days, hours, _) => format!("for {days} d {hours} h"),
    }
}

/// `shift` from 0 to 1 moves the dashes by one of them.
fn paint(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla, is_whole: bool, shift: f32) {
    let width = theme::MARK_WIDTH;
    let top = bounds.center().y - width / 2.;
    if is_whole {
        let glow = theme::MARK_WIDTH * 3.;
        let around = Bounds::new(
            point(bounds.left(), bounds.center().y - glow / 2.),
            size(bounds.size.width, glow),
        );
        window.paint_quad(fill(around, color.opacity(0.12)));
        let line = Bounds::new(point(bounds.left(), top), size(bounds.size.width, width));
        window.paint_quad(fill(line, color));
        return;
    }
    let step = theme::WIRE_DASH + theme::WIRE_GAP;
    let mut left = bounds.left() + theme::WIRE_GAP + step * (shift - 1.);
    while left < bounds.right() {
        let (from, to) = (
            left.max(bounds.left()),
            (left + theme::WIRE_DASH).min(bounds.right()),
        );
        if to > from {
            let dash = Bounds::new(point(from, top), size(to - from, width));
            window.paint_quad(fill(dash, color));
        }
        left += step;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_has_two_units_at_most() {
        let said = [30, 5 * 60, 134 * 60, 76 * 3600].map(|time| lasting(Duration::from_secs(time)));
        let wanted = ["just now", "for 5 min", "for 2 h 14 min", "for 3 d 4 h"];
        assert_eq!(said, wanted);
    }
}
