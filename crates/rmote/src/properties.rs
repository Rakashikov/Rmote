//! What files of a server are, and who may do what with them.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Task,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::Button,
        checkbox::Checkbox,
        dialog::DialogFooter,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div,
};
use rmote_core::{
    FileError, Files, Inside, Item, Kind, Reach, RemotePath, Rights, Unchanged, shown,
};

use crate::{
    controls,
    file_kind::{self, FileKind, is_same_person, kind_name, warning},
    file_panel::{FilePanel, bytes, minute},
    popup, theme,
};

/// So many names are told of what did not work, or of the owners.
const TOLD: usize = 5;
/// How often the count is drawn while the rights change.
const TICK: Duration = Duration::from_millis(150);

struct Properties {
    items: Vec<(RemotePath, Item)>,
    /// Who has signed in.
    user: Option<String>,
    /// What all of them have now, and what they shall have. The rest differs, and stays so.
    before: Rights,
    rights: Rights,
    reach: Reach,
    number: Entity<InputState>,
    is_wrong: bool,
    /// How much is in the folders. `None` while it is counted.
    inside: Option<Result<Inside, FileError>>,
    counting: Option<Task<()>>,
    work: Option<Task<()>>,
    done: Arc<AtomicUsize>,
    outcome: Option<Result<Unchanged, FileError>>,
    _subscription: Subscription,
}

/// As people write it for `chmod`.
fn parsed(text: &str) -> Option<u32> {
    let text = text.trim();
    let is_right =
        (3..=4).contains(&text.len()) && text.bytes().all(|it| (b'0'..=b'7').contains(&it));
    is_right
        .then(|| u32::from_str_radix(text, 8).ok())
        .flatten()
}

fn written(rights: Rights) -> String {
    let mode = rights.mode();
    mode.map(|mode| format!("{mode:03o}")).unwrap_or_default()
}

/// `user` is who has signed in.
pub fn show(
    items: Vec<(RemotePath, Item)>,
    user: Option<String>,
    files: &Files,
    panel: &Entity<FilePanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| Properties::new(items, user, files, window, cx));
    let panel = panel.clone();
    let main = cx.focus_handle();
    let focus = main.clone();
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (entered, clicked) = ((form.clone(), panel.clone()), (form.clone(), panel.clone()));
        let (left, cancelled) = ((form.clone(), panel.clone()), (form.clone(), panel.clone()));
        let shown = form.read(cx);
        let is_over = shown.outcome.is_some();
        let is_busy = shown.work.is_some();
        let way_out = match (is_busy, is_over) {
            (true, _) => "Stop",
            (false, true) => "Close",
            (false, false) => "Cancel",
        };
        let go = (!is_over && shown.has_rights()).then(|| {
            controls::main_action("apply rights")
                .label("Apply")
                .loading(is_busy)
                .on_click(move |_, window, cx| {
                    if apply(&clicked.0, &clicked.1, window, cx) {
                        window.close_dialog(cx);
                    }
                })
        });
        dialog
            .confirm()
            .width(theme::PROPERTIES_WIDTH)
            .title("Rights and properties")
            .child(div().track_focus(&main).child(form.clone()))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .label(way_out)
                            .on_click(move |_, window, cx| {
                                leave(&cancelled.0, &cancelled.1, window, cx);
                                window.close_dialog(cx);
                            }),
                    )
                    .children(go),
            )
            .on_ok(move |_, window, cx| apply(&entered.0, &entered.1, window, cx))
            .on_cancel(move |_, window, cx| {
                leave(&left.0, &left.1, window, cx);
                true
            })
    });
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

/// What has begun ends here, and the panel shows what came of it.
fn leave(form: &Entity<Properties>, panel: &Entity<FilePanel>, window: &mut Window, cx: &mut App) {
    if form.update(cx, |form, _| form.work.take()).is_some() {
        panel.update(cx, |panel, cx| panel.refresh(window, cx));
    }
    panel.focus_handle(cx).focus(window, cx);
}

