//! The list of what is remembered.

use std::ops::Range;

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, InteractiveElement as _, IntoElement, Modifiers,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _,
    assets::IconName,
    component::{ActiveTheme as _, Icon, h_flex, tooltip::Tooltip, v_flex},
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rmote_core::{Entry, Passwords, With};

use super::{PasswordsWindow, Tab};
use crate::theme;

const HIDDEN: &str = "••••••••";

pub(super) struct Row {
    pub entry: Entry,
    pub cells: [String; 3],
    pub is_kept: bool,
}

/// What it is, who, and where. For the table and for the exported file.
pub(super) fn cells(entry: &Entry, rules: &Passwords) -> [String; 3] {
    match entry {
        Entry::Password { user, host, port } => {
            let server = match (*port, host.contains(':')) {
                (22, _) => host.clone(),
                (port, true) => format!("[{host}]:{port}"),
                (port, false) => format!("{host}:{port}"),
            };
            ["SSH".to_owned(), user.clone(), server]
        }
        Entry::Passphrase { file } => [
            "SSH key".to_owned(),
            String::new(),
            file.display().to_string(),
        ],
        Entry::Credential(id) => {
            let (name, user) = rules
                .credential(*id)
                .map(|one| (one.name.clone(), one.user.clone()))
                .unwrap_or_default();
            ["Credential".to_owned(), user, name]
        }
    }
}

impl PasswordsWindow {
    /// In the order of the table, and only what is searched for.
    pub(super) fn rows(&self, cx: &App) -> Vec<Row> {
        let rules = self.rules(cx);
        let mut rows: Vec<Row> = match self.tab {
            Tab::Passwords => {
                let entries = rules.entries().iter();
                let is_one = |entry: &&Entry| !matches!(entry, Entry::Credential(_));
                let row = |entry: &Entry| Row {
                    entry: entry.clone(),
                    cells: cells(entry, rules),
                    is_kept: true,
                };
                entries.filter(is_one).map(row).collect()
            }
            Tab::Credentials => {
                let hosts = self.library.read(cx).hosts();
                let row = |one: &rmote_core::Credential| {
                    let entry = Entry::Credential(one.id);
                    let with = match &one.with {
                        With::Key(file) => file.display().to_string(),
                        With::Password => "Password".to_owned(),
                    };
                    let used = match hosts.with_credential(one.id).len() {
                        0 => with,
                        1 => format!("{with}, 1 server"),
                        count => format!("{with}, {count} servers"),
                    };
                    Row {
                        is_kept: rules.entries().contains(&entry),
                        entry,
                        cells: [one.name.clone(), one.user.clone(), used],
                    }
                };
                rules.credentials().iter().map(row).collect()
            }
        };
        let query = self.search.read(cx).value().to_lowercase();
        rows.retain(|row| {
            let text = row.cells.join(" ").to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        });
        let (column, is_backwards) = self.order;
        rows.sort_by_cached_key(|row| {
            let [first, second, third] = row.cells.each_ref().map(|cell| cell.to_lowercase());
            match column {
                0 => [first, third, second],
                1 => [second, third, first],
                _ => [third, second, first],
            }
        });
        if is_backwards {
            rows.reverse();
        }
        rows
    }

    /// With whether it is a real one.
    pub(super) fn secret(&self, entry: &Entry, is_kept: bool) -> (SharedString, bool) {
        if !is_kept {
            return ("None".into(), false);
        }
        match &self.shown {
            None => (HIDDEN.into(), false),
            Some(shown) => match shown.get(entry) {
                Some(Some(secret)) => (secret.reveal().to_owned().into(), true),
                _ => ("It cannot be read".into(), false),
            },
        }
    }

    fn sort(&mut self, column: usize, cx: &mut Context<Self>) {
        let (now, is_backwards) = self.order;
        self.order = (column, now == column && !is_backwards);
        cx.notify();
    }

