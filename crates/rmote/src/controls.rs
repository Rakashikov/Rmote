//! The few controls everything is built from, in the sizes of the design. The same as in RGit.

use std::rc::Rc;

use gpui_kit::{
    App, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
    },
    div, fill,
    prelude::FluentBuilder as _,
};

use crate::{motion::Slider, theme};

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

type OnPick = Rc<dyn Fn(&mut Window, &mut App)>;

/// One of several.
pub struct Segment {
    id: SharedString,
    label: SharedString,
    is_chosen: bool,
    pick: OnPick,
}

impl Segment {
    pub fn new(
        label: impl Into<SharedString>,
        is_chosen: bool,
        pick: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let label = label.into();
        Self {
            id: label.clone(),
            label,
            is_chosen,
            pick: Rc::new(pick),
        }
    }

    /// When its label is taken by something else in the same window.
    pub fn named(mut self, id: impl Into<SharedString>) -> Self {
        self.id = id.into();
        self
    }
}

/// The choices stand in one field, and the mark slides between them.
pub fn segments(id: &'static str, choices: impl IntoIterator<Item = Segment>) -> Segments {
    Segments {
        id,
        choices: choices.into_iter().collect(),
        is_wide: false,
    }
}

#[derive(IntoElement)]
pub struct Segments {
    id: &'static str,
    choices: Vec<Segment>,
    is_wide: bool,
}

impl Segments {
    /// Takes all the room there is.
    pub fn wide(mut self) -> Self {
        self.is_wide = true;
        self
    }
}

impl RenderOnce for Segments {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let slider = window.use_keyed_state(self.id, cx, |_, _| Slider::default());
        let slider = slider.read(cx).clone();
        let is_wide = self.is_wide;
        let colors = cx.theme();
        let color = colors.secondary_active;
        let choices = self.choices.into_iter().map(|choice| {
            let pick = choice.pick;
            let button = Button::new(choice.id)
                .ghost()
                .h(theme::SEGMENT_HEIGHT)
                .px_2p5()
                .rounded(theme::CHIP_RADIUS)
                .text_color(if choice.is_chosen {
                    colors.foreground
                } else {
                    colors.muted_foreground
                })
                // The same weight for all: a bold word is wider and would push its neighbours.
                .font_medium()
                .label(choice.label)
                .when(is_wide, |button| button.w_full())
                .on_click(move |_, window, cx| pick(window, cx));
            div()
                .relative()
                .when(is_wide, |place| place.flex_1())
                .when(!is_wide, |place| place.flex_none())
                .when(choice.is_chosen, |place| place.child(slider.target()))
                .child(button)
        });
        let choices: Vec<_> = choices.collect();
        h_flex()
            .id(self.id)
            .relative()
            .when(is_wide, |field| field.w_full())
            .when(!is_wide, |field| field.flex_none())
            .p_0p5()
            .rounded(colors.radius)
            .border_1()
            .border_color(colors.input)
            .bg(colors.muted)
            .child(slider.mark(move |bounds, window| {
                window.paint_quad(fill(bounds, color).corner_radii(theme::CHIP_RADIUS));
            }))
            .children(choices)
    }
}
