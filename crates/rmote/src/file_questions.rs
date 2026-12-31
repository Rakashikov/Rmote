//! What has to be asked about files: a name, and whether something shall go for good.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::{DialogFooter, DialogId},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    div, relative,
};
use rmote_core::{
    Clash, Clashing, Direction, FileError, Files, Inside, Item, Kind, RemotePath, Side, State,
    Transfer, shown,
};

use crate::{
    connection::Connection,
    controls,
    file_kind::FileKind,
    file_panel::{FilePanel, bytes, minute},
    popup, theme,
    transfer_list::{percent, said},
    workspace::AtStake,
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
    then: impl Fn(&mut FilePanel, String, &mut Window, &mut Context<FilePanel>) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    ask([title, ok, before], wrong, panel, then, window, cx);
}

/// Where the files that are picked shall go.
pub fn folder(
    before: &str,
    panel: &Entity<FilePanel>,
    then: impl Fn(&mut FilePanel, String, &mut Window, &mut Context<FilePanel>) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let wrong = |folder: &str| folder.trim().is_empty().then_some("It needs a folder.");
    let title = "Move to this folder of the server";
    ask([title, "Move", before], wrong, panel, then, window, cx);
}

fn ask(
    [title, ok, before]: [&str; 3],
    wrong: fn(&str) -> Option<&'static str>,
    panel: &Entity<FilePanel>,
    then: impl Fn(&mut FilePanel, String, &mut Window, &mut Context<FilePanel>) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (title, ok) = (
        SharedString::from(title.to_owned()),
        SharedString::from(ok.to_owned()),
    );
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
            .title(title.clone())
            .ok_text(ok.clone())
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
    let rows = items.iter().take(SHOWN).map(|item| {
        let name = SharedString::from(shown(&item.name));
        let (kind, size) = match item.kind {
            Kind::Folder => (FileKind::Folder, String::new()),
            Kind::Link => (FileKind::Other, "Link".to_owned()),
            Kind::File | Kind::Other => (FileKind::of(&name), bytes(item.size)),
        };
        (kind, name, SharedString::from(size))
    });
    let rows: Vec<_> = rows.collect();
    let more = items.len().saturating_sub(SHOWN);
    let more = (more > 0).then(|| SharedString::from(format!("and {more} more")));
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
                    .gap_3()
                    .child(
                        popup::card(cx)
                            .children(rows.iter().map(|(kind, name, size)| {
                                h_flex()
                                    .gap_2()
                                    .child(Icon::new(kind.icon()).text_color(kind.color(cx)))
                                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                                    .child(
                                        div()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(size.clone()),
                                    )
                            }))
                            .children(more.clone()),
                    )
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

/// Two files want one name. `then` gets nothing when the user wants to think about it.
pub fn clash(
    name: &str,
    clashing: Clashing,
    direction: Direction,
    panel: &Entity<FilePanel>,
    then: impl Fn(&mut FilePanel, Option<(Clash, bool)>, &mut Context<FilePanel>) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let title = format!("{name} is there already");
    let ((old, old_icon), (new, new_icon)) = {
        let server = |label| (label, IconName::Server);
        let here = |label| (label, IconName::Monitor);
        match direction {
            Direction::Up => (server("On the server now"), here("From this computer")),
            Direction::Down => (here("Here now"), server("From the server")),
        }
    };
    let kind = FileKind::of(name);
    let notes = compared(clashing);
    let sides = [
        (old, old_icon, clashing.old, notes[0].clone()),
        (new, new_icon, clashing.new, notes[1].clone()),
    ];
    let for_all = Rc::new(Cell::new(false));
    let main = cx.focus_handle();
    let focus = main.clone();
    let (panel, then) = (panel.clone(), Rc::new(then));
    let answer = move |clash: Option<Clash>, for_all: bool, window: &mut Window, cx: &mut App| {
        panel.update(cx, |panel, cx| {
            // The next question comes only to whoever has the keys here.
            panel.focus_handle(cx).focus(window, cx);
            then(panel, clash.map(|clash| (clash, for_all)), cx);
        });
    };
    let id = window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (enter, escape) = (answer.clone(), answer.clone());
        let (ticked, all) = (for_all.clone(), for_all.clone());
        let button = |id: &'static str, icon, label, text: &'static str, clash: Clash| {
            let (answer, all) = (answer.clone(), for_all.clone());
            popup::choice(id, icon, label, text, cx).on_click(move |click, window, cx| {
                // The second half of a double click was for the question before.
                if click.click_count() > 1 {
                    return;
                }
                window.close_dialog(cx);
                answer(Some(clash), all.get(), window, cx);
            })
        };
        let colors = cx.theme();
        let sides = sides.iter().map(|(label, icon, side, note)| {
            let date = side.modified.map(|at| minute(u64::from(at)));
            popup::card(cx)
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(Icon::new(*icon).size(theme::SMALL_ICON))
                        .child(*label),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(Icon::new(kind.icon()).text_color(kind.color(cx)))
                        .child(div().font_semibold().child(bytes(side.size))),
                )
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(date.unwrap_or_else(|| "Its date is not known".to_owned())),
                )
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.link)
                        .child(note.clone()),
                )
        });
        let later = answer.clone();
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(title.clone())
            .child(
                v_flex()
                    .id("clash")
                    .test_support()
                    .gap_3()
                    .child(h_flex().items_stretch().gap_3().children(sides))
                    .child(
                        Checkbox::new("for all")
                            .label("The same for the rest")
                            .checked(for_all.get())
                            .on_click(move |is_on, window, _| {
                                ticked.set(*is_on);
                                window.refresh();
                            }),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                button(
                                    "clash both",
                                    IconName::CopyPlus,
                                    "Keep both",
                                    "The new one gets a number in its name",
                                    Clash::KeepBoth,
                                )
                                .track_focus(&main),
                            )
                            .child(button(
                                "clash replace",
                                IconName::Replace,
                                "Replace",
                                "The one that is there now is gone",
                                Clash::Replace,
                            ))
                            .child(button(
                                "clash skip",
                                IconName::X,
                                "Skip",
                                "Nothing changes",
                                Clash::Skip,
                            )),
                    ),
            )
            .footer(
                DialogFooter::new().child(controls::action("clash later").label("Later").on_click(
                    move |_, window, cx| {
                        window.close_dialog(cx);
                        later(None, false, window, cx);
                    },
                )),
            )
            .on_ok(move |_, window, cx| {
                enter(Some(Clash::KeepBoth), all.get(), window, cx);
                true
            })
            .on_cancel(move |_, window, cx| {
                escape(None, false, window, cx);
                true
            })
    });
    window.defer(cx, move |window, cx| focus.focus(window, cx));
    id
}

