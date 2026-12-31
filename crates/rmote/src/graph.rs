//! A line over time. Under the mouse it tells when and how much. Where nobody looked it stays empty.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    App, Bounds, ContentMask, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    PathBuilder, Pixels, Point, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled,
    TestSupportExt as _, Window, canvas,
    component::{ActiveTheme as _, h_flex, v_flex},
    div, fill, point,
    prelude::FluentBuilder as _,
    size,
};

use crate::theme;

/// More points than these are not told apart, in a graph and in a small one.
pub const MOST: usize = 240;
pub const MOST_SMALL: usize = 48;

/// When by the clock of the server, and how much.
pub type Points = Vec<(f64, Option<f64>)>;

pub struct Line {
    pub name: &'static str,
    pub color: Hsla,
    pub points: Points,
}

#[derive(IntoElement)]
pub struct Graph {
    pub id: SharedString,
    pub lines: Vec<Line>,
    /// So many seconds until `end`.
    pub span: f64,
    pub end: f64,
    /// The upper edge. `None` finds one that fits.
    pub most: Option<f64>,
    pub height: Pixels,
    pub tell: fn(f64) -> String,
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "it is a place on the screen"
)]
fn short(number: f64) -> f32 {
    number as f32
}

/// The next power of two: the scale does not change with every breath, and bytes are round.
pub fn edge(lines: &[Line], from: f64) -> f64 {
    let points = lines.iter().flat_map(|line| &line.points);
    let known = points.filter(|(at, _)| *at >= from);
    let most = known.filter_map(|(_, how)| *how).fold(1., f64::max);
    most.log2().ceil().exp2()
}

/// The highest of every bit of time, so that no peak is lost.
pub fn thinned(points: impl Iterator<Item = (f64, Option<f64>)>, span: f64, most: usize) -> Points {
    #[allow(clippy::cast_precision_loss, reason = "a few hundred")]
    let step = span / most as f64;
    let mut thin: Points = Vec::new();
    let mut last = f64::NEG_INFINITY;
    let mut newest = None;
    for (at, how) in points {
        // By its place in all time: the others do not dance when a new one comes.
        let bit = (at / step).floor();
        match thin.last_mut() {
            Some(before) if bit <= last => {
                if how > before.1 {
                    *before = (at, how);
                }
            }
            _ => thin.push((at, how)),
        }
        last = bit;
        newest = Some((at, how));
    }
    // What is told as the figure of now has to be that of now, and not the peak before it.
    if let Some(newest) = newest.filter(|newest| thin.last() != Some(newest)) {
        thin.push(newest);
    }
    thin
}

/// What belongs together, without the gaps.
pub fn pieces(points: &Points) -> Vec<Vec<(f64, f64)>> {
    let mut pieces: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut before = None;
    for (at, how) in points {
        if let Some(how) = how {
            let goes_on = before.is_some_and(|before| at - before <= theme::GRAPH_GAP);
            match pieces.last_mut() {
                Some(piece) if goes_on => piece.push((*at, *how)),
                _ => pieces.push(vec![(*at, *how)]),
            }
            before = Some(*at);
        } else {
            before = None;
        }
    }
    pieces
}

/// The point that is the nearest to this moment.
fn nearest(points: &Points, at: f64) -> Option<(f64, f64)> {
    let known = points
        .iter()
        .filter_map(|(when, how)| Some((*when, (*how)?)));
    known
        .min_by(|one, other| (one.0 - at).abs().total_cmp(&(other.0 - at).abs()))
        .filter(|(when, _)| (when - at).abs() <= theme::GRAPH_GAP)
}

pub fn ago(seconds: f64) -> String {
    let seconds = std::time::Duration::try_from_secs_f64(seconds.max(0.)).unwrap_or_default();
    match seconds.as_secs() {
        0 => "now".to_owned(),
        seconds @ 1..120 => format!("{seconds} s ago"),
        seconds => format!("{} min ago", seconds / 60),
    }
}

struct Picture {
    lines: Vec<(Hsla, Points)>,
    from: f64,
    span: f64,
    most: f64,
    grid: Option<Hsla>,
    /// The moment under the mouse.
    mark: Option<(f64, Hsla)>,
}

impl Picture {
    fn place(&self, bounds: Bounds<Pixels>, at: f64, how: f64) -> Point<Pixels> {
        // Beyond the right edge it is not seen yet.
        let across = short(((at - self.from) / self.span).max(0.));
        let up = short((how / self.most).clamp(0., 1.));
        // The line itself needs room at the edges.
        let height = bounds.size.height - theme::GRAPH_LINE * 2.;
        point(
            bounds.left() + bounds.size.width * across,
            bounds.bottom() - theme::GRAPH_LINE - height * up,
        )
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        if let Some(grid) = self.grid {
            for part in [0., 0.5, 1.] {
                let top = bounds.top() + (bounds.size.height - theme::HAIRLINE) * part;
                let line = size(bounds.size.width, theme::HAIRLINE);
                window.paint_quad(fill(Bounds::new(point(bounds.left(), top), line), grid));
            }
        }
        let mask = Some(ContentMask { bounds });
        window.with_content_mask(mask, |window| self.paint_lines(bounds, window));
        if let Some((at, color)) = self.mark {
            let left = self.place(bounds, at, 0.).x;
            let line = size(theme::HAIRLINE, bounds.size.height);
            window.paint_quad(fill(Bounds::new(point(left, bounds.top()), line), color));
        }
    }

