//! Light that answers what was done, over the window, and a faint one behind it. One thing gets one
//! answer: more would only be in the way.
//!
//! Everything is painted over or under the views. It has no place in the layout and never gets the
//! mouse, so it cannot move or cover anything that is used.

use std::{
    cell::Cell,
    f32::consts::{PI, TAU},
    time::{Duration, Instant},
};

use gpui_kit::{
    App, AppContext as _, Bounds, BoxShadow, Context, Corners, Entity, Global, Hsla, IntoElement,
    Pixels, Point, Render, StyleRefinement, Styled as _, WeakEntity, Window, canvas,
    component::ActiveTheme as _, deferred, fill, linear_color_stop, linear_gradient, point, size,
};

use crate::{
    light,
    motion::{self, Motion},
    theme,
};

/// Above dialogs and menus: the light is over everything.
const ON_TOP: usize = usize::MAX;
/// More at once is only noise, and work for the processor.
const MAX_SHOWN: usize = 12;
/// How long a stream is on its way, in milliseconds, and when most of it has arrived.
const STREAM: u64 = 760;
const ARRIVAL: u64 = 520;
const LIGHTS: u16 = 5;

/// Something that deserves an answer.
#[derive(Clone, Copy, Debug)]
pub enum Cue {
    /// The server lets the user in. This is where its end of the line is.
    Connected(Option<Point<Pixels>>),
    /// A file has gone from the first place to the second.
    Arrived(Option<Point<Pixels>>, Option<Point<Pixels>>),
    /// A connection broke that had worked.
    Lost,
    /// These animations were chosen in the settings: this is what they look like.
    Sample(Point<Pixels>),
}

/// Places in the window that lights go to. They are noted while they are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// The end of the line to the server.
    Server,
    Transfers,
}

thread_local! {
    static SPOTS: Cell<[Option<Point<Pixels>>; 2]> = const { Cell::new([None; 2]) };
}

