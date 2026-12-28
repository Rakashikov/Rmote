//! The few controls everything is built from, in the sizes of the design. The same as in RGit.

use gpui_kit::{
    ElementId, Styled as _,
    component::button::{Button, ButtonVariants as _},
};

use crate::theme;

/// A square button with an icon. Give it a tooltip: that is its name.
pub fn icon(id: impl Into<ElementId>) -> Button {
    Button::new(id).ghost().size(theme::ICON_BUTTON)
}
