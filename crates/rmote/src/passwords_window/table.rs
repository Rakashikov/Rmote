//! The list of what is remembered.

use std::ops::Range;

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, InteractiveElement as _, IntoElement, Modifiers,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _,
    assets::IconName,
    component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex},
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use jiff::tz::TimeZone;
use rmote_core::{Entry, Passwords, With};

use super::{PasswordsWindow, Tab};
use crate::{controls, popup, start::ago, theme, workspace::now};

const HIDDEN: &str = "••••••••";

pub(super) struct Row {
    pub entry: Entry,
    pub cells: [String; 3],
    pub is_kept: bool,
}

/// What it is, who, and where. For the table and for the exported file.
pub(super) fn cells(entry: &Entry, rules: &Passwords) -> [String; 3] {
    match entry {
        Entry::Password { user, host, port } | Entry::Root { user, host, port } => {
            let server = match (*port, host.contains(':')) {
                (22, _) => host.clone(),
                (port, true) => format!("[{host}]:{port}"),
                (port, false) => format!("{host}:{port}"),
            };
            let kind = match entry {
                Entry::Root { .. } => "sudo",
                _ => "SSH",
            };
            [kind.to_owned(), user.clone(), server]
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
            Tab::Protection => Vec::new(),
        };
        let query = self.search.read(cx).value().to_lowercase();
        rows.retain(|row| {
            let text = row.cells.join(" ").to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        });
        rows.sort_by_cached_key(|row| {
            let [first, second, third] = row.cells.each_ref().map(|cell| cell.to_lowercase());
            [first, third, second]
        });
        rows
    }

    /// With whether it is a real one.
    pub(super) fn secret(&self, entry: &Entry, is_kept: bool) -> (SharedString, bool) {
        if !is_kept {
            return ("None".into(), false);
        }
        match self.shown.get(entry) {
            None => (HIDDEN.into(), false),
            Some(Some(secret)) => (secret.reveal().to_owned().into(), true),
            Some(None) => ("It cannot be read".into(), false),
        }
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

    /// The last visit to the server that this password is for.
    fn last_used(&self, entry: &Entry, cx: &App) -> Option<String> {
        let recent = self.library.read(cx).hosts().recent().iter();
        let at = recent
            .filter(|visit| Entry::password(&visit.address) == *entry)
            .map(|visit| visit.at)
            .max()?;
        Some(format!("Used {}", ago(at, now(), &TimeZone::system())))
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let is_chosen = self.chosen.contains(&row.entry);
        let (secret, is_real) = self.secret(&row.entry, row.is_kept);
        let [first, second, third] = row.cells.clone();
        let users = self.used_by(&row.entry, cx);
        let (icon, color, name, place, about) = match &row.entry {
            Entry::Password { .. } => {
                let used = self.last_used(&row.entry, cx).unwrap_or_default();
                let about = ["Server password".to_owned(), used];
                (IconName::Server, colors.primary, second, third, about)
            }
            Entry::Root { .. } => {
                let about = ["For root, through sudo".to_owned(), String::new()];
                (IconName::Shield, colors.warning, second, third, about)
            }
            Entry::Passphrase { file } => {
                let name = file.file_stem().unwrap_or_default().to_string_lossy();
                let about = ["Passphrase of a key".to_owned(), String::new()];
                (
                    IconName::FileKey,
                    colors.success,
                    name.into_owned(),
                    third,
                    about,
                )
            }
            Entry::Credential(_) => {
                let used = users.clone().unwrap_or_else(|| "Not used yet".to_owned());
                (IconName::User, colors.magenta, first, second, [third, used])
            }
        };
        let small = |text: String| {
            div()
                .truncate()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .child(text)
        };
        let is_shown = self.shown.contains_key(&row.entry);
        let entries = || (row.entry.clone(), row.entry.clone(), row.entry.clone());
        let (shown, copied, deleted) = entries();
        h_flex()
            .id(("password row", ix))
            .test_support()
            .h(theme::PASSWORD_ROW)
            .w_full()
            .px_3()
            .gap_3()
            .border_b_1()
            .border_color(colors.border)
            .when(is_chosen, |row| row.bg(colors.list_active))
            .hover(|row| row.bg(colors.list_hover))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.pick(ix, event.modifiers(), cx);
                if event.click_count() == 2 {
                    this.edit_credential(ix, window, cx);
                }
            }))
            .opacity(self.entrance.part(ix))
            .child(popup::tile(icon, color))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_semibold().child(name))
                    .child(small(place)),
            )
            .child(v_flex().flex_1().min_w_0().children(about.map(small)))
            .child(
                div()
                    .flex_none()
                    .w(theme::SECRET_WIDTH)
                    .truncate()
                    .when(is_real, |cell| {
                        cell.font_family(colors.mono_font_family.clone())
                            .font_features(theme::plain_letters())
                    })
                    .when(!is_real, |cell| cell.text_color(colors.muted_foreground))
                    .child(secret),
            )
            .child(
                h_flex()
                    .flex_none()
                    .when(matches!(row.entry, Entry::Credential(_)), |buttons| {
                        buttons.child(
                            controls::icon(("edit credential", ix))
                                .icon(IconName::Pencil)
                                .tooltip("Change it")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.edit_credential(ix, window, cx);
                                })),
                        )
                    })
                    .child(
                        controls::icon(("show password", ix))
                            .icon(if is_shown {
                                IconName::EyeOff
                            } else {
                                IconName::Eye
                            })
                            .tooltip(if is_shown { "Hide it" } else { "Show it" })
                            .disabled(!row.is_kept)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.show(vec![shown.clone()], window, cx);
                            })),
                    )
                    .child(
                        controls::icon(("copy password", ix))
                            .icon(IconName::Copy)
                            .tooltip("Copy it for 30 seconds")
                            .disabled(!row.is_kept)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.copy(copied.clone(), window, cx);
                            })),
                    )
                    .child(
                        controls::icon(("delete password", ix))
                            .icon(IconName::Trash)
                            .tooltip("Delete it…")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_to_delete(vec![deleted.clone()], window, cx);
                            })),
                    ),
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
        let rows = self.rows(cx);
        let count = rows.len();
        let nothing = match (self.tab, self.search.read(cx).value().trim().is_empty()) {
            (_, false) => "Nothing fits.",
            (Tab::Protection, true) => "",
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
