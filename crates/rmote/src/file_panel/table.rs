//! The files as a table: as many columns as there is room for, and more words about what is picked.

use std::{cell::Cell, cmp::Ordering, rc::Rc};

use gpui_kit::{
    Div, Pixels, StatefulInteractiveElement as _, canvas,
    component::{Sizable as _, StyledExt as _, tooltip::Tooltip},
};

use super::*;
use crate::file_kind::{is_same_person, kind_name, rights, warning};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Column {
    Name,
    Size,
    Type,
    Changed,
    Rights,
    Owner,
}

impl Column {
    const ALL: [Self; 6] = [
        Self::Name,
        Self::Size,
        Self::Type,
        Self::Changed,
        Self::Rights,
        Self::Owner,
    ];
    /// Which come first when there is little room.
    const WANTED: [Self; 5] = [
        Self::Size,
        Self::Changed,
        Self::Rights,
        Self::Type,
        Self::Owner,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Type => "Type",
            Self::Changed => "Changed",
            Self::Rights => "Rights",
            Self::Owner => "Owner",
        }
    }

    /// The name gets what is left.
    fn width(self) -> Pixels {
        match self {
            Self::Name => theme::NAME_LEAST,
            Self::Size => theme::SIZE_COLUMN,
            Self::Type => theme::TYPE_COLUMN,
            Self::Changed => theme::CHANGED_COLUMN,
            Self::Rights => theme::RIGHTS_COLUMN,
            Self::Owner => theme::OWNER_COLUMN,
        }
    }

    fn compare(self, one: &Item, other: &Item) -> Ordering {
        match self {
            // The core has sorted them so.
            Self::Name => Ordering::Equal,
            Self::Size => one.size.cmp(&other.size),
            Self::Type => kind_of(one).cmp(&kind_of(other)),
            Self::Changed => one.modified.cmp(&other.modified),
            Self::Rights => one.mode.cmp(&other.mode),
            Self::Owner => one.owner.cmp(&other.owner),
        }
    }

    /// The largest and the newest are looked for more often.
    fn begins_with_the_most(self) -> bool {
        matches!(self, Self::Size | Self::Changed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sort {
    column: Column,
    is_down: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            column: Column::Name,
            is_down: false,
        }
    }
}

/// How wide the panel was, the last time that it was drawn.
#[derive(Clone, Default)]
pub(super) struct Room(Rc<Cell<Pixels>>);

fn fitting(room: Pixels) -> Vec<Column> {
    let mut left = room - Column::Name.width();
    let mut fits = vec![Column::Name];
    for column in Column::WANTED {
        if left < column.width() {
            break;
        }
        left -= column.width();
        fits.push(column);
    }
    let all = Column::ALL.into_iter();
    all.filter(|column| fits.contains(column)).collect()
}

fn kind_of(item: &Item) -> String {
    match item.kind {
        Kind::Folder => "Folder".to_owned(),
        Kind::Link => "Link".to_owned(),
        Kind::Other => "Device".to_owned(),
        Kind::File => kind_name(&shown(&item.name)),
    }
}

/// As short as a column needs it: `Today, 11:52`.
fn when(at: u64, now: u64, zone: &TimeZone) -> String {
    let (Some(then), Some(now)) = (local(at, zone), local(now, zone)) else {
        return String::new();
    };
    if then.date() == now.date() {
        then.strftime("Today, %H:%M").to_string()
    } else if then.year() == now.year() {
        then.strftime("%b %-d, %H:%M").to_string()
    } else {
        then.strftime("%b %-d, %Y").to_string()
    }
}

/// Folders stay in front.
pub(super) fn arranged(all: &[Item], sort: Sort, shows_hidden: bool) -> Vec<Item> {
    let seen = all
        .iter()
        .filter(|item| shows_hidden || !item.name.starts_with(b"."));
    let mut items: Vec<_> = seen.cloned().collect();
    if sort != Sort::default() {
        let folders = items.partition_point(Item::opens);
        for part in {
            let (one, other) = items.split_at_mut(folders);
            [one, other]
        } {
            if sort.is_down && sort.column == Column::Name {
                part.reverse();
            } else if sort.is_down {
                part.sort_by(|one, other| sort.column.compare(other, one));
            } else {
                part.sort_by(|one, other| sort.column.compare(one, other));
            }
        }
    }
    items
}

impl FilePanel {
    pub(super) fn columns(&self) -> Vec<Column> {
        fitting(self.room.0.get())
    }