/// A child of what is at this place.
pub fn mark(spot: Spot) -> impl IntoElement + use<> {
    canvas(
        move |bounds, _, _| {
            let mut spots = SPOTS.get();
            spots[spot as usize] = Some(bounds.center());
            SPOTS.set(spots);
        },
        |_, (), _, _| (),
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// What is not drawn any more is no place to go to.
pub fn forget_place(spot: Spot) {
    let mut spots = SPOTS.get();
    spots[spot as usize] = None;
    SPOTS.set(spots);
}

pub fn place(spot: Spot) -> Option<Point<Pixels>> {
    SPOTS.get()[spot as usize]
}

#[derive(Clone, Copy, Debug)]
enum Shape {
    Ring {
        reach: f32,
    },
    Sparks {
        count: u16,
        reach: f32,
    },
    /// Sparks that fly from another place to this one, each on a curve of its own.
    Stream {
        from: Point<Pixels>,
        count: u16,
    },
    /// The edges of the window light up.
    Edges,
}

impl Shape {
    fn length(self) -> Duration {
        Duration::from_millis(match self {
            Self::Ring { .. } => 460,
            Self::Sparks { .. } => 820,
            Self::Stream { .. } => STREAM,
            Self::Edges => 900,
        })
    }
}

struct Shown {
    shape: Shape,
    at: Point<Pixels>,
    /// `None` is the accent with its shades.
    color: Option<Hsla>,
    begins: Instant,
    seed: u32,
}

impl Shown {
    /// From 0 to 1. `None` before it begins.
    fn part(&self) -> Option<f32> {
        let passed = Instant::now().checked_duration_since(self.begins)?;
        Some(motion::part(passed, self.shape.length()))
    }

    fn is_over(&self) -> bool {
        self.begins.elapsed() >= self.shape.length()
    }

    fn color(&self, part: f32) -> Hsla {
        self.color.unwrap_or_else(|| theme::light(part))
    }
}

pub struct Effects {
    shown: Vec<Shown>,
    seed: u32,
}

struct Handle(WeakEntity<Effects>);

impl Global for Handle {}

impl Effects {
    /// The effects of the window. [`play`] finds them.
    pub fn install(cx: &mut App) -> Entity<Self> {
        let effects = cx.new(|_| Self {
            shown: Vec::new(),
            seed: 1,
        });
        cx.set_global(Handle(effects.downgrade()));
        effects
    }

    /// How many are in sight.
    pub fn count(&self) -> usize {
        self.shown.len()
    }

    fn add(&mut self, shape: Shape, at: Point<Pixels>, color: Option<Hsla>, late: u64) {
        if self.shown.len() < MAX_SHOWN {
            self.seed = self.seed.wrapping_add(1);
            self.shown.push(Shown {
                shape,
                at,
                color,
                begins: Instant::now() + Duration::from_millis(late),
                seed: self.seed,
            });
        }
    }

    fn is_streaming(&self) -> bool {
        let is_new = |one: &Shown| {
            matches!(one.shape, Shape::Stream { .. }) && one.begins.elapsed() < motion::BEAT
        };
        self.shown.iter().any(is_new)
    }

    fn answer(&mut self, cue: Cue, is_wild: bool, cx: &App) {
        let colors = cx.theme();
        let (added, danger) = (colors.success, colors.danger);
        let many = |few: u16| if is_wild { few * 2 } else { few };
        let far = |near: f32| if is_wild { near * 1.8 } else { near };
        let sparks = |count, reach| Shape::Sparks {
            count: many(count),
            reach: far(reach),
        };
        match cue {
            Cue::Connected(Some(at)) => {
                self.add(Shape::Ring { reach: far(64.) }, at, None, 0);
                self.add(Shape::Ring { reach: far(40.) }, at, None, 110);
                self.add(sparks(14, 54.), at, None, 40);
            }
            // Two tabs on one server both tell of it.
            Cue::Arrived(Some(from), Some(to)) if !self.is_streaming() => {
                let count = many(10);
                self.add(Shape::Stream { from, count }, to, Some(added), 0);
                self.add(sparks(10, 34.), to, Some(added), ARRIVAL);
            }
            // Out of sight.
            Cue::Connected(None) | Cue::Arrived(..) => {}
            Cue::Lost => self.add(Shape::Edges, Point::default(), Some(danger), 0),
            Cue::Sample(at) => self.add(sparks(18, 70.), at, None, 0),
        }
    }
}

/// The effects of the window, if they are switched on.
fn lively(cx: &App) -> Option<Entity<Effects>> {
    if motion::level(cx) < Motion::Vivid {
        return None;
    }
    cx.try_global::<Handle>()?.0.upgrade()
}

pub fn play(cue: Cue, cx: &mut App) {
    if let Some(effects) = lively(cx) {
        let is_wild = motion::level(cx) == Motion::Wild;
        effects.update(cx, |effects, cx| {
            effects.answer(cue, is_wild, cx);
            cx.notify();
        });
    }
}

/// The mouse was pressed. The wildest animations show a small ring there.
pub fn click(at: Point<Pixels>, cx: &mut App) {
    if let Some(effects) = lively(cx) {
        let is_wild = motion::level(cx) == Motion::Wild;
        effects.update(cx, |effects, cx| {
            if is_wild {
                effects.add(Shape::Ring { reach: 20. }, at, None, 0);
                cx.notify();
            }
        });
    }
}

impl Render for Effects {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if motion::level(cx) < Motion::Vivid {
            self.shown.clear();
        }
        self.shown.retain(|shown| !shown.is_over());
        if !self.shown.is_empty() {
            window.request_animation_frame();
        }
        let effects = cx.entity();
        deferred(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    let effects = effects.read(cx);
                    for shown in &effects.shown {
                        if let Some(part) = shown.part() {
                            paint(window, bounds, shown, part);
                        }
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .with_priority(ON_TOP)
    }
}

/// A number from 0 to 1 that is always the same for the same spark.
fn chance(seed: u32, ix: u16) -> f32 {
    let mut mixed = seed.wrapping_mul(0x9E37_79B1) ^ u32::from(ix).wrapping_mul(0x85EB_CA77);
    mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x2C1B_3C6D);
    mixed = (mixed ^ (mixed >> 12)).wrapping_mul(0x297A_2D39);
    mixed ^= mixed >> 15;
    f32::from(u16::try_from(mixed >> 16).unwrap_or_default()) / f32::from(u16::MAX)
}

fn towards(from: Point<Pixels>, angle: f32, distance: f32) -> Point<Pixels> {
    let (sin, cos) = angle.sin_cos();
    point(
        from.x + Pixels::from(distance * cos),
        from.y + Pixels::from(distance * sin),
    )
}

fn paint(window: &mut Window, bounds: Bounds<Pixels>, shown: &Shown, part: f32) {
    match shown.shape {
        Shape::Ring { reach } => {
            let radius = Pixels::from(reach * motion::settle(part));
            let light = shown.color(part * 0.4).opacity((1. - part) * 0.8);
            light::ring(window, shown.at, radius, light);
            let light = shown.color(part).opacity((1. - part) * 0.10);
            light::circle(window, shown.at, radius, light);
        }
        Shape::Sparks { count, reach } => {
            paint_sparks(window, shown, shown.at, (count, reach), part);
        }
        Shape::Stream { from, count } => paint_stream(window, shown, from, count, part),
        Shape::Edges => {
            let color = shown.color(0.);
            let light = color.opacity((part * PI).sin() * 0.34);
            let dark = color.opacity(0.);
            let depth = theme::EDGE_DEPTH;
            let (width, height) = (bounds.size.width, bounds.size.height);
            let right = point(bounds.right() - depth, bounds.top());
            let bottom = point(bounds.left(), bounds.bottom() - depth);
            // The angle is the way from the light to the dark.
            for (origin, size, angle) in [
                (bounds.origin, size(depth, height), 90.),
                (right, size(depth, height), 270.),
                (bounds.origin, size(width, depth), 180.),
                (bottom, size(width, depth), 0.),
            ] {
                let colors = (linear_color_stop(light, 0.), linear_color_stop(dark, 1.));
                let glow = linear_gradient(angle, colors.0, colors.1);
                window.paint_quad(fill(Bounds::new(origin, size), glow));
            }
        }
    }
}

/// Sparks fly apart, get slower, and fall a little. Each has a short tail.
fn paint_sparks(
    window: &mut Window,
    shown: &Shown,
    center: Point<Pixels>,
    (count, reach): (u16, f32),
    part: f32,
) {
    for ix in 0..count {
        let angle = (f32::from(ix) + chance(shown.seed, ix)) / f32::from(count) * TAU;
        let far = reach * (0.35 + 0.65 * chance(shown.seed, ix + count));
        let color = shown.color(f32::from(ix) / f32::from(count) + part * 0.2);
        for (behind, rest) in [(0., 1.), (0.03, 0.5), (0.06, 0.25)] {
            let part = part - behind;
            if part <= 0. {
                continue;
            }
            let mut at = towards(center, angle, far * motion::settle(part * 0.8));
            at.y += Pixels::from(part * part * reach * 0.3);
            let light = color.opacity((1. - part * part) * rest);
            let radius = theme::SPARK_RADIUS * (1.3 - part) * (0.5 + rest / 2.);
            if behind == 0. {
                light::circle(window, at, radius * 3., light.opacity(0.16));
            }
            light::circle(window, at, radius, light);
        }
    }
}

fn paint_stream(window: &mut Window, shown: &Shown, from: Point<Pixels>, count: u16, part: f32) {
    let to = shown.at;
    let (dx, dy) = (f32::from(to.x - from.x), f32::from(to.y - from.y));
    for ix in 0..count {
        let late = 0.38 * f32::from(ix) / f32::from(count);
        let side = (chance(shown.seed, ix) - 0.5) * 0.9;
        // A point beside the straight way bends it.
        let middle = point(
            from.x + Pixels::from(dx * 0.4 - dy * side),
            from.y + Pixels::from(dy * 0.4 + dx * side),
        );
        let color = shown.color(chance(shown.seed, ix + count));
        for tail in 0..7_u8 {
            let own = (part - late) / 0.62 - f32::from(tail) * 0.022;
            if !(0. ..1.).contains(&own) {
                continue;
            }
            // Slowly away, fast in.
            let own = own * own * (1.6 - 0.6 * own);
            let mix = |a: Pixels, b: Pixels, c: Pixels| {
                a * ((1. - own) * (1. - own)) + b * (2. * own * (1. - own)) + c * (own * own)
            };
            let at = point(mix(from.x, middle.x, to.x), mix(from.y, middle.y, to.y));
            let rest = 1. - f32::from(tail) / 7.;
            let radius = theme::SPARK_RADIUS * (0.45 + 0.65 * rest);
            if tail == 0 {
                light::circle(window, at, radius * 3.2, color.opacity(0.18));
            }
            light::circle(window, at, radius, color.opacity(rest * 0.9));
        }
    }
}

/// What lies behind all views of a window: soft light and small dots, the same as in RGit. The user
/// can switch off each of them. A view of its own, so that it is painted anew only when it moves.
pub struct Backdrop {
    is_on_start: bool,
    drifted: Duration,
}

impl Backdrop {
    /// The light is stronger behind the start page than behind work.
    pub fn new(is_on_start: bool, cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self {
            is_on_start,
            drifted: Duration::ZERO,
        })
    }

    /// Moves the light on.
    pub fn drift(&mut self, cx: &mut Context<Self>) {
        if theme::has_glow() {
            self.drifted += motion::BEAT;
            cx.notify();
        }
    }

    /// Fills the window, below what is added after it.
    pub fn behind(this: &Entity<Self>) -> impl IntoElement + use<> {
        let place = StyleRefinement::default().absolute().top_0().left_0();
        this.clone().cached(place.size_full())
    }
}

impl Render for Backdrop {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let passed = self.drifted.as_secs_f32();
        let strength = if self.is_on_start { 0.12 } else { 0.08 };
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                if theme::has_glow() {
                    paint_aurora(window, bounds, passed, strength);
                }
                if theme::has_grid() {
                    paint_dots(window, bounds);
                }
            },
        )
        .size_full()
    }
}