    fn paint_lines(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        for (color, points) in &self.lines {
            for piece in pieces(points) {
                let places = piece.iter().map(|(at, how)| self.place(bounds, *at, *how));
                let places: Vec<_> = places.collect();
                let (Some(first), Some(last)) = (places.first(), places.last()) else {
                    continue;
                };
                if places.len() == 1 {
                    continue;
                }
                let mut line = PathBuilder::stroke(theme::GRAPH_LINE);
                let mut ground = PathBuilder::fill();
                ground.move_to(point(first.x, bounds.bottom()));
                line.move_to(*first);
                for [one, other, to] in curve(&places) {
                    line.cubic_bezier_to(to, one, other);
                    ground.cubic_bezier_to(to, one, other);
                }
                ground.line_to(point(last.x, bounds.bottom()));
                ground.close();
                if let Ok(ground) = ground.build() {
                    window.paint_path(ground, color.opacity(0.1));
                }
                if let Ok(line) = line.build() {
                    window.paint_path(line, *color);
                }
            }
        }
    }
}

/// Two points that pull, and where each piece of a soft line ends. It touches every point, and never
/// goes higher or lower than its two neighbours: a line that swings over would tell what never was.
fn curve(places: &[Point<Pixels>]) -> Vec<[Point<Pixels>; 3]> {
    let places: Vec<(f32, f32)> = places
        .iter()
        .map(|at| (f32::from(at.x), f32::from(at.y)))
        .collect();
    let steps: Vec<(f32, f32)> = places
        .windows(2)
        .map(|two| {
            let wide = two[1].0 - two[0].0;
            let slope = if wide > 0. {
                (two[1].1 - two[0].1) / wide
            } else {
                0.
            };
            (wide, slope)
        })
        .collect();
    // How steep the line is at each point. At a peak it is level.
    let steep = |ix: usize| {
        let before = ix.checked_sub(1).and_then(|ix| steps.get(ix));
        match (before, steps.get(ix)) {
            (Some((_, one)), Some((_, other))) if one * other > 0. => {
                2. * one * other / (one + other)
            }
            _ => 0.,
        }
    };
    let pieces = places.windows(2).zip(&steps).enumerate();
    let pieces = pieces.map(|(ix, (two, (wide, _)))| {
        let ((x, y), (to_x, to_y)) = (two[0], two[1]);
        let third = wide / 3.;
        let at = |x: f32, y: f32| point(Pixels::from(x), Pixels::from(y));
        [
            at(x + third, y + steep(ix) * third),
            at(to_x - third, to_y - steep(ix + 1) * third),
            at(to_x, to_y),
        ]
    });
    pieces.collect()
}

/// Only the lines, for a bar. Without `most` the scale finds itself.
pub fn spark(
    lines: Vec<(Hsla, Points)>,
    end: f64,
    span: f64,
    most: Option<f64>,
) -> impl IntoElement + Styled + use<> {
    let from = end - span;
    let highest = lines.iter().flat_map(|(_, points)| points);
    let highest = highest.filter_map(|(_, how)| *how).fold(1., f64::max);
    let picture = Picture {
        lines,
        from,
        span,
        most: most.unwrap_or(highest),
        grid: None,
        mark: None,
    };
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| picture.paint(bounds, window),
    )
    .h(theme::SPARK_HEIGHT)
}

