//! What the questions of RMote are made of: what it is about, and answers that say what they do.

use gpui_kit::{
    AnyElement, App, ElementId, Hsla, IntoElement, ParentElement as _, SharedString, Styled as _,
    assets::IconName,
    component::{ActiveTheme as _, Icon, StyledExt as _, button::Button, h_flex, v_flex},
    div,
};

use crate::theme;

/// A picture on a field of its colour.
pub fn tile(icon: IconName, color: Hsla) -> impl IntoElement + use<> {
    h_flex()
        .flex_none()
        .size(theme::SUBJECT_ICON)
        .justify_center()
        .rounded(theme::CHIP_RADIUS)
        .bg(color.opacity(0.14))
        .child(Icon::new(icon).text_color(color))
}

/// An answer that says what comes of it. A click is enough.
pub fn choice(
    id: impl Into<ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
    text: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let colors = cx.theme();
    let label = label.into();
    Button::new(id)
        .outline()
        .w_full()
        .h(theme::CHOICE_HEIGHT)
        .px_3()
        .accessibility_label(label.clone())
        .child(
            h_flex()
                .w_full()
                .gap_3()
                .child(Icon::new(icon).flex_none().text_color(colors.link))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .items_start()
                        .child(div().font_semibold().child(label))
                        .child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child(text.into()),
                        ),
                ),
        )
}

/// A field with a frame, for what the question is about.
pub fn card(cx: &App) -> gpui_kit::Div {
    let colors = cx.theme();
    v_flex()
        .p_3()
        .gap_1()
        .rounded(colors.radius)
        .border_1()
        .border_color(colors.border)
        .bg(colors.muted)
}

/// What is lost, and what is not.
pub fn fate(goes: &[SharedString], stays: &[SharedString], cx: &App) -> AnyElement {
    let colors = cx.theme();
    let side =
        |title: &'static str, lines: &[SharedString], icon: fn() -> IconName, color: Hsla| {
            let lines = lines.iter().map(|line| {
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(Icon::new(icon()).flex_none().mt_1().text_color(color))
                    .child(div().flex_1().min_w_0().child(line.clone()))
            });
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().font_semibold().child(title))
                .children(lines.collect::<Vec<_>>())
        };
    h_flex()
        .items_start()
        .gap_4()
        .child(side("Goes", goes, || IconName::X, colors.danger))
        .child(side("Stays", stays, || IconName::Check, colors.success))
        .into_any_element()
}
