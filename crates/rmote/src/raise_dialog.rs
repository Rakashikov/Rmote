//! Becoming root on a server: asks for the password of `sudo`, and says why nothing came of it.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Task,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Address, FileError, Raised, Secret, Unraised};

use crate::{connection::Connection, controls, popup, theme, workspace::Workspace};

/// Does as root what the user wants. Only this says whether the password was right.
pub(crate) type Attempt = Rc<dyn Fn(Raised, &mut App) -> Task<Result<(), Unraised>>>;

/// In the words of the user, and what can be done.
fn told(why: &Unraised, connection: &Connection) -> (SharedString, SharedString) {
    let (user, name) = (connection.user_name(), connection.name());
    let (title, text) = match why {
        Unraised::WrongPassword => (
            "Wrong password",
            "sudo did not take it. RMote will not send it again by itself".to_owned(),
        ),
        Unraised::NeedsPassword => (
            "It needs a password",
            format!("sudo on {name} asks for the password of {user}"),
        ),
        Unraised::NotAllowed => (
            "You may not use sudo here",
            format!("{user} is not in the list of sudo on {name}"),
        ),
        Unraised::NeedsTerminal => (
            "sudo works only in a terminal here",
            format!("The administrator of {name} has set `requiretty`"),
        ),
        Unraised::NoSudo => (
            "There is no sudo here",
            format!("{name} does not know this command"),
        ),
        Unraised::NoFiles => (
            "Nobody gives files to root here",
            format!("{name} has no program sftp-server"),
        ),
        Unraised::Files(FileError::Lost) => {
            ("Connection lost", "Try it again when it is back".to_owned())
        }
        Unraised::Files(error) => ("That did not work", error.to_string()),
    };
    (title.into(), text.into())
}

/// Nobody knows whether `sudo` has taken the password, so it must not count as the right one.
pub(crate) fn unproven(raised: &Raised) -> Option<Unraised> {
    let why = "The server did not answer. Try it again when it does".to_owned();
    (!raised.has_worked()).then_some(Unraised::Files(FileError::Io(why)))
}

/// Without a question if it is known how. Otherwise, or when that fails, the user is asked.
pub(crate) fn raise(
    connection: &Entity<Connection>,
    why: &'static str,
    attempt: Attempt,
    window: &mut Window,
    cx: &mut App,
) {
    // Impatient clicks would send the password twice, and open two dialogs.
    let Some(raising) = connection.update(cx, |it, cx| {
        cx.notify();
        it.begins_raising()
    }) else {
        return;
    };
    let known = connection.read(cx).known_root();
    let looking = connection.read(cx).root_secrets();
    let looking = cx.background_executor().spawn(async move { looking() });
    let connection = connection.clone();
    window
        .spawn(cx, async move |cx| {
            let [saved, signs_in] = looking.await;
            let mut raising = Some(raising);
            let mut refusal = None;
            let saved = saved.filter(|_| known.is_none());
            if let Some(saved) = &saved
                && connection.read_with(cx, |it, _| it.has_refused(saved))
            {
                refusal = Some(Unraised::WrongPassword);
            }
            let tried = saved.filter(|_| refusal.is_none());
            let known = known.or_else(|| tried.clone().map(|one| Raised::new(Some(one))));
            if let Some(known) = known {
                let Ok(trying) = cx.update(|_, cx| attempt(known, cx)) else {
                    return;
                };
                let tried_so = trying.await;
                drop(raising.take());
                connection.update(cx, |it, cx| {
                    if let (Err(Unraised::WrongPassword), Some(tried)) = (&tried_so, tried) {
                        it.root_refused(tried);
                    }
                    cx.notify();
                });
                match tried_so {
                    Ok(()) => return,
                    Err(why) => refusal = Some(why),
                }
            }
            drop(raising.take());
            connection.update(cx, |_, cx| cx.notify());
            let _ = cx.update(|window, cx| {
                let view = cx.new(|cx| {
                    RaiseView::new(connection, why, attempt, signs_in, refusal, window, cx)
                });
                let field = view.read(cx).field.clone();
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog
                        .title("Work as root?")
                        .w(theme::QUESTION_WIDTH)
                        // The field answers Enter. It closes when the rights are there.
                        .on_ok(|_, _, _| false)
                        .child(view.clone())
                });
                field.update(cx, |field, cx| field.focus(window, cx));
            });
        })
        .detach();
}

struct RaiseView {
    connection: Entity<Connection>,
    why: &'static str,
    attempt: Attempt,
    field: Entity<InputState>,
    /// The password that signs in. An empty field stands for it.
    signs_in: Option<Secret>,
    refusal: Option<Unraised>,
    /// `None` when nothing may be saved.
    saves: Option<bool>,
    trying: Option<Task<()>>,
    _subscription: Subscription,
}

