//! Things that move: the same levels and the same curve as in RGit.
//!
//! The text of a terminal never moves.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, Bounds, Global, IntoElement, Pixels, Styled as _, Window, canvas, point, size,
};
use serde::{Deserialize, Serialize};

use crate::{settings, theme};

/// How much moves, from nothing to everything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Motion {
    Off,
    /// Things fade in and glide to their place, and that is all.
    Subtle,
    /// Lines run, dots breathe.
    Smooth,
    /// Sparks and light when something was done.
    #[default]
    Vivid,
    /// Lights on all lines, and a faint one behind everything.
    Wild,
}

impl Motion {
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Subtle,
        Self::Smooth,
        Self::Vivid,
        Self::Wild,
    ];

    pub fn about(self) -> &'static str {
        match self {
            Self::Off => "Nothing moves",
            Self::Subtle => "Things fade in and glide to their place",
            Self::Smooth => "The line to a server runs while it connects",
            Self::Vivid => "Sparks and light when something was done",
            Self::Wild => "Lights on every line. Needs more power",
        }
    }
}

pub fn level(cx: &App) -> Motion {
    settings::get(cx).animations
}

pub fn is_on(cx: &App) -> bool {
    level(cx) > Motion::Off
}

/// Whether things may move that nobody has touched.
pub fn is_smooth(cx: &App) -> bool {
    level(cx) >= Motion::Smooth
}

pub fn is_vivid(cx: &App) -> bool {
    level(cx) >= Motion::Vivid
}

/// Between two pictures of what moves slowly by itself.
pub const BEAT: Duration = Duration::from_millis(50);

/// Without the mouse and the keyboard for this long, nobody is looking.
const REST: Duration = Duration::from_secs(20);

/// For what goes round and round, wherever it began.
pub fn clock() -> Duration {
    static BEGAN: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    BEGAN.elapsed()
}

struct Touched(Instant);

impl Global for Touched {}

/// The user is here: what moves by itself may go on.
pub fn touch(cx: &mut App) {
    let rested = !is_touched(cx);
    let now = cx.background_executor().now();
    cx.set_global(Touched(now));
    if rested {
        // What stood still asks for its next picture only when it is drawn.
        cx.refresh_windows();
    }
}

fn is_touched(cx: &App) -> bool {
    let now = cx.background_executor().now();
    let touched = cx.try_global::<Touched>();
    touched.is_some_and(|Touched(at)| now.saturating_duration_since(*at) < REST)
}

/// Whether what moves by itself should move: a window behind others, or one nobody
/// touches, must not cost the processor anything.
pub fn is_awake(cx: &App) -> bool {
    cx.active_window().is_some() && is_touched(cx)
}

/// The curve everything settles with: fast at first, then slower and slower.
pub fn settle(part: f32) -> f32 {
    1. - (1. - part.clamp(0., 1.)).powi(4)
}

/// How much of `length` has passed, from 0 to 1.
pub fn part(passed: Duration, length: Duration) -> f32 {
    (passed.as_secs_f32() / length.as_secs_f32()).min(1.)
}

/// Moves `value` towards `target`. Returns whether it still has to go on.
pub fn approach(value: &mut f32, target: f32, passed: f32, speed: f32, cx: &App) -> bool {
    let rest = target - *value;
    if rest.abs() < 0.01 || !is_on(cx) {
        *value = target;
        return false;
    }
    *value += rest * (1. - (-passed * speed).exp());
    true
}

/// How long a page, a list or a row needs to come in.
const ENTRY: Duration = Duration::from_millis(240);
/// The rows of a list follow one another, up to this one. The rest comes with it.
const ROW_DELAY: Duration = Duration::from_millis(14);
const ROWS: usize = 14;
/// Whoever leafs through things faster than this wants to see them, not to wait for them.
const LEAFING: Duration = Duration::from_millis(350);

/// Lets content come in when it is about something else than before. What is shown first is simply
/// there: it comes with its page.
pub struct Entrance<K> {
    shown: Option<K>,
    changed: Option<Instant>,
    /// Set while it moves.
    since: Option<Instant>,
    /// It only gets visible, where it is.
    stays: bool,
}

impl<K> Default for Entrance<K> {
    fn default() -> Self {
        Self {
            shown: None,
            changed: None,
            since: None,
            stays: false,
        }
    }
}

