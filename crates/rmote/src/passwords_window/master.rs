//! Sets, changes and takes away the master password.

use std::{rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, WindowExt as _,
        input::{Input, InputState},
        v_flex,
    },
    div,
};
use rmote_core::Secret;

use super::{Act, PasswordsWindow, Then};
use crate::{theme, unlock};

struct Form {
    why: SharedString,
    new: Entity<InputState>,
    again: Entity<InputState>,
    wrong: Option<&'static str>,
}

impl Form {
    fn read(&mut self, cx: &mut Context<Self>) -> Option<Secret> {
        let new = self.new.read(cx).value().to_string();
        let again = self.again.read(cx).value();
        self.wrong = if new.is_empty() {
            Some("Enter a password")
        } else if *new != *again {
            Some("The two are not the same")
        } else {
            None
        };
        cx.notify();
        self.wrong.is_none().then(|| new.into())
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let field = |id: &'static str, label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(div().text_color(colors.muted_foreground).child(label))
                .child(
                    div()
                        .id(id)
                        .test_support()
                        .child(Input::new(input).mask_toggle()),
                )
        };
        v_flex()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .text_color(colors.muted_foreground)
                    .child(self.why.clone()),
            )
            .child(field("new master", "Master password", &self.new))
            .child(field("master again", "Once more", &self.again))
            .children(self.wrong.map(|wrong| {
                div()
                    .id("wrong master")
                    .test_support()
                    .text_color(colors.danger)
                    .child(wrong)
            }))
            .child(
                div()
                    .text_color(colors.muted_foreground)
                    .child("RMote cannot restore it. Without it the saved passwords can be used, but never shown."),
            )
    }
}

/// `then` goes on when there is one. `had_one`: the user has said the old one.
pub(super) fn ask(
    had_one: bool,
    why: impl Into<SharedString>,
    then: Then,
    window: &mut Window,
    cx: &mut Context<PasswordsWindow>,
) {
    let mut field = || cx.new(|cx| InputState::new(window, cx).masked(true));
    let (new, again) = (field(), field());
    let first = new.clone();
    let form = cx.new(|_| Form {
        why: why.into(),
        new,
        again,
        wrong: None,
    });
    let view = cx.entity();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (form, view, then) = (form.clone(), view.clone(), then.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title("Set a master password")
            .ok_text("Set")
            .cancel_text("Cancel")
            .child(form.clone())
            .on_ok(move |_, window, cx| {
                let Some(master) = form.update(cx, Form::read) else {
                    return false;
                };
                let act: Act = Arc::new(move |vault| {
                    if vault.rules()?.is_mastered() != had_one {
                        let said = "another window has changed the master password meanwhile";
                        return Err(std::io::Error::other(said).into());
                    }
                    vault.set_master(Some(&master))
                });
                view.update(cx, |this, cx| {
                    this.run("Encrypting…", act, then.clone(), window, cx);
                });
                true
            })
    });
    first.update(cx, |field, cx| field.focus(window, cx));
}

impl PasswordsWindow {
    /// Whoever changes it has to know the old one.
    fn know_master(
        &self,
        why: &'static str,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity();
        let then = move |is_open: bool, window: &mut Window, cx: &mut App| {
            if is_open {
                view.update(cx, |this, cx| then(this, window, cx));
            }
        };
        unlock::ask(why, &self.keeper, then, window, cx);
    }

    pub(super) fn set_master(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let then: Then = Rc::new(|this, window, cx| {
            let had_one = this.rules(cx).is_mastered();
            let why = "RMote asks for it before it shows or exports passwords. Signing in to \
                       servers does not need it.";
            ask(had_one, why, Rc::new(|_, _, _| {}), window, cx);
        });
        // Another window may have set one.
        let look: Then = Rc::new(move |this, window, cx| {
            if this.rules(cx).is_mastered() {
                let why = "Enter the old master password first.";
                this.know_master(why, then.clone(), window, cx);
            } else {
                then(this, window, cx);
            }
        });
        self.run("Looking…", Arc::new(|_| Ok(())), look, window, cx);
    }

    pub(super) fn remove_master(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let then: Then = Rc::new(|this, window, cx| {
            let act: Act = Arc::new(|vault| vault.set_master(None));
            this.run("Decrypting…", act, Rc::new(|_, _, _| {}), window, cx);
        });
        let why = "Windows alone will guard your saved passwords then.";
        self.know_master(why, then, window, cx);
    }
}
