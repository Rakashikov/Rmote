//! The small questions around the list of servers.

use gpui_kit::{
    App, AppContext as _, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    TestSupportExt as _, Window,
    component::{
        WindowExt as _,
        input::{Input, InputState},
    },
    div,
};
use rmote_core::{Change, Host};

use crate::{theme, workspace::Workspace};

/// The password goes, too, so it is asked for once more.
pub fn delete(host: &Host, workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let (id, address) = (host.id, host.address.clone());
    let title = format!("Delete {}?", host.name);
    let workspace = workspace.clone();
    // The menu gives the keys back to where they were. Enter and Escape belong here now.
    let main = cx.focus_handle();
    let focus = main.clone();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (yes, no, address) = (workspace.clone(), workspace.clone(), address.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(title.clone())
            .ok_text("Delete")
            .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
            .cancel_text("Cancel")
            .child(
                div()
                    .track_focus(&main)
                    .child("RMote forgets its password, too. Nothing changes on the server."),
            )
            .on_ok(move |_, window, cx| {
                yes.update(cx, |workspace, cx| {
                    workspace.library().clone().update(cx, |library, cx| {
                        library.change(Change::Remove(id), cx);
                        library.forget(&address, cx);
                    });
                    workspace.focus_active(window, cx);
                });
                true
            })
            .on_cancel(move |_, window, cx| {
                no.update(cx, |workspace, cx| workspace.focus_active(window, cx));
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
