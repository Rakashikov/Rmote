//! How a terminal comes into sight when its server lets one in: a line of light runs down and leaves
//! the text behind it. Only once, and the text itself stands still.

use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, App, Bounds, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Styled as _, TestSupportExt as _, Window, canvas, div, fill, linear_color_stop,
    linear_gradient, point, size,
};

use crate::{light, motion, theme};

const VIVID: Duration = Duration::from_millis(850);
const PLAIN: Duration = Duration::from_millis(260);

#[derive(Default)]
pub(crate) struct Arrival {
    since: Option<Instant>,
}

impl Arrival {
    pub fn begin(&mut self, cx: &App) {
        self.since = motion::is_on(cx).then(Instant::now);
    }

    /// Lies over the terminal while it lasts. `paper` hides what has not come yet.
    pub fn render(&mut self, paper: Hsla, window: &Window, cx: &App) -> Option<AnyElement> {
        let since = self.since?;
        let is_vivid = motion::is_vivid(cx);
        let length = if is_vivid { VIVID } else { PLAIN };
        let part = motion::part(since.elapsed(), length);
        if part >= 1. {
            self.since = None;
            return None;
        }
        window.request_animation_frame();
        let cover = div()
            .id("arrival")
            .test_support()
            .absolute()
            .top_0()
            .left_0()
            .size_full();
        if !is_vivid {
            let rest = 1. - motion::settle(part);
            return Some(cover.bg(paper.opacity(rest)).into_any_element());
        }
        let picture = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| paint(bounds, part, paper, window),
        );
        Some(cover.child(picture.size_full()).into_any_element())
    }
}

fn paint(bounds: Bounds<Pixels>, part: f32, paper: Hsla, window: &mut Window) {
    // Slow at both ends.
    let way = part * part * (3. - 2. * part);
    let front = bounds.top() + bounds.size.height * way;
    let rest = Bounds::from_corners(point(bounds.left(), front), bounds.bottom_right());
    window.paint_quad(fill(rest, paper));
    // It fades out before it reaches the end.
    let strength = (1. - part).sqrt();
    let color = theme::light(part);
    let depth = theme::EDGE_DEPTH.min(front - bounds.top());
    let glow = Bounds::new(
        point(bounds.left(), front - depth),
        size(bounds.size.width, depth),
    );
    let (dark, bright) = (color.opacity(0.), color.opacity(0.16 * strength));
    let shine = linear_gradient(
        180.,
        linear_color_stop(dark, 0.),
        linear_color_stop(bright, 1.),
    );
    window.paint_quad(fill(glow, shine));
    let line = Bounds::new(
        point(bounds.left(), front - theme::HAIRLINE),
        size(bounds.size.width, theme::HAIRLINE),
    );
    window.paint_quad(fill(line, color.opacity(0.7 * strength)));
    light::comet(window, line, part, color.opacity(strength));
}
