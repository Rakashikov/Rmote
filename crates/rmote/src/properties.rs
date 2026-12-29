//! What a file of a server is, and who may do what with it.

use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, TestSupportExt as _,
    Window,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::Button,
        checkbox::Checkbox,
        dialog::DialogFooter,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div,
};
use rmote_core::{Item, Kind, RemotePath, shown};

use crate::{
    controls,
    file_kind::{FileKind, kind_name},
    file_panel::{FilePanel, bytes, minute},
    theme,
};

struct Properties {
    item: Item,
    path: RemotePath,
    mode: u32,
    number: Entity<InputState>,
    is_wrong: bool,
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

pub fn show(
    item: Item,
    path: RemotePath,
    panel: &Entity<FilePanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| Properties::new(item, path, window, cx));
    let panel = panel.clone();
    let main = cx.focus_handle();
    let focus = main.clone();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (entered, clicked) = ((form.clone(), panel.clone()), (form.clone(), panel.clone()));
        let (left, cancelled) = (panel.clone(), panel.clone());
        dialog
            .confirm()
            .width(theme::PROPERTIES_WIDTH)
            .title("Rights and properties")
            .child(div().track_focus(&main).child(form.clone()))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .label("Cancel")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                cancelled.focus_handle(cx).focus(window, cx);
                            }),
                    )
                    .child(
                        controls::main_action("apply rights")
                            .label("Apply")
                            .on_click(move |_, window, cx| {
                                if apply(&clicked.0, &clicked.1, window, cx) {
                                    window.close_dialog(cx);
                                }
                            }),
                    ),
            )
            .on_ok(move |_, window, cx| apply(&entered.0, &entered.1, window, cx))
            .on_cancel(move |_, window, cx| {
                left.focus_handle(cx).focus(window, cx);
                true
            })
    });
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

/// Whether the dialog may close.
fn apply(
    form: &Entity<Properties>,
    panel: &Entity<FilePanel>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let shown = form.read(cx);
    if parsed(&shown.number.read(cx).value()).is_none() && shown.item.mode.is_some() {
        form.update(cx, |form, cx| {
            form.is_wrong = true;
            cx.notify();
        });
        return false;
    }
    let (path, mode) = (shown.path.clone(), shown.mode);
    if shown.item.mode.is_some_and(|before| before != mode) {
        panel.update(cx, |panel, cx| panel.set_mode(&path, mode, window, cx));
    }
    panel.focus_handle(cx).focus(window, cx);
    true
}

impl Properties {
    fn new(mut item: Item, path: RemotePath, window: &mut Window, cx: &mut Context<Self>) -> Self {
        if item.kind == Kind::Link {
            // The server would change those of the file it leads to.
            item.mode = None;
        }
        let mode = item.mode.unwrap_or_default();
        let number = cx.new(|cx| InputState::new(window, cx).default_value(format!("{mode:03o}")));
        let subscription = cx.subscribe(&number, |this: &mut Self, number, event, cx| {
            if matches!(event, InputEvent::Change) {
                let typed = parsed(&number.read(cx).value());
                this.is_wrong = false;
                this.mode = typed.unwrap_or(this.mode);
                cx.notify();
            }
        });
        Self {
            item,
            path,
            mode,
            number,
            is_wrong: false,
            _subscription: subscription,
        }
    }

    fn tick(&mut self, bit: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.mode ^= bit;
        self.is_wrong = false;
        let text = format!("{:03o}", self.mode);
        self.number
            .update(cx, |number, cx| number.set_value(text, window, cx));
        cx.notify();
    }

    fn render_rights(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let who = |who: &str, name: &Option<String>| match name {
            Some(name) => format!("{who}, {name}"),
            None => who.to_owned(),
        };
        let (change, run) = if self.item.opens() {
            ("Add, delete", "Go inside")
        } else {
            ("Change", "Run")
        };
        let place = || div().w(theme::RIGHT_COLUMN).flex().justify_center();
        let head = h_flex()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(div().flex_1().child("Who"))
            .children(["Read", change, run].map(|label| place().child(label)));
        let rows = [
            (who("Owner", &self.item.owner), 6),
            (who("Group", &self.item.group), 3),
            ("Everybody else".to_owned(), 0),
        ];
        let rows = rows.map(|(label, shift)| {
            let ticks = [4_u32, 2, 1].map(|bit| {
                let bit = bit << shift;
                place().child(
                    Checkbox::new(SharedString::from(format!("right {bit:#o}")))
                        .checked(self.mode & bit != 0)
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
}

impl Render for Properties {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let name = shown(&self.item.name);
        let kind = if self.item.opens() {
            FileKind::Folder
        } else {
            FileKind::of(&name)
        };
        let label = match self.item.kind {
            Kind::Folder => "Folder".to_owned(),
            Kind::Link => "Link".to_owned(),
            Kind::File => kind_name(&name),
            Kind::Other => "Device".to_owned(),
        };
        let size = match self.item.size {
            size if size < 1024 => format!("{size} bytes"),
            size => format!("{} ({size} bytes)", bytes(size)),
        };
        let owner = match (&self.item.owner, &self.item.group) {
            (Some(owner), Some(group)) => Some(format!("{owner}, group {group}")),
            (owner, _) => owner.clone(),
        };
        let changed = self.item.modified.map(|at| minute(at.into()));
        let is_file = self.item.kind == Kind::File;
        let facts = [
            ("Type", Some(label)),
            ("Size", is_file.then_some(size)),
            ("Changed", changed),
            ("Owner", owner),
        ];
        let facts = facts.into_iter().filter_map(|(label, text)| {
            let row = h_flex()
                .gap_3()
                .child(
                    div()
                        .flex_none()
                        .w(theme::FACT_LABEL)
                        .text_color(colors.muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(text?));
            Some(row)
        });
        let facts: Vec<_> = facts.collect();
        let has_rights = self.item.mode.is_some();
        let number = h_flex()
            .id(SharedString::from(format!("rights {:03o}", self.mode)))
            .test_support()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .text_color(colors.muted_foreground)
                    .child("The same as a number"),
            )
            .child(
                div()
                    .id("rights number")
                    .test_support()
                    .w(theme::PORT_WIDTH)
                    .child(Input::new(&self.number).font_family(colors.mono_font_family.clone())),
            );
        v_flex()
            .id("properties")
            .test_support()
            .gap_4()
            .child(controls::subject(
                kind.icon(),
                kind.color(cx),
                name.into(),
                self.path.to_string().into(),
                cx,
            ))
            .child(v_flex().gap_1().children(facts))
            .children(has_rights.then(|| self.render_rights(cx)))
            .children(has_rights.then_some(number))
            .children((self.item.kind == Kind::Link).then(|| {
                div()
                    .text_color(colors.muted_foreground)
                    .child("A link has no rights of its own. Those of the file it leads to count.")
            }))
            .children(self.is_wrong.then(|| {
                div()
                    .id("wrong rights")
                    .test_support()
                    .text_color(colors.danger)
                    .child("Three or four digits from 0 to 7, such as 644 or 755.")
            }))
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
