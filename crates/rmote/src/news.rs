//! Files that have just arrived: their rows light up once, and the sparks know where to fly.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use gpui_kit::{App, Bounds, Pixels, Point, UniformListScrollHandle, Window, point};

use crate::{motion, theme};

/// The sparks are on their way so long.
const LATE: Duration = Duration::from_millis(480);
const LENGTH: Duration = Duration::from_millis(1100);

#[derive(Default)]
pub(crate) struct News {
    names: HashSet<String>,
    begins: Option<Instant>,
}

impl News {
    pub fn tell(&mut self, names: HashSet<String>, cx: &App) {
        if !names.is_empty() && motion::is_smooth(cx) {
            let late = if motion::is_vivid(cx) {
                LATE
            } else {
                Duration::ZERO
            };
            self.names = names;
            self.begins = Some(Instant::now() + late);
        }
    }

    /// Call it once in every `render`.
    pub fn update(&mut self, window: &Window) {
        if let Some(begins) = self.begins {
            if begins.elapsed() >= LENGTH {
                *self = Self::default();
            } else {
                window.request_animation_frame();
            }
        }
    }

    /// How bright the row is, from 0 to 1.
    pub fn light(&self, name: &str) -> f32 {
        let begins = self.begins.filter(|_| self.names.contains(name));
        let passed = begins.and_then(|begins| Instant::now().checked_duration_since(begins));
        passed.map_or(0., |passed| {
            1. - motion::settle(motion::part(passed, LENGTH))
        })
    }
}

/// The middle of row `ix`, where its name stands. Without one it is the middle of the list, and a row
/// out of sight is at its edge.
pub(crate) fn place(list: &UniformListScrollHandle, ix: Option<usize>) -> Option<Point<Pixels>> {
    let list = list.0.borrow();
    let (bounds, offset) = (list.base_handle.bounds(), list.base_handle.offset());
    place_in(bounds, offset.y, ix)
}

fn place_in(bounds: Bounds<Pixels>, moved: Pixels, ix: Option<usize>) -> Option<Point<Pixels>> {
    if bounds.size.width <= Pixels::ZERO {
        return None;
    }
    let y = ix.map_or(bounds.center().y, |ix| {
        #[allow(clippy::cast_precision_loss, reason = "a place on the screen")]
        let down = theme::row_height() * (ix as f32 + 0.5);
        (bounds.top() + moved + down).clamp(bounds.top(), bounds.bottom())
    });
    Some(point(bounds.left() + bounds.size.width * 0.3, y))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use gpui_kit::size;

    use super::*;

    fn length(count: f32) -> Pixels {
        Pixels::from(count)
    }

    #[test]
    fn a_row_out_of_sight_is_at_the_edge() {
        let bounds = Bounds::new(
            point(length(100.), length(50.)),
            size(length(200.), length(280.)),
        );
        let y = |moved, ix| place_in(bounds, length(moved), ix).unwrap().y;
        assert_eq!(y(0., Some(0)), length(64.));
        assert_eq!(y(-28., Some(2)), length(92.));
        assert_eq!(y(0., Some(90)), length(330.));
        assert_eq!(y(-280., Some(0)), length(50.));
        assert_eq!(y(0., None), length(190.));
        assert_eq!(place_in(Bounds::default(), length(0.), None), None);
    }
}