/// Whether the dialog may close.
fn apply(
    form: &Entity<Properties>,
    panel: &Entity<FilePanel>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let shown = form.read(cx);
    if shown.work.is_some() {
        return false;
    }
    let is_open = shown.outcome.is_none() && shown.has_rights();
    if is_open && shown.is_number_wrong(cx) {
        form.update(cx, |form, cx| {
            form.is_wrong = true;
            cx.notify();
        });
        return false;
    }
    let is_change = shown.rights != shown.before || shown.reach != Reach::default();
    if is_open && is_change {
        if let ([(path, _)], Some(mode)) = (&shown.items[..], shown.rights.mode())
            && shown.reach == Reach::default()
        {
            let path = path.clone();
            panel.update(cx, |panel, cx| panel.set_mode(&path, mode, window, cx));
        } else {
            form.update(cx, |form, cx| form.begin(panel, window, cx));
            return false;
        }
    }
    panel.focus_handle(cx).focus(window, cx);
    true
}

impl Properties {
    fn new(
        items: Vec<(RemotePath, Item)>,
        user: Option<String>,
        files: &Files,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The server would change those of the file that a link leads to.
        let real = items.iter().filter(|(_, item)| item.kind != Kind::Link);
        let before = Rights::shared(real.filter_map(|(_, item)| item.mode));
        let number = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(written(before))
                .placeholder("mixed")
        });
        let subscription = cx.subscribe(&number, |this: &mut Self, number, event, cx| {
            if matches!(event, InputEvent::Change) {
                let typed = parsed(&number.read(cx).value());
                this.is_wrong = false;
                this.rights = typed.map_or(this.rights, Rights::exactly);
                cx.notify();
            }
        });
        let has_folder = items.iter().any(|(_, item)| item.kind == Kind::Folder);
        let counting = has_folder.then(|| {
            let counting = files.count(items.iter().map(|(path, _)| path.clone()).collect());
            cx.spawn(async move |this, cx| {
                let inside = counting.await;
                let _ = this.update(cx, |this: &mut Self, cx| {
                    this.inside = Some(inside);
                    cx.notify();
                });
            })
        });
        Self {
            items,
            user,
            before,
            rights: before,
            reach: Reach::default(),
            number,
            is_wrong: false,
            inside: None,
            counting,
            work: None,
            done: Arc::default(),
            outcome: None,
            _subscription: subscription,
        }
    }

    /// Links have none, and some servers do not tell them.
    fn has_rights(&self) -> bool {
        let mut items = self.items.iter();
        items.any(|(_, item)| item.kind != Kind::Link && item.mode.is_some())
    }

    fn is_number_wrong(&self, cx: &App) -> bool {
        let text = self.number.read(cx).value();
        let is_left_open = text.trim().is_empty() && self.rights.mode().is_none();
        parsed(&text).is_none() && !is_left_open
    }

    fn begin(&mut self, panel: &Entity<FilePanel>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = panel.read(cx).files() else {
            self.outcome = Some(Err(FileError::Lost));
            cx.notify();
            return;
        };
        let (items, done) = (self.items.clone(), self.done.clone());
        let change = files.set_rights(items, self.rights, self.reach, done);
        // With this window ends the work as well.
        let ticking = cx.spawn(async move |this, cx| {
            while this.update(cx, |_, cx| cx.notify()).is_ok() {
                cx.background_executor().timer(TICK).await;
            }
        });
        let panel = panel.clone();
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = change.await;
            drop(ticking);
            let _ = this.update_in(cx, |this, window, cx| {
                this.work = None;
                panel.update(cx, |panel, cx| panel.refresh(window, cx));
                if outcome.as_ref().is_ok_and(Vec::is_empty) {
                    panel.focus_handle(cx).focus(window, cx);
                    window.close_dialog(cx);
                }
                this.outcome = Some(outcome);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Yes, no, and as it was where that differs.
    fn tick(&mut self, bit: u32, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = (self.before.set | self.before.clear) & bit == 0;
        if self.rights.set & bit != 0 {
            self.rights.set &= !bit;
            self.rights.clear |= bit;
        } else {
            let is_no = self.rights.clear & bit != 0;
            self.rights.clear &= !bit;
            if !(is_no && was_open) {
                self.rights.set |= bit;
            }
        }
        self.is_wrong = false;
        let text = written(self.rights);
        self.number
            .update(cx, |number, cx| number.set_value(text, window, cx));
        cx.notify();
    }

    /// The name that all of them have.
    fn common<'a>(&'a self, name: impl Fn(&'a Item) -> Option<&'a str>) -> Option<&'a str> {
        let mut names = self.items.iter().map(|(_, item)| name(item));
        let first = names.next()??;
        names.all(|name| name == Some(first)).then_some(first)
    }

    fn render_rights(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let owner = self.common(|item| item.owner.as_deref());
        let group = self.common(|item| item.group.as_deref());
        let is_you = owner.zip(self.user.as_deref());
        let is_you = is_you.is_some_and(|(owner, user)| is_same_person(owner, user));
        let owner = owner.map(|owner| format!("{owner}{}", if is_you { " (you)" } else { "" }));
        let who = |who: &str, name: Option<&str>| match name {
            Some(name) => format!("{who}, {name}"),
            None => who.to_owned(),
        };
        let mut items = self.items.iter().map(|(_, item)| item);
        let has_folder = items.clone().any(Item::opens);
        let (change, run) = match (has_folder, items.all(Item::opens)) {
            (true, true) => ("Add, delete", "Go inside"),
            (true, false) => ("Change", "Run, go in"),
            (false, _) => ("Change", "Run"),
        };
        let place = || div().w(theme::RIGHT_COLUMN).flex().justify_center();
        let head = h_flex()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(div().flex_1().child("Who may"))
            .children(["Read", change, run].map(|label| place().child(label)));
        let rows = [
            (who("Owner", owner.as_deref()), 6),
            (who("Group", group), 3),
            ("Everyone else".to_owned(), 0),
        ];
        let is_still = self.work.is_some() || self.outcome.is_some();
        let rows = rows.map(|(label, shift)| {
            let ticks = [4_u32, 2, 1].map(|bit| {
                let bit = bit << shift;
                let is_open = (self.rights.set | self.rights.clear) & bit == 0;
                place().child(
                    Checkbox::new(SharedString::from(format!("right {bit:#o}")))
                        .checked(self.rights.set & bit != 0)
                        .indeterminate(is_open)
                        .disabled(is_still)
                        .on_click(cx.listener(move |this, _: &bool, window, cx| {
                            this.tick(bit, window, cx);
                        })),
                )
            });
            h_flex()
                .h(theme::row_height())
                .border_t_1()
                .border_color(colors.border)
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(ticks)
        });
        v_flex().gap_1().child(head).children(rows)
    }

    fn render_number(&self, cx: &App) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let mode = self.rights.mode();
        let id = mode.map_or_else(
            || "rights mixed".to_owned(),
            |mode| format!("rights {mode:03o}"),
        );
        let said = if mode.is_some() {
            "The same as a number"
        } else {
            "A dash means that they differ. It stays so until you click on it."
        };
        h_flex()
            .id(SharedString::from(id))
            .test_support()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .text_color(colors.muted_foreground)
                    .child(said),
            )
            .child(
                div()
                    .id("rights number")
                    .test_support()
                    .w(theme::PORT_WIDTH)
                    .child(Input::new(&self.number).font_family(colors.mono_font_family.clone())),
            )
    }

    /// Files and folders apart: what lets somebody into a folder makes a program of a file.
    fn render_reach(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let mut items = self.items.iter();
        if !items.any(|(_, item)| item.kind == Kind::Folder) {
            return None;
        }
        let is_still = self.work.is_some() || self.outcome.is_some();
        let files = Checkbox::new("inside files")
            .label("All files inside")
            .checked(self.reach.files)
            .disabled(is_still)
            .on_click(cx.listener(|this, is_on: &bool, _, cx| {
                this.reach.files = *is_on;
                cx.notify();
            }));
        let folders = Checkbox::new("inside folders")
            .label("All folders inside")
            .checked(self.reach.folders)
            .disabled(is_still)
            .on_click(cx.listener(|this, is_on: &bool, _, cx| {
                this.reach.folders = *is_on;
                cx.notify();
            }));
        let note = self.reach.files.then(|| {
            div()
                .text_size(theme::SMALL_TEXT)
                .text_color(cx.theme().muted_foreground)
                .child(
                    "No file becomes a program: Run is only given where somebody has it already.",
                )
        });
        Some(
            v_flex()
                .gap_2()
                .child("Apply to everything inside, too")
                .child(h_flex().gap_5().child(files).child(folders))
                .children(note),
        )
    }

    fn render_outcome(&self, cx: &App) -> Option<AnyElement> {
        let colors = cx.theme();
        let done = self.done.load(Ordering::Relaxed);
        if self.work.is_some() {
            let count = div()
                .id("rights change")
                .test_support()
                .text_color(colors.muted_foreground)
                .child(format!("Changing the rights… {done} done"));
            return Some(count.into_any_element());
        }
        let unchanged = match self.outcome.as_ref()? {
            Ok(unchanged) => unchanged,
            Err(error) => {
                let said = format!("{error}. {done} were tried before.");
                let said = div().id("unchanged files").test_support().child(said);
                return Some(said.text_color(colors.danger).into_any_element());
            }
        };
        let head = format!("{} of {done} could not be changed", unchanged.len());
        let rows = unchanged.iter().take(TOLD).map(|(path, error)| {
            v_flex()
                .child(div().truncate().child(path.to_string()))
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(error.to_string()),
                )
        });
        let more = unchanged.len().saturating_sub(TOLD);
        let card = popup::card(cx)
            .id("unchanged files")
            .test_support()
            .child(div().text_color(colors.danger).child(head))
            .children(rows)
            .children((more > 0).then(|| format!("and {more} more")));
        Some(card.into_any_element())
    }

    /// What is told of one, and what of many.
    fn facts(&self) -> Vec<(&'static str, String)> {
        let folders = match &self.inside {
            _ if self.counting.is_none() => None,
            None => Some("Counting…".to_owned()),
            Some(Err(_)) => Some("RMote could not count what is inside".to_owned()),
            Some(Ok(inside)) => {
                let most = if inside.is_all { "" } else { "More than " };
                let files = match inside.files {
                    1 => "1 file".to_owned(),
                    files => format!("{files} files"),
                };
                Some(format!("{most}{}, {files}", bytes(inside.bytes)))
            }
        };
        let mut owners = BTreeSet::new();
        for (_, item) in &self.items {
            owners.extend(match (&item.owner, &item.group) {
                (Some(owner), Some(group)) => Some(format!("{owner}, group {group}")),
                (owner, _) => owner.clone(),
            });
        }
        let more = owners.len().saturating_sub(TOLD);
        let mut owners: Vec<_> = owners.into_iter().take(TOLD).collect();
        if more > 0 {
            owners.push(format!("and {more} more"));
        }
        let owners = (!owners.is_empty()).then(|| owners.join("; "));
        let facts = if let [(_, item)] = &self.items[..] {
            let label = match item.kind {
                Kind::Folder => "Folder".to_owned(),
                Kind::Link => "Link".to_owned(),
                Kind::File => kind_name(&shown(&item.name)),
                Kind::Other => "Device".to_owned(),
            };
            let size = match item.size {
                size if size < 1024 => format!("{size} bytes"),
                size => format!("{} ({size} bytes)", bytes(size)),
            };
            [
                ("Type", Some(label)),
                (
                    "Size",
                    folders.or((item.kind == Kind::File).then_some(size)),
                ),
                ("Changed", item.modified.map(|at| minute(at.into()))),
                ("Owner", owners),
            ]
        } else {
            let files = self.items.iter().filter(|(_, item)| !item.opens());
            let size = files.map(|(_, item)| item.size).sum();
            [
                ("Size", Some(folders.unwrap_or_else(|| bytes(size)))),
                ("Owners", owners),
                ("", None),
                ("", None),
            ]
        };
        let facts = facts.into_iter();
        facts
            .filter_map(|(label, text)| Some((label, text?)))
            .collect()
    }

    fn render_subject(&self, cx: &App) -> AnyElement {
        if let [(path, item)] = &self.items[..] {
            let name = shown(&item.name);
            let kind = if item.opens() {
                FileKind::Folder
            } else {
                FileKind::of(&name)
            };
            let place = path.to_string().into();
            return controls::subject(kind.icon(), kind.color(cx), name.into(), place, cx)
                .into_any_element();
        }
        let items = self.items.iter();
        let title = file_kind::sum(items.map(|(_, item)| (item.opens(), 0)));
        let place = self.items.first().and_then(|(path, _)| path.parent());
        let place = place.map(|place| place.to_string()).unwrap_or_default();
        let color = cx.theme().primary;
        controls::subject(IconName::Files, color, title.into(), place.into(), cx).into_any_element()
    }
}