    fn pick(&mut self, ix: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let Some(row) = rows.get(ix) else {
            return;
        };
        if modifiers.shift {
            let range = self.anchor.min(ix)..=self.anchor.max(ix);
            let rows = rows.iter().enumerate();
            let rows = rows.filter(|(ix, _)| range.contains(ix));
            self.chosen = rows.map(|(_, row)| row.entry.clone()).collect();
        } else {
            self.anchor = ix;
            if !modifiers.secondary(cx) {
                self.chosen = vec![row.entry.clone()];
            } else if self.chosen.contains(&row.entry) {
                self.chosen.retain(|one| *one != row.entry);
            } else {
                self.chosen.push(row.entry.clone());
            }
        }
        cx.notify();
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let is_chosen = self.chosen.contains(&row.entry);
        let (secret, is_real) = self.secret(&row.entry, row.is_kept);
        let [first, second, third] = row.cells.clone();
        let users = SharedString::from(self.used_by(&row.entry, cx).unwrap_or_default());
        let cell = |text: String| div().flex_1().min_w_0().truncate().child(text);
        h_flex()
            .id(("password row", ix))
            .test_support()
            .h(theme::row_height())
            .w_full()
            .px_3()
            .gap_3()
            .when(is_chosen, |row| row.bg(colors.list_active))
            .hover(|row| row.bg(colors.list_hover))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.pick(ix, event.modifiers(), cx);
                if event.click_count() == 2 {
                    this.edit_credential(window, cx);
                }
            }))
            .opacity(self.entrance.part(ix))
            .when(!users.is_empty(), |row| {
                row.tooltip(move |window, cx| Tooltip::new(users.clone()).build(window, cx))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        Icon::new(match &row.entry {
                            Entry::Password { .. } => IconName::KeyRound,
                            Entry::Passphrase { .. } => IconName::FileKey,
                            Entry::Credential(_) => IconName::UserRound,
                        })
                        .flex_none()
                        .size(theme::SMALL_ICON)
                        .text_color(colors.muted_foreground),
                    )
                    .child(cell(first)),
            )
            .child(cell(second))
            .child(cell(third))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(is_real, |cell| {
                        cell.font_family(colors.mono_font_family.clone())
                            .font_features(theme::plain_letters())
                    })
                    .when(!is_real, |cell| cell.text_color(colors.muted_foreground))
                    .child(secret),
            )
            .into_any_element()
    }

    /// The names of the servers that sign in with it.
    pub fn used_by(&self, entry: &Entry, cx: &App) -> Option<String> {
        let users = self.users(std::slice::from_ref(entry), cx);
        let names: Vec<_> = users.into_iter().map(|host| host.name).collect();
        (!names.is_empty()).then(|| format!("Used by {}", names.join(", ")))
    }

    pub(super) fn render_table(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let titles = match self.tab {
            Tab::Passwords => ["Protocol", "User", "Server"],
            Tab::Credentials => ["Name", "User", "Signs in with"],
        };
        let (column, is_backwards) = self.order;
        let title = |ix: usize, text: &'static str| {
            h_flex()
                .id(("password column", ix))
                .test_support()
                .flex_1()
                .min_w_0()
                .gap_1()
                .cursor_pointer()
                .hover(|title| title.text_color(colors.foreground))
                .on_click(cx.listener(move |this, _, _, cx| this.sort(ix, cx)))
                .child(text)
                .when(ix == column, |title| {
                    title.child(
                        Icon::new(if is_backwards {
                            IconName::ArrowDown
                        } else {
                            IconName::ArrowUp
                        })
                        .size(theme::SMALL_ICON),
                    )
                })
        };
        let titles: Vec<_> = titles
            .into_iter()
            .enumerate()
            .map(|(ix, text)| title(ix, text))
            .collect();
        let rows = self.rows(cx);
        let count = rows.len();
        let nothing = match (self.tab, self.search.read(cx).value().trim().is_empty()) {
            (_, false) => "Nothing fits.",
            (Tab::Passwords, true) => "Nothing is saved yet. RMote offers it after a sign-in.",
            (Tab::Credentials, true) => {
                "No credentials yet. One name and password can serve many servers."
            }
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .border_1()
            .border_color(colors.border)
            .rounded(colors.radius)
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_none()
                    .h(theme::row_height())
                    .px_3()
                    .gap_3()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .border_b_1()
                    .border_color(colors.border)
                    .children(titles)
                    .child(div().flex_1().child("Password")),
            )
            .map(|table| {
                if count == 0 {
                    let note = div().id("no passwords").test_support().p_3();
                    return table.child(note.text_color(colors.muted_foreground).child(nothing));
                }
                table.child(
                    uniform_list(
                        "passwords",
                        count,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            let rows = rows.iter().enumerate();
                            let rows = rows.skip(range.start).take(range.len());
                            rows.map(|(ix, row)| this.render_row(ix, row, cx))
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0(),
                )
            })
    }
}