impl<K: PartialEq> Entrance<K> {
    /// Call it once in every `render`, with what is shown.
    pub fn update(&mut self, key: K, window: &Window, cx: &App) {
        if self.shown.as_ref() != Some(&key) {
            let is_leafing = self.changed.is_some_and(|at| at.elapsed() < LEAFING);
            let is_first = self.shown.is_none();
            let moves = is_on(cx) && !is_leafing && !is_first;
            self.since = moves.then(Instant::now);
            self.stays = !is_smooth(cx);
            self.changed = Some(Instant::now());
            self.shown = Some(key);
        }
        #[expect(clippy::cast_possible_truncation, reason = "a small constant")]
        let length = ENTRY + ROW_DELAY * ROWS as u32;
        if self.since.is_some_and(|since| since.elapsed() < length) {
            window.request_animation_frame();
        } else {
            self.since = None;
        }
    }

    /// How much of row `ix` is there, from 0 to 1. A page is row 0.
    pub fn part(&self, ix: usize) -> f32 {
        #[expect(clippy::cast_possible_truncation, reason = "at most ROWS")]
        self.since.map_or(1., |since| {
            let late = ROW_DELAY * ix.min(ROWS) as u32;
            settle(part(since.elapsed().saturating_sub(late), ENTRY))
        })
    }

    /// A whole page: it gets visible, and settles into its place.
    pub fn page(&self, page: gpui_kit::Div) -> gpui_kit::Div {
        let part = self.part(0);
        let way = if self.stays { 0. } else { 1. - part };
        page.relative().top(theme::ENTRY * 0.6 * way).opacity(part)
    }
}

/// The mark of the chosen one among several. It slides from one to the next.
#[derive(Clone)]
pub struct Slider(Rc<Slide>);

struct Slide {
    /// Where the chosen one is, inside the field.
    target: Cell<Option<Bounds<Pixels>>>,
    /// Left, top, width and height of the mark.
    at: Cell<Option<[f32; 4]>>,
    drawn: Cell<Instant>,
}

impl Default for Slider {
    fn default() -> Self {
        Self(Rc::new(Slide {
            target: Cell::default(),
            at: Cell::default(),
            drawn: Cell::new(Instant::now()),
        }))
    }
}

impl Slider {
    /// The first child of the field: everything else is drawn over it.
    pub fn mark<F>(&self, paint: F) -> impl IntoElement + use<F>
    where
        F: Fn(Bounds<Pixels>, &mut Window) + 'static,
    {
        let (before, slide) = (self.0.clone(), self.0.clone());
        canvas(
            move |_, _, _| before.target.set(None),
            move |field, (), window, cx| {
                let Some(target) = slide.target.get() else {
                    // Nothing is chosen. The next mark begins where it belongs.
                    slide.at.set(None);
                    return;
                };
                let from = target.origin - field.origin;
                let wanted = [from.x, from.y, target.size.width, target.size.height];
                let wanted = wanted.map(f32::from);
                let mut at = slide.at.get().unwrap_or(wanted);
                let passed = slide.drawn.replace(Instant::now()).elapsed();
                let passed = passed.as_secs_f32().min(0.02);
                let mut goes_on = false;
                for (value, wanted) in at.iter_mut().zip(wanted) {
                    goes_on |= approach(value, wanted, passed, 18., cx);
                }
                slide.at.set(Some(at));
                let [left, top, width, height] = at.map(Pixels::from);
                let origin = field.origin + point(left, top);
                paint(Bounds::new(origin, size(width, height)), window);
                if goes_on {
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// A child of the chosen one: tells the mark where to go.
    pub fn target(&self) -> impl IntoElement + use<> {
        let slide = self.0.clone();
        canvas(
            move |bounds, _, _| slide.target.set(Some(bounds)),
            |_, (), _, _| (),
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "the ends are exact")]
mod tests {
    use super::*;

    #[test]
    fn every_level_holds_the_one_before() {
        assert!(Motion::ALL.is_sorted());
        assert_eq!(Motion::default(), Motion::Vivid);
    }

    #[test]
    fn it_settles_at_the_end() {
        assert_eq!((settle(0.), settle(1.), settle(7.)), (0., 1., 1.));
        assert!(settle(0.5) > 0.9);
        assert_eq!(part(Duration::from_secs(9), ENTRY), 1.);
    }
}