    /// Draws again when another column fits.
    pub(super) fn measure(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (room, panel) = (self.room.clone(), cx.entity().downgrade());
        canvas(
            move |bounds, _, cx| {
                let before = room.0.replace(bounds.size.width);
                if fitting(before) != fitting(bounds.size.width) {
                    cx.defer(move |cx| {
                        let _ = panel.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, (), _, _| (),
        )
        .absolute()
        .size_full()
    }

    fn sort_by(&mut self, column: Column, window: &mut Window, cx: &mut Context<Self>) {
        self.sort = Sort {
            column,
            is_down: if self.sort.column == column {
                !self.sort.is_down
            } else {
                column.begins_with_the_most()
            },
        };
        self.arrange(window, cx);
    }

    /// The same files in another order, or without some of them.
    pub(super) fn arrange(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.path.clone() {
            let all = std::mem::take(&mut self.all);
            self.arrive(path, all, None, window, cx);
            cx.notify();
        }
    }

    pub(super) fn render_heads(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let heads = self.columns().into_iter().map(|column| {
            let is_sorted = self.sort.column == column;
            let arrow = if self.sort.is_down {
                IconName::ArrowDown
            } else {
                IconName::ArrowUp
            };
            cell(column)
                .id(SharedString::from(format!("sort {}", column.label())))
                .test_support()
                .flex()
                .items_center()
                .gap_1()
                .when(column == Column::Size, |head| head.justify_end())
                .cursor_pointer()
                .hover(|head| head.text_color(colors.foreground))
                .when(is_sorted, |head| head.text_color(colors.foreground))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.sort_by(column, window, cx);
                }))
                .child(column.label())
                .children(is_sorted.then(|| Icon::new(arrow).size(theme::SMALL_ICON)))
        });
        h_flex()
            .flex_none()
            .h(theme::SIDEBAR_FIELD)
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(colors.border)
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .children(heads.collect::<Vec<_>>())
    }

    pub(super) fn render_cells(&self, item: &Item, zone: &TimeZone, cx: &App) -> Vec<AnyElement> {
        let colors = cx.theme();
        let name = SharedString::from(shown(&item.name));
        let kind = if item.opens() {
            FileKind::Folder
        } else {
            FileKind::of(&name)
        };
        let icon = match item.kind {
            Kind::Folder => IconName::Folder,
            Kind::Link if item.leads_to_folder => IconName::FolderSymlink,
            Kind::Link => IconName::FileSymlink,
            Kind::File | Kind::Other => kind.icon(),
        };
        // Cut, and not yet somewhere else.
        let is_leaving = self.is_cut(&item.name, cx);
        let cells = self.columns().into_iter().map(|column| {
            let text = match column {
                Column::Name => {
                    return h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .when(is_leaving, |cell| cell.opacity(theme::FAINT))
                        .child(Icon::new(icon).flex_none().text_color(kind.color(cx)))
                        .child(div().min_w_0().truncate().child(name.clone()))
                        .into_any_element();
                }
                Column::Size if item.kind == Kind::File => bytes(item.size),
                Column::Size => String::new(),
                Column::Type => kind_of(item),
                Column::Changed => {
                    let at = item.modified.map(u64::from);
                    at.map(|at| when(at, now(), zone)).unwrap_or_default()
                }
                Column::Rights => item.mode.map(rights).unwrap_or_default(),
                Column::Owner => item.owner.clone().unwrap_or_default(),
            };
            cell(column)
                .truncate()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .when(column == Column::Size, |cell| cell.text_right())
                .when(column == Column::Rights, |cell| {
                    cell.font_family(colors.mono_font_family.clone())
                })
                .child(text)
                .into_any_element()
        });
        cells.collect()
    }

    /// What is picked, in words, and what most people want to do with it.
    pub(super) fn render_picked(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let [item] = self.picked()[..] else {
            return None;
        };
        let colors = cx.theme();
        let name = SharedString::from(shown(&item.name));
        let kind = if item.opens() {
            FileKind::Folder
        } else {
            FileKind::of(&name)
        };
        let mut facts = vec![kind_of(item)];
        if item.kind == Kind::File {
            facts.push(bytes(item.size));
        }
        facts.extend(item.modified.map(|at| minute(at.into())));
        let whole = name.clone();
        let head = h_flex()
            .gap_2()
            .child(
                Icon::new(kind.icon())
                    .flex_none()
                    .text_color(kind.color(cx)),
            )
            .child(
                v_flex()
                    .id("picked file name")
                    .flex_1()
                    .min_w_0()
                    .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
                    .child(div().truncate().text_sm().font_semibold().child(name))
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(facts.join("  ·  ")),
                    ),
            );
        // The rights of a link mean nothing: those of its target count.
        let mode = item.mode.filter(|_| item.kind != Kind::Link);
        let button = |id: &'static str, icon: IconName, label: &'static str| {
            controls::action(id)
                .flex_1()
                .min_w_0()
                .h(theme::SIDEBAR_FIELD)
                .small()
                .icon(icon)
                .label(label)
        };
        let buttons = h_flex()
            .gap_2()
            .when(!item.opens(), |row| {
                row.child(
                    button("picked file edit", IconName::Pencil, "Edit")
                        .tooltip("Opens here, and what you save goes back to the server (F4)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_picked(How::Edit, window, cx);
                        })),
                )
            })
            .child(
                button("picked file download", IconName::Download, "Download")
                    .tooltip("To this computer (Ctrl+D)")
                    .on_click(cx.listener(|this, _, window, cx| this.download(false, window, cx))),
            )
            .child(
                button("picked file rights", IconName::Shield, "Rights")
                    .tooltip("Change who may do what with it (Alt+Enter)")
                    .on_click(cx.listener(|this, _, window, cx| this.properties(window, cx))),
            );
        let strip = v_flex()
            .id("picked file")
            .test_support()
            .flex_none()
            .px_3()
            .py_2()
            .gap_1p5()
            .border_t_1()
            .border_color(colors.border)
            .child(head)
            .children(mode.map(|mode| self.render_access(item, mode, cx)))
            .child(buttons);
        Some(strip.into_any_element())
    }

    /// Who may do what, with a tick for every yes.
    fn render_access(
        &self,
        item: &Item,
        mode: u32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let place = || h_flex().flex_none().w(theme::MAY_COLUMN).justify_center();
        let words = if item.opens() {
            ["Look", "Change", "Go in"]
        } else {
            ["Read", "Change", "Run"]
        };
        let head = h_flex()
            .h(theme::MAY_ROW)
            .text_color(colors.muted_foreground)
            .child(div().flex_1().child("Who may"))
            .children(words.map(|word| place().child(word)));
        let user = self.connection.read(cx).user();
        let is_mine = item.owner.as_deref().zip(user);
        let is_mine = is_mine.is_some_and(|(owner, user)| is_same_person(owner, user));
        let rows = [
            ("Owner", item.owner.clone(), 6),
            ("Group", item.group.clone(), 3),
            ("Everyone else", None, 0),
        ];
        let danger = warning(mode, item.opens());
        let rows = rows.map(|(who, name, shift)| {
            let may = [4, 2, 1].map(|bit| mode >> shift & bit != 0);
            let signs = may.into_iter().enumerate().map(|(ix, may)| {
                // Strangers who may change it are worth a look.
                let color = if shift == 0 && ix == 1 && danger.is_some() {
                    colors.warning
                } else {
                    colors.success
                };
                place().child(if may {
                    Icon::new(IconName::Check)
                        .small()
                        .text_color(color)
                        .into_any_element()
                } else {
                    div()
                        .text_color(colors.muted_foreground.opacity(theme::FAINT))
                        .child("–")
                        .into_any_element()
                })
            });
            let digits = may.map(|may| if may { '1' } else { '0' });
            let digits: String = digits.into_iter().collect();
            let name = name.map(|name| {
                let is_you = shift == 6 && is_mine;
                if is_you {
                    format!("{name} (you)")
                } else {
                    name
                }
            });
            h_flex()
                .id(SharedString::from(format!("{who} may {digits}")))
                .test_support()
                .h(theme::MAY_ROW)
                .border_t_1()
                .border_color(colors.border)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(div().flex_none().child(who))
                        .children(name.map(|name| {
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(colors.muted_foreground)
                                .child(name)
                        }))
                        .children(danger.filter(|_| shift == 0).map(|danger| {
                            h_flex()
                                .id("picked file warning")
                                .test_support()
                                .flex_none()
                                .text_color(colors.warning)
                                .tooltip(move |window, cx| Tooltip::new(danger).build(window, cx))
                                .child(Icon::new(IconName::TriangleAlert).small())
                        })),
                )
                .children(signs)
        });
        v_flex()
            .text_size(theme::SMALL_TEXT)
            .child(head)
            .children(rows)
    }
}

fn cell(column: Column) -> Div {
    match column {
        Column::Name => div().flex_1().min_w_0(),
        column => div().flex_none().w(column.width() - theme::COLUMN_GAP),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_needs_room() {
        let wide = fitting(theme::FILES_MOST);
        assert_eq!(wide, Column::ALL);
        assert_eq!(fitting(theme::FILES_LEAST)[0], Column::Name);
        assert!(fitting(theme::FILES_LEAST).len() < 4);
        assert_eq!(fitting(Pixels::ZERO), [Column::Name]);
    }

    #[test]
    fn a_time_is_as_short_as_its_age_allows() {
        let zone = TimeZone::fixed(jiff::tz::offset(5));
        let now = 1_798_495_200;
        assert_eq!(when(now - 3600, now, &zone), "Today, 02:00");
        assert_eq!(when(now - 4 * 3600, now, &zone), "Dec 28, 23:00");
        assert_eq!(when(now - 400 * 86_400, now, &zone), "Nov 24, 2025");
    }
}
