//! The scrollbar of a terminal: which part of all its lines is in sight.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    Bounds, IntoElement, ParentElement as _, Pixels, Point, Size, Styled as _,
    component::scroll::{Scrollbar, ScrollbarHandle},
    div, point,
};

use crate::theme;

#[derive(Clone, Default)]
pub struct Past(Rc<State>);

#[derive(Default)]
struct State {
    bounds: Cell<Bounds<Pixels>>,
    /// Lines above the screen, and how many of them the view has gone back.
    history: Cell<usize>,
    offset: Cell<usize>,
    /// The height of a line.
    row: Cell<Pixels>,
    /// Where the bar was pulled to since the last drawing.
    wanted: Cell<Option<usize>>,
}

impl Past {
    pub fn is_empty(&self) -> bool {
        self.0.history.get() == 0
    }

    pub fn wanted(&self) -> Option<usize> {
        self.0.wanted.take()
    }

    pub fn show(&self, bounds: Bounds<Pixels>, row: Pixels, history: usize, offset: usize) {
        self.0.row.set(row);
        self.0.bounds.set(bounds);
        self.0.history.set(history);
        self.0.offset.set(offset);
    }

    pub fn bar(&self) -> impl IntoElement + use<> {
        div()
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(theme::TERMINAL_EDGE)
            .child(Scrollbar::vertical(self).viewport_from_layout())
    }
}

impl State {
    /// So many lines, in pixels. A terminal keeps fewer than fit into the number.
    fn height(&self, lines: usize) -> Pixels {
        self.row.get() * f32::from(u16::try_from(lines).unwrap_or(u16::MAX))
    }
}

impl ScrollbarHandle for Past {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.bounds.get()
    }

    fn offset(&self) -> Point<Pixels> {
        let above = self.0.history.get().saturating_sub(self.0.offset.get());
        point(Pixels::ZERO, -self.0.height(above))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let row = self.0.row.get();
        if row <= Pixels::ZERO {
            return;
        }
        let above = usize::from(theme::whole((-offset.y / row).round()));
        let back = self.0.history.get().saturating_sub(above);
        self.0.offset.set(back);
        self.0.wanted.set(Some(back));
    }

    fn content_size(&self) -> Size<Pixels> {
        let mut size = self.0.bounds.get().size;
        size.height += self.0.height(self.0.history.get());
        size
    }
}
