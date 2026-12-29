//! The shapes that lights are made of.

use gpui_kit::{Bounds, Hsla, Pixels, Point, Window, fill, point, size};

use crate::theme;

fn around(center: Point<Pixels>, radius: Pixels) -> Bounds<Pixels> {
    Bounds::centered_at(center, size(radius * 2., radius * 2.))
}

pub fn circle(window: &mut Window, center: Point<Pixels>, radius: Pixels, color: Hsla) {
    window.paint_quad(fill(around(center, radius), color).corner_radii(radius));
}

pub fn ring(window: &mut Window, center: Point<Pixels>, radius: Pixels, color: Hsla) {
    let ring = fill(around(center, radius), color.opacity(0.))
        .corner_radii(radius)
        .border_widths(theme::HAIRLINE)
        .border_color(color);
    window.paint_quad(ring);
}

/// Light that fades towards `radius`.
pub fn halo(window: &mut Window, center: Point<Pixels>, radius: Pixels, color: Hsla) {
    for part in [1., 0.82, 0.66, 0.52, 0.4] {
        circle(window, center, radius * part, color.opacity(0.09));
    }
}

/// A light with a tail on a level line. `part` is how far its head is.
pub fn comet(window: &mut Window, line: Bounds<Pixels>, part: f32, color: Hsla) {
    let pieces = 12_u8;
    let middle = line.center().y;
    let length = theme::COMET_LENGTH.min(line.size.width);
    let head = line.left() + (line.size.width + length) * part;
    for ix in 0..pieces {
        let behind = f32::from(ix) / f32::from(pieces);
        let x = head - length * behind;
        if x < line.left() || x > line.right() {
            continue;
        }
        let light = color.opacity((1. - behind).powi(2));
        circle(
            window,
            point(x, middle),
            theme::SPARK_RADIUS * (1.1 - behind * 0.6),
            light,
        );
    }
}
