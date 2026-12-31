//! What the pages are made of: figures, facts, and tables.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, StyledExt as _, h_flex,
        menu::{ContextMenuExt as _, PopupMenu},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};

use crate::{popup, theme};

#[derive(Clone, Copy)]
pub(super) enum Width {
    /// All that is left.
    Rest,
    /// At the right edge.
    Number,
    Word,
}

pub(super) struct Column {
    pub title: &'static str,
    pub width: Width,
}

pub(super) const fn column(title: &'static str, width: Width) -> Column {
    Column { title, width }
}

pub(super) type Menu = Rc<dyn Fn(PopupMenu, &mut App) -> PopupMenu>;
type Click = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone, Default)]
pub(super) struct Row {
    pub id: SharedString,
    pub cells: Vec<SharedString>,
    /// How it is.
    pub dot: Option<Hsla>,
    pub color: Option<Hsla>,
    pub is_chosen: bool,
    pub click: Option<Click>,
    /// What a right click offers.
    pub menu: Option<Menu>,
}

impl Row {
    pub fn new(id: impl Into<SharedString>, cells: impl IntoIterator<Item = String>) -> Self {
        Self {
            id: id.into(),
            cells: cells.into_iter().map(SharedString::from).collect(),
            ..Self::default()
        }
    }
}

fn place(width: Width) -> Div {
    let place = div().truncate();
    match width {
        Width::Rest => place.flex_1().min_w_0(),
        Width::Number => place.flex_none().w(theme::STATISTICS_NUMBER).text_right(),
        Width::Word => place.flex_none().w(theme::STATISTICS_WORD),
    }
}

fn pixels_of_row() -> Pixels {
    theme::row_height()
}

pub(super) fn head(columns: &[Column], cx: &App) -> Div {
    let columns = columns.iter();
    line()
        .text_size(theme::SMALL_TEXT)
        .text_color(cx.theme().muted_foreground)
        .children(columns.map(|column| place(column.width).child(column.title)))
}

pub(super) fn line() -> Div {
    h_flex().w_full().h(pixels_of_row()).px_3().gap_3()
}

pub(super) fn cell(width: Width) -> Div {
    place(width)
}

fn row(row: &Row, columns: &[Column], cx: &App) -> AnyElement {
    let colors = cx.theme();
    let cells = row.cells.iter().zip(columns).enumerate();
    let cells = cells.map(|(ix, (text, column))| {
        let place = place(column.width);
        if ix > 0 {
            return place
                .text_color(row.color.unwrap_or(colors.muted_foreground))
                .child(text.clone());
        }
        let dot = row.dot.map(|dot| {
            div()
                .flex_none()
                .size(theme::DOT_SIZE)
                .rounded_full()
                .bg(dot)
        });
        place.child(
            h_flex()
                .gap_2()
                .children(dot)
                .child(div().min_w_0().truncate().child(text.clone())),
        )
    });
    let cells: Vec<_> = cells.collect();
    let click = row.click.clone();
    let line = line()
        .id(row.id.clone())
        .test_support()
        .when(row.is_chosen, |line| line.bg(colors.list_active))
        .when_some(click, |line, click| {
            line.cursor_pointer()
                .hover(|line| line.bg(colors.list_hover))
                .on_click(move |_, window, cx| click(window, cx))
        })
        .children(cells);
    match row.menu.clone() {
        Some(menu) => line
            .when(row.click.is_none(), |line| {
                line.hover(|line| line.bg(colors.list_hover))
            })
            .context_menu(move |all, _, cx| menu(all, cx))
            .into_any_element(),
        None => line.into_any_element(),
    }
}

/// A few rows, one below the other.
pub(super) fn table(columns: &[Column], rows: &[Row], cx: &App) -> AnyElement {
    v_flex()
        .child(head(columns, cx))
        .children(rows.iter().map(|one| row(one, columns, cx)))
        .into_any_element()
}

/// The same for rows that are there already.
pub(super) fn rows_in_sight(
    id: &'static str,
    columns: &'static [Column],
    rows: Vec<Row>,
    scroll: &UniformListScrollHandle,
) -> AnyElement {
    long_table(
        id,
        columns,
        rows.len(),
        move |ix| rows.get(ix).cloned(),
        scroll,
    )
}

/// Many rows. Only those in sight are made and drawn.
pub(super) fn long_table(
    id: &'static str,
    columns: &'static [Column],
    count: usize,
    make: impl Fn(usize) -> Option<Row> + 'static,
    scroll: &UniformListScrollHandle,
) -> AnyElement {
    uniform_list(id, count, move |range, _, cx| {
        let rows = range.filter_map(&make);
        rows.map(|one| row(&one, columns, cx)).collect::<Vec<_>>()
    })
    .track_scroll(scroll)
    .flex_1()
    .min_h_0()
    .into_any_element()
}

/// A part of a page, with its name above.
pub(super) fn part(title: impl Into<SharedString>, content: AnyElement, cx: &App) -> AnyElement {
    popup::card(cx)
        .flex_none()
        .gap_2()
        .child(div().font_semibold().child(title.into()))
        .child(content)
        .into_any_element()
}

/// Single numbers that stand for themselves.
pub(super) fn figures(
    all: impl IntoIterator<Item = (&'static str, Option<String>)>,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme();
    let known = all.into_iter().filter_map(|(name, value)| {
        let value = value?;
        Some(
            v_flex()
                .w(theme::STATISTICS_TILE)
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(name),
                )
                .child(div().font_semibold().truncate().child(value)),
        )
    });
    h_flex()
        .flex_wrap()
        .items_start()
        .gap_x_4()
        .gap_y_2()
        .children(known.collect::<Vec<_>>())
        .into_any_element()
}

/// Names on the left, and what is known on the right.
pub(super) fn facts<'a>(all: impl IntoIterator<Item = (&'a str, String)>, cx: &App) -> AnyElement {
    let colors = cx.theme();
    let lines = all.into_iter().map(|(name, value)| {
        h_flex()
            .items_start()
            .gap_3()
            .py_0p5()
            .child(
                div()
                    .flex_none()
                    .w(theme::STATISTICS_LABEL)
                    .text_color(colors.muted_foreground)
                    .child(name.to_owned()),
            )
            .child(div().flex_1().min_w_0().child(value))
    });
    v_flex()
        .children(lines.collect::<Vec<_>>())
        .into_any_element()
}

/// Why there is nothing.
pub(super) fn nothing(id: &'static str, text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
        .into_any_element()
}