impl RenderOnce for Graph {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let hover = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<f32>);
        let from = self.end - self.span;
        let part = *hover.read(cx);
        let at = part.map(|part| from + f64::from(part) * self.span);
        let colors = cx.theme();
        let quiet = colors.muted_foreground;
        let most = self.most.unwrap_or_else(|| edge(&self.lines, from));
        let tell = self.tell;
        let (names, lines): (Vec<_>, Vec<_>) = self
            .lines
            .into_iter()
            .map(|line| (line.name, (line.color, line.points)))
            .unzip();
        let found = at.and_then(|at| lines.iter().find_map(|line| nearest(&line.1, at)));
        let found = found.map(|(at, _)| at);
        let words = names
            .into_iter()
            .zip(&lines)
            .map(|(name, (color, points))| {
                let how = match (found, part) {
                    (Some(at), _) => nearest(points, at),
                    (None, Some(_)) => None,
                    (None, None) => points.last().and_then(|(at, how)| Some((*at, (*how)?))),
                };
                h_flex()
                    .gap_1p5()
                    .child(div().size(theme::METER_HEIGHT).rounded_full().bg(*color))
                    .child(name)
                    .child(
                        div()
                            .text_color(colors.foreground)
                            .child(how.map_or_else(|| "–".to_owned(), |(_, how)| tell(how))),
                    )
            });
        let words: Vec<_> = words.collect();
        let place = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let (seen, moved, left) = (place.clone(), hover.clone(), hover);
        let picture = Picture {
            lines,
            from,
            span: self.span,
            most,
            grid: Some(colors.border),
            mark: found.map(|at| (at, colors.foreground.opacity(0.5))),
        };
        let when = match (found, part) {
            (Some(at), _) => ago(self.end - at),
            (None, Some(_)) => "Nobody looked then".to_owned(),
            _ => String::new(),
        };
        let id = SharedString::from(format!("told {}", self.id));
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .id(id)
                    .test_support()
                    .gap_4()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(quiet)
                    .children(words)
                    .child(div().flex_1())
                    .child(when)
                    .when(part.is_none(), |line| line.child(tell(most))),
            )
            .child(
                div()
                    .id(self.id)
                    .test_support()
                    .w_full()
                    .h(self.height)
                    .on_mouse_move(move |event, _, cx| {
                        let bounds = place.get();
                        let part = (event.position.x - bounds.left()) / bounds.size.width;
                        let part = part.is_finite().then(|| part.clamp(0., 1.));
                        moved.update(cx, |hover, cx| {
                            *hover = part;
                            cx.notify();
                        });
                    })
                    .on_hover(move |is_over, _, cx| {
                        if !is_over {
                            left.update(cx, |hover, cx| {
                                *hover = None;
                                cx.notify();
                            });
                        }
                    })
                    .child(
                        canvas(
                            move |bounds, _, _| seen.set(bounds),
                            move |bounds, (), window, _| picture.paint(bounds, window),
                        )
                        .size_full(),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peak_is_never_lost_and_a_gap_stays() {
        let mut points: Points = (0..1800).map(|ix| (f64::from(ix) * 2., Some(1.))).collect();
        points[777].1 = Some(99.);
        let thin = thinned(points.into_iter(), 3600., MOST);
        assert!(thin.len() <= MOST + 2, "{}", thin.len());
        assert!(thin.contains(&(1554., Some(99.))));
        let broken = vec![
            (0., Some(1.)),
            (2., Some(1.)),
            (4., None),
            (6., Some(1.)),
            (90., Some(2.)),
        ];
        let pieces: Vec<_> = pieces(&broken).iter().map(Vec::len).collect();
        assert_eq!(pieces, [2, 1, 1]);
        assert_eq!(nearest(&broken, 5.), Some((6., 1.)));
        assert_eq!(nearest(&broken, 50.), None);
    }

    #[test]
    fn the_last_figure_is_the_one_of_now() {
        let points = (0..100).map(|ix| (f64::from(ix), Some(f64::from(100 - ix))));
        let thin = thinned(points, 100., 10);
        assert_eq!(thin.last(), Some(&(99., Some(1.))));
        assert!(thin.contains(&(90., Some(10.))), "the peak stays as well");
    }

    #[test]
    fn a_soft_line_never_swings_over() {
        let at = |x: f32, y: f32| point(Pixels::from(x), Pixels::from(y));
        let places = [
            (0., 9.),
            (4., 9.),
            (5., 1.),
            (9., 2.),
            (20., 40.),
            (21., 0.),
        ];
        let places = places.map(|(x, y)| at(x, y));
        let pieces = curve(&places);
        assert_eq!(pieces.len(), places.len() - 1);
        for (two, [one, other, to]) in places.windows(2).zip(pieces) {
            assert_eq!(to, two[1]);
            let (low, high) = (two[0].y.min(two[1].y), two[0].y.max(two[1].y));
            for pull in [one, other] {
                assert!(pull.y >= low && pull.y <= high, "{pull:?} of {two:?}");
                assert!(pull.x >= two[0].x && pull.x <= two[1].x);
            }
        }
        assert!(curve(&places[..1]).is_empty());
    }

    #[test]
    fn the_scale_is_round() {
        let line = |how| Line {
            name: "",
            color: Hsla::default(),
            points: vec![(1., Some(5000.)), (10., Some(how))],
        };
        for (how, most) in [(0., 1.), (700., 1024.), (1024., 1024.)] {
            assert!((edge(&[line(how)], 5.) - most).abs() < 0.001);
        }
        assert_eq!(
            (ago(0.2), ago(38.), ago(200.)),
            ("now".into(), "38 s ago".into(), "3 min ago".into())
        );
    }
}