impl Render for Properties {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let is_counted = self.inside.is_some();
        let facts = self.facts().into_iter().map(|(label, text)| {
            h_flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .flex_none()
                        .w(theme::FACT_LABEL)
                        .text_color(colors.muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(text))
        });
        let facts = v_flex()
            .id(if is_counted {
                "inside counted"
            } else {
                "facts"
            })
            .test_support()
            .gap_1()
            .children(facts);
        let has_rights = self.has_rights();
        let are_folders = self.items.iter().all(|(_, item)| item.opens());
        let danger = warning(self.rights.set, are_folders).filter(|_| has_rights);
        let danger = danger.map(|danger| {
            h_flex()
                .id("rights warning")
                .test_support()
                .gap_2()
                .text_color(colors.warning)
                .child(Icon::new(IconName::TriangleAlert).small())
                .child(danger)
        });
        let links = self
            .items
            .iter()
            .filter(|(_, item)| item.kind == Kind::Link);
        let links = match (links.count(), self.items.len()) {
            (0, _) => None,
            (1, 1) => Some("A link has no rights of its own. Those of the file it leads to count."),
            _ => Some("Links have no rights of their own and are left out."),
        };
        v_flex()
            .id("properties")
            .test_support()
            .gap_4()
            .child(self.render_subject(cx))
            .child(facts)
            .children(has_rights.then(|| self.render_rights(cx)))
            .children(danger)
            .children(has_rights.then(|| self.render_number(cx)))
            .children(self.render_reach(cx).filter(|_| has_rights))
            .children(links.map(|said| div().text_color(colors.muted_foreground).child(said)))
            .children(self.is_wrong.then(|| {
                div()
                    .id("wrong rights")
                    .test_support()
                    .text_color(colors.danger)
                    .child("Three or four digits from 0 to 7, such as 644 or 755.")
            }))
            .children(self.render_outcome(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rights_are_read_like_chmod_does() {
        assert_eq!(parsed(" 755 "), Some(0o755));
        assert_eq!(parsed("4711"), Some(0o4711));
        for wrong in ["", "75", "888", "+75", "75555", "7 5"] {
            assert_eq!(parsed(wrong), None, "{wrong:?}");
        }
    }
}
