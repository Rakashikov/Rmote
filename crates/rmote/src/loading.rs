//! What stands where something is still being read. It must not look like "there is nothing".

use std::time::{Duration, Instant};

use gpui_kit::{
    App, Bounds, IntoElement, Pixels, Styled as _, Window, canvas, component::ActiveTheme as _,
    fill, point, size,
};

use crate::{motion, theme};

/// Most folders are there before that. A flash would be worse than nothing.
const PATIENCE: Duration = Duration::from_millis(120);
const FADE: Duration = Duration::from_millis(260);
/// How long the light needs from the first row to the last.
const ROUND: Duration = Duration::from_millis(1500);
/// How much of the room the words of a row take, one row after the other.
const WORDS: [f32; 8] = [0.62, 0.41, 0.74, 0.5, 0.68, 0.35, 0.56, 0.46];

/// Whether another picture is needed after this one.
pub fn goes_on(passed: Duration, cx: &App) -> bool {
    (motion::is_smooth(cx) && motion::is_awake(cx)) || passed < PATIENCE + FADE
}

/// Rows without words, over all of the room. Call it in `render`: it moves as long as it is
/// drawn.
pub fn rows(since: Instant, window: &Window, cx: &App) -> impl IntoElement + use<> {
    let moves = motion::is_smooth(cx);
    let passed = since.elapsed();
    if goes_on(passed, cx) {
        window.request_animation_frame();
    }
    let light = motion::part(passed.saturating_sub(PATIENCE), FADE);
    let around = motion::clock().as_secs_f32() / ROUND.as_secs_f32();
    let around = moves.then(|| around.fract());
    let bar = cx.theme().muted_foreground;
    let row = theme::row_height();
    canvas(
        |_, _, _| (),
        move |all, (), window, _| {
            if light == 0. {
                return;
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a window has some hundred rows at most"
            )]
            let count = (all.size.height / row).floor().max(0.) as usize;
            for (ix, words) in (0..count).zip(WORDS.iter().cycle()) {
                #[expect(clippy::cast_precision_loss, reason = "a small number")]
                let (ix, count) = (ix as f32, count as f32);
                // A light that runs down the list, and a list that fades out below.
                let lit = around.map_or(0., |around| {
                    let distance = (ix / count - around * 1.4 + 0.2).abs();
                    (1. - distance / 0.2).max(0.)
                });
                let light = light * (1. - ix / count) * (0.1 + 0.2 * lit);
                let top = all.top() + row * ix;
                let middle = top + row / 2.;
                let left = all.left() + theme::GRID_STEP;
                let room = (all.right() - left - theme::GRID_STEP).max(Pixels::ZERO);
                let height = theme::LOADING_BAR;
                let bar_at = Bounds::new(
                    point(left, middle - height / 2.),
                    size(room.min(theme::LOADING_WIDTH) * *words, height),
                );
                window.paint_quad(fill(bar_at, bar.opacity(light)).corner_radii(height / 2.));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