/// Which of the two is newer or larger, in words. The first is the one that is there.
fn compared(clashing: Clashing) -> [SharedString; 2] {
    let Clashing { old, new } = clashing;
    let words = |one: Side, other: Side| {
        let newer = one.modified.zip(other.modified).is_some_and(|(a, b)| a > b);
        match (newer, one.size > other.size) {
            (true, true) => "Newer and larger",
            (true, false) => "Newer",
            (false, true) => "Larger",
            (false, false) => "",
        }
    };
    if old.size == new.size && old.modified == new.modified {
        return ["Looks the same", "Looks the same"].map(SharedString::from);
    }
    [words(old, new), words(new, old)].map(SharedString::from)
}

/// What becomes of what would end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Now,
    WhenDone,
    Not,
}

/// So many files on their way are shown. The rest is a number.
const SHOWN: usize = 3;

/// Something goes to or from a server, and it would end now.
pub fn stop(
    connections: Vec<Entity<Connection>>,
    held: AtStake,
    then: impl Fn(Stop, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let then = Rc::new(then);
    let main = cx.focus_handle();
    let focus = main.clone();
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        // They go on behind the question.
        let transfers = connections
            .iter()
            .flat_map(|connection| connection.read(cx).transfers());
        let running: Vec<_> = transfers.filter(|one| !one.state.is_over()).collect();
        let count = running.len();
        let title = match count {
            0 if held.at_work > 0 => "The server is still at work".to_owned(),
            0 if held.unsent > 0 => "Your changes are not on the server yet".to_owned(),
            0 if held.open > 0 => "A file is still open on this computer".to_owned(),
            0 => "Close this tab?".to_owned(),
            1 => "A file is still on its way".to_owned(),
            count => format!("{count} files are still on their way"),
        };
        let button = |button: Button, stop: Stop| {
            let then = then.clone();
            button.on_click(move |_, window, cx| {
                window.close_dialog(cx);
                then(stop, window, cx);
            })
        };
        let colors = cx.theme();
        let cards = running.iter().take(SHOWN).map(|one| on_its_way(one, cx));
        let cards: Vec<_> = cards.collect();
        let more = count.saturating_sub(SHOWN);
        let more = (more > 0).then(|| format!("and {more} more"));
        let (enter, escape) = (then.clone(), then.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(title)
            .child(
                v_flex()
                    .id("still running")
                    .test_support()
                    .gap_2()
                    .children(cards)
                    .children(more)
                    .children((held.open > 0).then(|| {
                        let files = match held.open {
                            1 => "1 file is".to_owned(),
                            count => format!("{count} files are"),
                        };
                        let label = format!("{files} open in a program here");
                        div()
                            .id("still open")
                            .aria_label(label)
                            .test_support()
                            .text_color(colors.warning)
                            .child(format!(
                            "{files} open in a program here. What you save there from now on \
                             reaches the server no more, and the copy here is deleted."
                            ))
                    }))
                    .child(div().text_color(colors.muted_foreground).child(if held.at_work > 0 {
                        "What it copies, moves, packs or deletes may stay half done."
                    } else if count == 0 {
                        "The connection works. Programs that run in this tab end with it."
                    } else {
                        "If you stop now, half a file is not kept. Files that would be replaced \
                         stay as they are."
                    })),
            )
            .footer(
                DialogFooter::new()
                    .child(button(
                        Button::new("stop and close").danger().outline().label(if count == 0 {
                            "Close"
                        } else {
                            "Stop and close"
                        }),
                        Stop::Now,
                    ))
                    .children((count + held.at_work > 0).then(|| {
                        let when = Button::new("close when done").label("Close when done");
                        button(when, Stop::WhenDone)
                    }))
                    .child(button(
                        Button::new("keep running")
                            .primary()
                            .track_focus(&main)
                            .label(if count == 0 { "Keep it open" } else { "Keep going" }),
                        Stop::Not,
                    )),
            )
            .on_ok(move |_, window, cx| {
                enter(Stop::Not, window, cx);
                true
            })
            .on_cancel(move |_, window, cx| {
                escape(Stop::Not, window, cx);
                true
            })
    });
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

fn on_its_way(one: &Transfer, cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let kind = FileKind::of(&one.name);
    let (done, total) = match one.state {
        State::Runs { done, total, .. } => (done, total),
        _ => (0, 0),
    };
    let part = percent(done, total);
    #[allow(clippy::cast_precision_loss, reason = "it is at most 100")]
    let width = relative(part as f32 / 100.);
    let amount = (total > 0).then(|| format!("{} of {}, ", bytes(done), bytes(total)));
    popup::card(cx)
        .id(SharedString::from(format!("on its way {}", one.name)))
        .test_support()
        .child(
            h_flex()
                .gap_2()
                .child(Icon::new(kind.icon()).text_color(kind.color(cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(one.name.clone()),
                ),
        )
        .child(
            div()
                .w_full()
                .h(theme::PROGRESS_HEIGHT)
                .rounded_full()
                .bg(colors.secondary_active)
                .child(div().h_full().rounded_full().w(width).bg(colors.primary)),
        )
        .child(
            div()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .child(format!(
                    "{}{}",
                    amount.unwrap_or_default(),
                    said(&one.state)
                )),
        )
}

fn line(text: SharedString) -> impl IntoElement {
    div().id(text.clone()).test_support().child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_files_are_compared() {
        let side = |size, modified| Side {
            size,
            modified: Some(modified),
        };
        let said = |old, new| compared(Clashing { old, new }).map(|it| it.to_string());
        assert_eq!(said(side(6, 9), side(4, 2)), ["Newer and larger", ""]);
        assert_eq!(said(side(6, 9), side(40, 2)), ["Newer", "Larger"]);
        assert_eq!(said(side(6, 9), side(6, 9)), ["Looks the same"; 2]);
    }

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
