//! The few controls everything is built from, in the sizes of the design. The same as in RGit.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, ElementId, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, RenderOnce, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, StyledExt as _, WindowExt as _,
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        tooltip::Tooltip,
        v_flex,
    },
    div, fill,
    prelude::FluentBuilder as _,
};

use rmote_core::What;

use crate::{motion::Slider, popup, theme};

/// A square button with an icon. Give it a tooltip: that is its name.
pub fn icon(id: impl Into<ElementId>) -> Button {
    Button::new(id).ghost().size(theme::ICON_BUTTON)
}

/// A quiet button in a bar: only its icon and word, until the mouse is over it.
pub fn tool(id: impl Into<ElementId>) -> Button {
    Button::new(id).ghost().h(theme::CONTROL_HEIGHT).px_2p5()
}

/// A button that does something, but is not what most people want next.
pub fn action(id: impl Into<ElementId>) -> Button {
    Button::new(id).secondary().h(theme::CONTROL_HEIGHT).px_3()
}

/// The next step. One at a time on the screen.
pub fn main_action(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .primary()
        .h(theme::CONTROL_HEIGHT)
        .px_3()
        .font_semibold()
}

/// Lights a button up: it is switched on.
pub fn lit(button: Button, cx: &App) -> Button {
    // A variant of its own: the mouse makes it brighter, and does not turn it grey.
    let (color, words) = (cx.theme().primary, cx.theme().link);
    let look = ButtonCustomVariant::new(cx)
        // The variant shows a fifth of this one, and the other two as they are.
        .color(color)
        .hover(color.opacity(0.28))
        .active(color.opacity(0.32))
        .foreground(words);
    button.custom(look)
}

/// What is behind a name, when it is not the usual terminal on a server.
pub fn kind_icon(what: &What) -> Option<IconName> {
    match what {
        What::Ssh => None,
        What::Sftp => Some(IconName::FolderOpen),
        What::Ftp(_) => Some(IconName::Globe),
        What::Wsl(_) => Some(IconName::SquareTerminal),
    }
}

/// What a dialog is about: its picture, its name, and where it is.
pub fn subject(
    icon: IconName,
    color: Hsla,
    name: SharedString,
    place: SharedString,
    cx: &App,
) -> impl IntoElement + use<> {
    let colors = cx.theme();
    h_flex()
        .gap_3()
        .p_3()
        .rounded(colors.radius)
        .border_1()
        .border_color(colors.border)
        .bg(colors.muted)
        .child(popup::tile(icon, color))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_semibold().child(name))
                .child(
                    div()
                        .truncate()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(place),
                ),
        )
}

/// The first row of a list of files. It leads to the folder above.
pub fn way_up(id: &'static str, is_lit: bool, cx: &App) -> Stateful<Div> {
    let colors = cx.theme();
    h_flex()
        .id(id)
        .flex_none()
        .h(theme::row_height())
        .w_full()
        .px_3()
        .gap_2()
        .when(is_lit, |row| row.bg(colors.list_active))
        .hover(|row| row.bg(colors.list_hover))
        .tooltip(|window, cx| hint("One folder up (Backspace)", window, cx))
        .child(
            Icon::new(IconName::CornerLeftUp)
                .flex_none()
                .text_color(colors.muted_foreground),
        )
        .child("..")
}

/// A line of the page: what it is about on the left, the control on the right.
pub fn setting(
    title: &'static str,
    hint: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme();
    let hint: SharedString = hint.into();
    h_flex()
        .flex_none()
        .min_h(theme::SETTING_HEIGHT)
        .py_1p5()
        .gap_4()
        .border_b_1()
        .border_color(colors.border)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().font_medium().child(title))
                .when(!hint.is_empty(), |text| {
                    text.child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(hint),
                    )
                }),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// One of the names at the left of a dialog.
pub struct Page {
    pub id: SharedString,
    pub icon: IconName,
    pub label: &'static str,
    pub is_shown: bool,
    /// Something in it is not as usual.
    pub is_marked: bool,
    pub note: Option<SharedString>,
    pub pick: Box<dyn Fn(&mut App)>,
}

/// The pages of a dialog, one below the other. The mark slides between them.
pub fn pages(slider: &Slider, pages: impl IntoIterator<Item = Page>, cx: &App) -> AnyElement {
    let colors = cx.theme();
    let back = colors.list_active;
    let pages: Vec<_> = pages
        .into_iter()
        .map(|page| {
            let pick = page.pick;
            h_flex()
                .id(page.id)
                .test_support()
                .relative()
                .h(theme::CONTROL_HEIGHT)
                .px_2p5()
                .gap_2()
                .cursor_pointer()
                .rounded(theme::CHIP_RADIUS)
                .text_color(if page.is_shown {
                    colors.foreground
                } else {
                    colors.muted_foreground
                })
                .hover(|row| row.text_color(colors.foreground))
                .on_click(move |_, _, cx| pick(cx))
                .when(page.is_shown, |row| row.child(slider.target()))
                .child(Icon::new(page.icon))
                .child(div().flex_1().child(page.label))
                .children(page.note.map(|note| {
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(note)
                }))
                .children(page.is_marked.then(|| mark(page.label, cx)))
        })
        .collect();
    v_flex()
        .flex_none()
        .w(theme::SETTINGS_NAV)
        .gap_0p5()
        .relative()
        .child(slider.mark(move |bounds, window| {
            window.paint_quad(fill(bounds, back).corner_radii(theme::CHIP_RADIUS));
        }))
        .children(pages)
        .into_any_element()
}

fn mark(label: &str, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(SharedString::from(format!("mark {label}")))
        .test_support()
        .flex_none()
        .size(theme::MARK_WIDTH * 2.)
        .rounded_full()
        .bg(cx.theme().primary)
}

/// A quiet line below a list.
pub fn foot(id: &'static str, text: String, cx: &App) -> AnyElement {
    h_flex()
        .id(id)
        .test_support()
        .flex_none()
        .px_3()
        .py_1()
        .border_t_1()
        .border_color(cx.theme().border)
        .text_size(theme::SMALL_TEXT)
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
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

/// What is told under the mouse.
struct Hint {
    text: AnyView,
}

/// Like a tooltip, but never over a menu or a question, which may open while it is on its way.
pub fn hint(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> AnyView {
    let text = Tooltip::new(text.into()).build(window, cx);
    cx.new(|_| Hint { text }).into()
}

impl Render for Hint {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stack = window.context_stack();
        let is_menu_open = stack.iter().any(|part| part.contains("PopupMenu"));
        let is_free = !is_menu_open && !window.has_active_dialog(cx);
        div().children(is_free.then(|| div().id("hint").test_support().child(self.text.clone())))
    }
}