impl RaiseView {
    fn new(
        connection: Entity<Connection>,
        why: &'static str,
        attempt: Attempt,
        signs_in: Option<Secret>,
        refusal: Option<Unraised>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hint = if signs_in.is_some() {
            "Empty: the one you sign in with"
        } else {
            "Usually the one you sign in with"
        };
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(true));
        let may_save = connection.read(cx).may_save();
        let may_save = cx.background_executor().spawn(async move { may_save() });
        cx.spawn(async move |this, cx| {
            let may_save = may_save.await;
            let _ = this.update(cx, |this, cx| {
                this.saves = may_save.then_some(true);
                cx.notify();
            });
        })
        .detach();
        Self {
            connection,
            why,
            attempt,
            _subscription: cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.go(window, cx);
                }
            }),
            field,
            signs_in,
            refusal,
            saves: None,
            trying: None,
        }
    }

    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.trying.is_some() {
            return;
        }
        let typed = self.field.read(cx).value().to_string();
        let secret = if typed.is_empty() {
            self.signs_in.clone()
        } else {
            Some(Secret::from(typed))
        };
        let trying = (self.attempt)(Raised::new(secret.clone()), cx);
        self.refusal = None;
        self.trying = Some(cx.spawn_in(window, async move |this, cx| {
            let done = trying.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.trying = None;
                this.field
                    .update(cx, |field, cx| field.set_value("", window, cx));
                match done {
                    Ok(()) => {
                        if let Some(secret) = secret.filter(|_| this.saves == Some(true)) {
                            let save = this.connection.read(cx).save_root(secret);
                            cx.background_executor()
                                .spawn(async move { save() })
                                .detach();
                        }
                        window.close_dialog(cx);
                    }
                    Err(why) => {
                        // It would only be wrong once more.
                        if why == Unraised::WrongPassword {
                            this.signs_in = None;
                        }
                        this.refusal = Some(why);
                        this.field.focus_handle(cx).focus(window, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_refusal(&self, cx: &App) -> Option<AnyElement> {
        let (title, text) = told(self.refusal.as_ref()?, self.connection.read(cx));
        let colors = cx.theme();
        let card = popup::card(cx)
            .id("root refused")
            .test_support()
            .border_color(colors.danger.opacity(0.4))
            .child(div().text_color(colors.danger).child(title))
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(text),
            );
        Some(card.into_any_element())
    }
}

impl Render for RaiseView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let connection = self.connection.read(cx);
        let who = format!("It lets you in as {}", connection.user_name());
        let is_busy = self.trying.is_some();
        v_flex()
            .id("raise")
            .test_support()
            .gap_3()
            .text_sm()
            .child(controls::subject(
                IconName::Shield,
                colors.warning,
                connection.name(),
                who.into(),
                cx,
            ))
            .child(self.why)
            .children(self.render_refusal(cx))
            .child(
                v_flex().gap_1().child("Password for sudo").child(
                    div()
                        .id("sudo password")
                        .test_support()
                        .child(Input::new(&self.field).mask_toggle().disabled(is_busy)),
                ),
            )
            .children(self.saves.map(|saves| {
                Checkbox::new("save sudo password")
                    .label("Save it with the other passwords")
                    .checked(saves)
                    .on_click(cx.listener(|this, is_on: &bool, _, cx| {
                        this.saves = Some(*is_on);
                        cx.notify();
                    }))
            }))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("leave rights")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("become root")
                            .primary()
                            .icon(IconName::Shield)
                            .label(if is_busy {
                                "Asking sudo…"
                            } else {
                                "Raise rights"
                            })
                            .loading(is_busy)
                            .disabled(is_busy)
                            .on_click(cx.listener(|this, _, window, cx| this.go(window, cx))),
                    ),
            )
    }
}

struct OverSsh {
    connection: Entity<Connection>,
    workspace: Entity<Workspace>,
    user: Entity<InputState>,
    port: Entity<InputState>,
    is_wrong: bool,
}

/// FTP knows no `sudo`, but the same machine mostly speaks SSH as well.
pub(crate) fn over_ssh(
    connection: &Entity<Connection>,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let name = connection.read(cx).user_name();
    let view = cx.new(|cx| OverSsh {
        connection: connection.clone(),
        workspace: workspace.clone(),
        user: cx.new(|cx| InputState::new(window, cx).default_value(name)),
        port: cx.new(|cx| InputState::new(window, cx).default_value("22")),
        is_wrong: false,
    });
    let first = view.read(cx).user.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let entered = view.clone();
        dialog
            .title("Work as root?")
            .w(theme::QUESTION_WIDTH)
            .on_ok(move |_, window, cx| {
                entered.update(cx, |this, cx| this.go(window, cx));
                false
            })
            .child(view.clone())
    });
    first.update(cx, |field, cx| field.focus(window, cx));
}

impl OverSsh {
    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.user.read(cx).value().trim().to_owned();
        let port = self.port.read(cx).value().trim().parse::<u16>().ok();
        let Some(port) = port.filter(|port| *port > 0 && !user.is_empty()) else {
            self.is_wrong = true;
            cx.notify();
            return;
        };
        let connection = self.connection.read(cx);
        let name = connection.name();
        let address = Address {
            user: Some(user),
            port,
            ..connection.address().clone()
        };
        window.close_dialog(cx);
        self.workspace.update(cx, |workspace, cx| {
            workspace.open_as_root(&name, address, window, cx);
        });
    }
}

impl Render for OverSsh {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let field = |id: &'static str, label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(label)
                .child(div().id(id).test_support().child(Input::new(input)))
        };
        v_flex()
            .id("root over ssh")
            .test_support()
            .gap_3()
            .text_sm()
            .child(controls::subject(
                IconName::Shield,
                colors.warning,
                self.connection.read(cx).name(),
                "It is an FTP server, and FTP knows no sudo".into(),
                cx,
            ))
            .child(
                "RMote signs in to the same server over SSH, in a tab of its own, and opens the \
                 files there through sudo.",
            )
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(field("ssh user", "SSH user", &self.user).flex_1())
                    .child(field("ssh port", "Port", &self.port).w(theme::PORT_FIELD)),
            )
            .when(self.is_wrong, |form| {
                form.child(
                    div()
                        .id("wrong ssh")
                        .test_support()
                        .text_color(colors.danger)
                        .child("It needs a user, and a port from 1 to 65535."),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("leave rights")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("connect as root")
                            .primary()
                            .icon(IconName::Shield)
                            .label("Connect over SSH")
                            .on_click(cx.listener(|this, _, window, cx| this.go(window, cx))),
                    ),
            )
    }
}
