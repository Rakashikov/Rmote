//! The sign of RMote: the computer here, with a prompt on its screen, and a line to the one far
//! away.
//!
//! `assets/rmote.svg` and `assets/rmote.ico` show the same to the system.

use std::f32::consts::FRAC_PI_2;

use gpui_kit::{
    Bounds, Hsla, IntoElement, PathBuilder, Pixels, Point, Styled, Window, canvas, fill, point,
    size,
};

use crate::theme;

/// The square around the sign in the drawing of the icon: its corner and its side.
const CORNER: Spot = (24., 16.);
const SIDE: f32 = 208.;
/// Lines of the screens, and of what is on and between them.
const THICK: f32 = 16.;
const THIN: f32 = 12.;
const ROUND: f32 = 18.;

/// Left, top, width and height.
const NEAR: [f32; 4] = [32., 110., 124., 92.];
const FAR: [f32; 4] = [112., 38., 112., 84.];

type Spot = (f32, f32);

struct Line {
    spots: Vec<Spot>,
    width: f32,
    color: Hsla,
    /// How much of it is there.
    drawn: f32,
    /// Its ends are seen.
    has_ends: bool,
}

/// `inside` is what is behind it: the near screen hides a corner of the far one.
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

/// A quarter of a circle, beginning at `from` quarters after the right.
fn quarter((x, y): Spot, radius: f32, from: f32) -> impl Iterator<Item = Spot> {
    (0..=6_u8).map(move |step| {
        let (sin, cos) = ((from + f32::from(step) / 6.) * FRAC_PI_2).sin_cos();
        (x + radius * cos, y + radius * sin)
    })
}

/// Around a screen, from the middle of its lower edge.
fn screen([left, top, width, height]: [f32; 4]) -> Vec<Spot> {
    let (right, bottom) = (left + width, top + height);
    let begin = (left + width / 2., bottom);
    let mut spots = vec![begin];
    spots.extend(quarter((left + ROUND, bottom - ROUND), ROUND, 1.));
    spots.extend(quarter((left + ROUND, top + ROUND), ROUND, 2.));
    spots.extend(quarter((right - ROUND, top + ROUND), ROUND, 3.));
    spots.extend(quarter((right - ROUND, bottom - ROUND), ROUND, 4.));
    spots.push(begin);
    spots
}

/// The line between them: down from the far one, and round the corner to the near one.
fn link() -> Vec<Spot> {
    let mut spots: Vec<_> = quarter((168., 182.), 22., 0.).collect();
    spots.reverse();
    spots.push((190., 146.));
    spots
}

/// What is behind comes first. `part` of the whole sign is drawn: the computer here, what is typed
/// on it, the line, and then the one far away.
fn lines(part: f32) -> [Line; 5] {
    let [near, far] = theme::sign();
    let stage = |from: f32, to: f32| ((part - from) / (to - from)).clamp(0., 1.);
    let line = |spots, width, color, drawn| Line {
        spots,
        width,
        color,
        drawn,
        has_ends: true,
    };
    [
        Line {
            has_ends: false,
            ..line(screen(FAR), THICK, far, stage(0.66, 1.))
        },
        line(link(), THIN, far, stage(0.52, 0.72)),
        Line {
            has_ends: false,
            ..line(screen(NEAR), THICK, near, stage(0., 0.42))
        },
        line(
            vec![(64., 144.), (82., 158.), (64., 172.)],
            THIN,
            theme::bright(),
            stage(0.36, 0.5),
        ),
        line(
            vec![(100., 174.), (124., 174.)],
            THIN,
            theme::bright(),
            stage(0.48, 0.56),
        ),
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
    if part >= 1. {
        return spots.to_vec();
    }
    let mut drawn: Vec<_> = spots.first().copied().into_iter().collect();
    for pair in spots.windows(2) {
        let (last, next) = (pair[0], pair[1]);
        let step = far(last, next);
        if step <= 0. {
            continue;
        }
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
        .filter(|line| line.drawn > 0. && line.drawn < 1.)
        .filter_map(|line| beginning(&line.spots, line.drawn).last().copied())
        .map(|spot| place(bounds, spot))
        .collect()
}

pub fn paint(window: &mut Window, bounds: Bounds<Pixels>, part: f32, inside: Hsla) {
    let unit = bounds.size.width / SIDE;
    for (ix, line) in lines(part).into_iter().enumerate() {
        if ix == 2 && line.drawn > 0. {
            let [left, top, width, height] = NEAR;
            let screen = size(unit * width, unit * height);
            let screen = Bounds::new(place(bounds, (left, top)), screen);
            window.paint_quad(fill(screen, inside).corner_radii(unit * ROUND));
        }
        let spots = beginning(&line.spots, line.drawn);
        let mut path = PathBuilder::stroke(unit * line.width);
        if let Some((first, rest)) = spots.split_first() {
            path.move_to(place(bounds, *first));
            for next in rest {
                path.line_to(place(bounds, *next));
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, line.color);
        }
        if line.has_ends {
            // Round, also where the prompt bends.
            let side = unit * line.width;
            for spot in spots {
                let around = Bounds::centered_at(place(bounds, spot), size(side, side));
                window.paint_quad(fill(around, line.color).corner_radii(side / 2.));
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "the ends are exact")]
mod tests {
    use super::*;

    #[test]
    fn every_line_of_the_sign_is_drawn_at_the_end() {
        for line in lines(1.) {
            assert_eq!(line.drawn, 1.);
            assert_eq!(beginning(&line.spots, 1.), line.spots);
        }
        assert!(lines(0.).iter().all(|line| line.drawn == 0.));
        let inside = |(x, y): &Spot| {
            let (x, y) = (x - CORNER.0, y - CORNER.1);
            (0. ..=SIDE).contains(&x) && (0. ..=SIDE).contains(&y)
        };
        assert!(lines(1.).iter().flat_map(|line| &line.spots).all(inside));
    }
}
