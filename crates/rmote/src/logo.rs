//! The sign of RMote: an R that is a prompt, `>`, on a stem. Its leg goes on to a hollow point, the
//! computer far away.
//!
//! `assets/rmote.svg` and `assets/rmote.ico` show the same letter to the system.

use gpui_kit::{
    Bounds, Hsla, IntoElement, PathBuilder, Pixels, Point, Styled, Window, canvas, point,
};

use crate::theme;

/// The square around the letter in the drawing of the icon: its corner and its side.
const CORNER: (f32, f32) = (46., 47.);
const SIDE: f32 = 164.;
const LINE: f32 = 18.;
const NODE: f32 = 20.;
const HOLE: f32 = 9.;

const STEM: [Spot; 2] = [BOTTOM, TOP];
const TOP: Spot = (84., 62.);
const BOTTOM: Spot = (84., 196.);
const PROMPT: [Spot; 3] = [TOP, (160., 98.), (84., 134.)];
const LEG: [Spot; 2] = [(122., 116.), (172., 196.)];

type Spot = (f32, f32);

/// `inside` is what is behind it, for the hollow point.
pub fn logo(inside: Hsla) -> impl IntoElement + Styled {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint(window, bounds, 1., inside),
    )
    .flex_none()
}

/// From the drawing to the window.
fn place(bounds: Bounds<Pixels>, (x, y): Spot) -> Point<Pixels> {
    let unit = bounds.size.width / SIDE;
    point(
        bounds.left() + unit * (x - CORNER.0),
        bounds.top() + unit * (y - CORNER.1),
    )
}

/// Every line with its colour, and how much of it is there when `part` of the letter is drawn.
fn lines(part: f32) -> [(&'static [Spot], Hsla, f32); 3] {
    let [stem, prompt] = theme::sign();
    let stage = |from: f32, to: f32| ((part - from) / (to - from)).clamp(0., 1.);
    [
        (&PROMPT, prompt, stage(0.3, 0.75)),
        (&LEG, prompt, stage(0.65, 0.95)),
        (&STEM, stem, stage(0., 0.4)),
    ]
}

/// The first `part` of a line through `spots`.
fn beginning(spots: &[Spot], part: f32) -> Vec<Spot> {
    let far = |a: Spot, b: Spot| (b.0 - a.0).hypot(b.1 - a.1);
    let whole: f32 = spots.windows(2).map(|pair| far(pair[0], pair[1])).sum();
    let mut left = whole * part;
    if left <= 0. {
        return Vec::new();
    }
    let mut drawn: Vec<_> = spots.first().copied().into_iter().collect();
    for pair in spots.windows(2) {
        let (last, next) = (pair[0], pair[1]);
        let step = far(last, next);
        let reached = (left / step).min(1.);
        drawn.push((
            last.0 + (next.0 - last.0) * reached,
            last.1 + (next.1 - last.1) * reached,
        ));
        left -= step;
        if left <= 0. {
            break;
        }
    }
    drawn
}

/// Where it is being drawn just now.
pub fn tips(bounds: Bounds<Pixels>, part: f32) -> Vec<Point<Pixels>> {
    lines(part)
        .into_iter()
        .filter(|(_, _, drawn)| *drawn > 0. && *drawn < 1.)
        .filter_map(|(spots, _, drawn)| beginning(spots, drawn).last().copied())
        .map(|spot| place(bounds, spot))
        .collect()
}

pub fn paint(window: &mut Window, bounds: Bounds<Pixels>, part: f32, inside: Hsla) {
    let unit = bounds.size.width / SIDE;
    let [stem, prompt] = theme::sign();
    for (spots, color, drawn) in lines(part) {
        let spots = beginning(spots, drawn);
        let mut path = PathBuilder::stroke(unit * LINE);
        if let Some((first, rest)) = spots.split_first() {
            path.move_to(place(bounds, *first));
            for next in rest {
                path.line_to(place(bounds, *next));
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
    let nodes = [
        (BOTTOM, NODE, stem, 0.),
        (TOP, NODE, stem, 0.36),
        (LEG[1], NODE, prompt, 0.86),
        (LEG[1], HOLE, inside, 0.88),
    ];
    for (spot, radius, color, from) in nodes {
        let radius = unit * radius * ((part - from) / 0.12).clamp(0., 1.);
        let around = Bounds::centered_at(
            place(bounds, spot),
            gpui_kit::size(radius * 2., radius * 2.),
        );
        window.paint_quad(gpui_kit::fill(around, color).corner_radii(radius));
    }
}
