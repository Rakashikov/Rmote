//! What has to be asked about files: a name, and whether something shall go for good.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    App, AppContext as _, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogFooter,
        input::{Input, InputState},
        v_flex,
    },
    div,
};
use rmote_core::{FileError, Files, Inside, Item, Kind, RemotePath, shown};

use crate::{
    file_panel::{FilePanel, bytes},
    theme,
};

/// Why this is no name on a server.
fn wrong(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("It needs a name.")
    } else if name.contains(['/', '\0']) {
        Some("A name cannot have a / in it.")
    } else if name == "." || name == ".." {
        Some("This name means another folder.")
    } else {
        None
    }
}

/// `then` gets the new name, unless it is still the old one.
pub fn name(
    title: &'static str,
    ok: &'static str,
    before: &str,
    panel: &Entity<FilePanel>,
    then: impl Fn(&mut FilePanel, String, &mut Window, &mut gpui_kit::Context<FilePanel>) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let field = cx.new(|cx| InputState::new(window, cx).default_value(before.to_owned()));
    let first = field.clone();
    let complaint = Rc::new(RefCell::new(None));
    let (panel, before, then) = (panel.clone(), before.to_owned(), Rc::new(then));
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (yes, no, then) = (panel.clone(), panel.clone(), then.clone());
        let (field, before, said) = (field.clone(), before.clone(), complaint.clone());
        let why: Option<&str> = *complaint.borrow();
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(title)
            .ok_text(ok)
            .cancel_text("Cancel")
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .id("file name")
                            .test_support()
                            .child(Input::new(&field)),
                    )
                    .children(why.map(|why| div().text_color(cx.theme().danger).child(why))),
            )
            .on_ok(move |_, window, cx| {
                let name = field.read(cx).value().to_string();
                if let Some(why) = wrong(&name) {
                    *said.borrow_mut() = Some(why);
                    window.refresh();
                    return false;
                }
                yes.update(cx, |panel, cx| {
                    if name != before {
                        then(panel, name, window, cx);
                    }
                    panel.focus_handle(cx).focus(window, cx);
                });
                true
            })
            .on_cancel(move |_, window, cx| {
                no.focus_handle(cx).focus(window, cx);
                true
            })
    });
    // A menu gives the keys back to where they were.
    window.defer(cx, move |window, cx| {
        first.update(cx, |field, cx| {
            field.focus(window, cx);
            field.select_all(window, cx);
        });
    });
}

/// How much is inside, as soon as it is known.
struct Counted(Option<Result<Inside, FileError>>);

impl Counted {
    fn text(&self) -> SharedString {
        let inside = match &self.0 {
            None => return "Counting…".into(),
            Some(Err(_)) => return "RMote could not count what is inside.".into(),
            Some(Ok(inside)) => inside,
        };
        let more = if inside.is_all { "" } else { "more than " };
        let size = bytes(inside.bytes);
        match inside.files {
            0 if inside.is_all => "No files inside".into(),
            1 if inside.is_all => format!("1 file, {size}").into(),
            files => format!("{more}{files} files, {size}").into(),
        }
    }
}

pub fn delete(
    items: &[&Item],
    paths: Vec<RemotePath>,
    files: &Files,
    panel: &Entity<FilePanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let has_folder = items.iter().any(|item| item.kind == Kind::Folder);
    let title = match items {
        [] => return,
        [one] if has_folder => format!("Delete {} and everything in it?", shown(&one.name)),
        [one] => format!("Delete {}?", shown(&one.name)),
        many if has_folder => format!("Delete {} items and everything in them?", many.len()),
        many => format!("Delete {} items?", many.len()),
    };
    let is_link = items.iter().all(|item| item.kind == Kind::Link);
    let counting = files.count(paths.clone());
    let counted = Rc::new(RefCell::new(Counted(None)));
    let counting = has_folder.then(|| {
        let counted = Rc::downgrade(&counted);
        window.spawn(cx, async move |cx| {
            let inside = counting.await;
            if let Some(counted) = counted.upgrade() {
                *counted.borrow_mut() = Counted(Some(inside));
                let _ = cx.update(|window, _| window.refresh());
            }
        })
    });
    let (safe, danger) = (cx.focus_handle(), cx.focus_handle());
    let focus = safe.clone();
    let panel = panel.clone();
    let paths = Rc::new(paths);
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        // It ends with this question.
        let _ = &counting;
        let go = {
            let (panel, paths) = (panel.clone(), paths.clone());
            move |window: &mut Window, cx: &mut App| {
                panel.update(cx, |panel, cx| {
                    panel.delete(paths.to_vec(), window, cx);
                    panel.focus_handle(cx).focus(window, cx);
                });
            }
        };
        let stay = {
            let panel = panel.clone();
            move |window: &mut Window, cx: &mut App| panel.focus_handle(cx).focus(window, cx)
        };
        let (click, click_no, enter_no) = (go, stay.clone(), stay.clone());
        let said = if is_link {
            "Only the link goes. What it leads to stays."
        } else {
            "The server keeps no copy: this cannot be undone."
        };
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(title.clone())
            .child(
                v_flex()
                    .id("delete these")
                    .test_support()
                    .gap_2()
                    .children(has_folder.then(|| line(counted.borrow().text())))
                    .child(div().text_color(cx.theme().muted_foreground).child(said)),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("yes delete")
                            .danger()
                            .track_focus(&danger)
                            .label("Delete")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                click(window, cx);
                            }),
                    )
                    .child(
                        Button::new("keep")
                            .track_focus(&safe)
                            .label("Cancel")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                click_no(window, cx);
                            }),
                    ),
            )
            .on_ok(move |_, window, cx| {
                // A button that has the keys takes Enter for itself.
                enter_no(window, cx);
                true
            })
            .on_cancel(move |_, window, cx| {
                stay(window, cx);
                true
            })
    });
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

fn line(text: SharedString) -> impl IntoElement {
    div().id(text.clone()).test_support().child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_much_is_inside() {
        let said = |files, is_all| {
            let inside = Inside {
                files,
                folders: 1,
                bytes: 2048,
                is_all,
            };
            Counted(Some(Ok(inside))).text().to_string()
        };
        assert_eq!(said(0, true), "No files inside");
        assert_eq!(said(1, true), "1 file, 2.0 KB");
        assert_eq!(said(99_999, false), "more than 99999 files, 2.0 KB");
        assert_eq!(Counted(None).text(), "Counting…");
    }
}
