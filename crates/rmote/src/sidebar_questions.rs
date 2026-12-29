//! The small questions around the list of servers.

use gpui_kit::{
    App, AppContext as _, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogFooter,
        input::{Input, InputState},
        v_flex,
    },
    div,
};
use rmote_core::{Change, Host, What};

use crate::{controls, file_panel::minute, library::Library, popup, theme, workspace::Workspace};

/// The password goes, too, so it is asked for once more.
pub fn delete(
    host: &Host,
    library: &Entity<Library>,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let (id, address, name) = (host.id, host.address.clone(), host.name.clone());
    let title = format!("Delete {name} from the list?");
    let hosts = library.read(cx).hosts();
    let color = theme::folder(hosts.color(host));
    let mut recent = hosts.recent().iter();
    let visit = recent.find(|one| one.host == Some(id)).map(|one| one.at);
    let is_wsl = matches!(host.what, What::Wsl(_));
    let place = if is_wsl {
        "Linux on this computer".to_owned()
    } else {
        address.to_string()
    };
    let place = match &host.folder {
        Some(folder) => format!("{place}, in {folder}"),
        None => place,
    };
    let place = match visit {
        Some(at) => format!("{place}. Last visit {}", minute(at)),
        None => place,
    };
    let icon = controls::kind_icon(&host.what).unwrap_or(IconName::Server);
    let goes: Vec<SharedString> = if is_wsl {
        vec!["Its place in the list".into()]
    } else {
        vec![
            "Its place in the list".into(),
            "Its password, if no other server uses it".into(),
        ]
    };
    let stays: [SharedString; 2] = if is_wsl {
        [
            "The system and its files".into(),
            "Tabs that are open".into(),
        ]
    } else {
        [
            "The server and its files".into(),
            "What you downloaded".into(),
        ]
    };
    let workspace = workspace.clone();
    // The menu gives the keys back to where they were. Enter and Escape belong here now.
    let main = cx.focus_handle();
    let focus = main.clone();
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (yes, [no, enter, escape]) = (
            workspace.clone(),
            [(); 3].map(|()| {
                let workspace = workspace.clone();
                move |window: &mut Window, cx: &mut App| {
                    workspace.update(cx, |workspace, cx| workspace.focus_active(window, cx));
                }
            }),
        );
        let address = address.clone();
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(title.clone())
            .child(
                v_flex()
                    .id("delete server")
                    .test_support()
                    .gap_4()
                    .child(controls::subject(
                        icon.clone(),
                        color,
                        name.clone().into(),
                        place.clone().into(),
                        cx,
                    ))
                    .child(popup::fate(&goes, &stays, cx)),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        controls::action("keep server")
                            .track_focus(&main)
                            .label("Cancel")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                no(window, cx);
                            }),
                    )
                    .child(
                        Button::new("yes delete server")
                            .danger()
                            .label("Delete")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                yes.update(cx, |workspace, cx| {
                                    workspace.library().clone().update(cx, |library, cx| {
                                        library.change(Change::Remove(id), cx);
                                        library.forget(&address, cx);
                                    });
                                    workspace.focus_active(window, cx);
                                });
                            }),
                    ),
            )
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                true
            })
            .on_cancel(move |_, window, cx| {
                escape(window, cx);
                true
            })
    });
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

pub fn rename_folder(
    name: SharedString,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let field = cx.new(|cx| InputState::new(window, cx).default_value(name.clone()));
    let (first, workspace) = (field.clone(), workspace.clone());
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (yes, no) = (workspace.clone(), workspace.clone());
        let (field, before) = (field.clone(), name.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title("Rename folder")
            .ok_text("Rename")
            .cancel_text("Cancel")
            .child(
                div()
                    .id("folder name")
                    .test_support()
                    .child(Input::new(&field)),
            )
            .on_ok(move |_, window, cx| {
                let now = field.read(cx).value().trim().to_owned();
                if now.is_empty() {
                    return false;
                }
                yes.update(cx, |workspace, cx| {
                    let change = Change::RenameFolder(before.to_string(), now);
                    let library = workspace.library().clone();
                    library.update(cx, |library, cx| library.change(change, cx));
                    workspace.focus_active(window, cx);
                });
                true
            })
            .on_cancel(move |_, window, cx| {
                no.update(cx, |workspace, cx| workspace.focus_active(window, cx));
                true
            })
    });
    first.update(cx, |field, cx| {
        field.focus(window, cx);
        field.select_all(window, cx);
    });
}
