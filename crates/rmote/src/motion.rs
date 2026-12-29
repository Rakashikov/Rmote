//! Things that move: the same levels and the same curve as in RGit.
//!
//! The text of a terminal never moves.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui_kit::{App, Bounds, IntoElement, Pixels, Styled as _, Window, canvas, point, size};
use serde::{Deserialize, Serialize};

use crate::settings;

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
