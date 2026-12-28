//! The few controls everything is built from, in the sizes of the design. The same as in RGit.

use gpui_kit::{
    ElementId, Hsla, IntoElement, Styled as _,
    component::button::{Button, ButtonVariants as _},
    div,
    prelude::FluentBuilder as _,
};

use crate::theme;

/// A square button with an icon. Give it a tooltip: that is its name.
pub fn icon(id: impl Into<ElementId>) -> Button {
    Button::new(id).ghost().size(theme::ICON_BUTTON)
}

/// A quiet button in a bar: only its icon and word, until the mouse is over it.
pub fn tool(id: impl Into<ElementId>) -> Button {
    Button::new(id).ghost().h(theme::CONTROL_HEIGHT).px_2p5()
}

/// How a server or a program is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    /// It works.
    Full,
    /// It is on its way.
    Dashed,
    Hollow,
}

/// Full while something works, as the dots of commits in RGit.
pub fn dot(color: Hsla, shape: Dot) -> impl IntoElement + use<> {
    div()
        .flex_none()
        .size(theme::DOT_SIZE)
        .rounded_full()
        .border_1()
        .border_color(color)
        .when(shape == Dot::Full, |dot| dot.bg(color))
        .when(shape == Dot::Dashed, |dot| dot.border_dashed())
}