/// They stand still: behind words, dots that move or shine only flicker.
fn paint_dots(window: &mut Window, bounds: Bounds<Pixels>) {
    let step = theme::GRID_STEP;
    let dot = size(theme::GRID_POINT, theme::GRID_POINT);
    let mut y = bounds.top() + step * 0.75;
    while y < bounds.bottom() {
        let mut x = bounds.left() + step * 0.75;
        while x < bounds.right() {
            window.paint_quad(fill(Bounds::new(point(x, y), dot), theme::dot()));
            x += step;
        }
        y += step;
    }
}

/// Soft lights that wander slowly behind the views.
fn paint_aurora(window: &mut Window, bounds: Bounds<Pixels>, passed: f32, strength: f32) {
    let (width, height) = (bounds.size.width, bounds.size.height);
    for ix in 0..LIGHTS {
        let own = f32::from(ix) / f32::from(LIGHTS);
        let across = (passed * (0.09 + own * 0.05) + own * TAU).sin();
        let down = (passed * (0.07 + own * 0.04) + own * TAU * 1.7).cos();
        let breath = 0.75 + 0.25 * (passed * 0.4 + own * TAU).sin();
        let radius = theme::AURORA_RADIUS;
        let center = point(
            bounds.left() + width * (0.5 + across * 0.48),
            bounds.top() + height * (0.42 + down * 0.42),
        );
        let place = Bounds::new(
            point(center.x - radius * 1.5, center.y - radius * 0.6),
            size(radius * 3., radius * 1.2),
        );
        let color = theme::light(own + passed * 0.012).opacity(strength * breath);
        let light = BoxShadow::new(Pixels::ZERO, Pixels::ZERO, color).blur_radius(radius * 0.7);
        window.paint_drop_shadows(place, Corners::all(radius * 0.6), &[light]);
    }
}
