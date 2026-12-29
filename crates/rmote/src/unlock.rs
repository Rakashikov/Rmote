//! Asks for the master password, wherever something needs it.

use std::rc::Rc;

use gpui_kit::{
    App, AppContext as _, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        dialog::DialogButtonProps,
        input::{Input, InputState},
        notification::Notification,
        v_flex,
    },
    div,
};
use rmote_core::{Secret, Vault};

use crate::{keeper::Keeper, theme};

/// Whether it is unlocked now. `false` when the user does not want to.
type Then = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// `why` tells what it is needed for.
pub fn ask(
    why: impl Into<SharedString>,
    keeper: &Entity<Keeper>,
    then: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    show(why.into(), false, keeper, Rc::new(then), window, cx);
}

fn show(
    why: SharedString,
    is_again: bool,
    keeper: &Entity<Keeper>,
    then: Then,
    window: &mut Window,
    cx: &mut App,
) {
    let field = cx.new(|cx| InputState::new(window, cx).masked(true));
    let (input, keeper) = (field.clone(), keeper.clone());
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let colors = cx.theme();
        let (typed, keeper, why) = (field.clone(), keeper.clone(), why.clone());
        let (done, left) = (then.clone(), then.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title("Unlock your passwords")
            .ok_text("Unlock")
            .cancel_text("Not now")
            .child(
                v_flex()
                    .gap_3()
                    .text_sm()
                    .child(div().text_color(colors.muted_foreground).child(why.clone()))
                    .child(
                        div()
                            .id("master password")
                            .test_support()
                            .child(Input::new(&field).mask_toggle()),
                    )
                    .child(forgotten({
                        let (keeper, then) = (keeper.clone(), then.clone());
                        move |window, cx| {
                            let then = then.clone();
                            let then = move |is_open: bool, window: &mut Window, cx: &mut App| {
                                then(is_open, window, cx);
                            };
                            erase(&keeper, then, window, cx);
                        }
                    }))
                    .children(is_again.then(|| {
                        div()
                            .id("not right")
                            .test_support()
                            .text_color(colors.danger)
                            .child("That was not right. Try again.")
                    })),
            )
            .on_ok(move |_, window, cx| {
                let master = Secret::from(typed.read(cx).value().to_string());
                typed.update(cx, |field, cx| field.set_value("", window, cx));
                let trying = keeper.update(cx, |keeper, cx| {
                    keeper.work(move |vault| vault.unlock(&master), cx)
                });
                let (keeper, why, then) = (keeper.clone(), why.clone(), done.clone());
                window
                    .spawn(cx, async move |cx| {
                        let is_right = trying.await.unwrap_or(false);
                        let _ = cx.update(|window, cx| {
                            if is_right {
                                then(true, window, cx);
                            } else {
                                show(why, true, &keeper, then, window, cx);
                            }
                        });
                    })
                    .detach();
                true
            })
            .on_cancel(move |_, window, cx| {
                left(false, window, cx);
                true
            })
    });
    input.update(cx, |input, cx| input.focus(window, cx));
}

/// Closes the dialog that it is in.
pub fn forgotten(then: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    div().child(
        Button::new("forgotten")
            .link()
            .label("Forgot the master password?")
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                then(window, cx);
            }),
    )
}

/// Without the master password nothing can bring them back. The user can only begin anew.
pub fn erase(
    keeper: &Entity<Keeper>,
    then: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (keeper, then) = (keeper.clone(), Rc::new(then));
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (keeper, done, left) = (keeper.clone(), then.clone(), then.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title("Erase saved passwords?")
            .button_props(
                DialogButtonProps::default()
                    .ok_variant(ButtonVariant::Danger)
                    .ok_text("Erase saved passwords")
                    .cancel_text("Cancel"),
            )
            .child(div().id("erase question").test_support().text_sm().child(
                "RMote cannot restore a master password. Every saved password and passphrase will \
                 be gone, and so will the master password. Your servers and the names of your \
                 credentials stay.",
            ))
            .on_ok(move |_, window, cx| {
                let erasing = keeper.update(cx, |keeper, cx| keeper.work(Vault::erase, cx));
                let then = done.clone();
                window
                    .spawn(cx, async move |cx| {
                        let erased = erasing.await;
                        let _ = cx.update(|window, cx| {
                            if let Err(error) = &erased {
                                let why = format!("The passwords were not erased: {error}");
                                window.push_notification(Notification::warning(why), cx);
                            }
                            then(erased.is_ok(), window, cx);
                        });
                    })
                    .detach();
                true
            })
            .on_cancel(move |_, window, cx| {
                left(false, window, cx);
                true
            })
    });
}
