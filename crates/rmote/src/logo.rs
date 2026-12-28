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

const TOP: Spot = (84., 62.);
const BOTTOM: Spot = (84., 196.);
const PROMPT: [Spot; 3] = [TOP, (160., 98.), (84., 134.)];
const LEG: [Spot; 2] = [(122., 116.), (172., 196.)];

type Spot = (f32, f32);

/// `inside` is what is behind it, for the hollow point.
pub fn logo(inside: Hsla) -> impl IntoElement + Styled {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint(window, bounds, inside),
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

fn paint(window: &mut Window, bounds: Bounds<Pixels>, inside: Hsla) {
    let unit = bounds.size.width / SIDE;
    let [stem, prompt] = theme::sign();
    let lines: [(&[Spot], Hsla); 3] = [(&PROMPT, prompt), (&LEG, prompt), (&[TOP, BOTTOM], stem)];
    for (spots, color) in lines {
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
        (TOP, NODE, stem),
        (BOTTOM, NODE, stem),
        (LEG[1], NODE, prompt),
        (LEG[1], HOLE, inside),
    ];
    for (spot, radius, color) in nodes {
        let radius = unit * radius;
        let around = Bounds::centered_at(
            place(bounds, spot),
            gpui_kit::size(radius * 2., radius * 2.),
        );
        window.paint_quad(gpui_kit::fill(around, color).corner_radii(radius));
    }
}
