//! Who signs in: whoever is typed each time, a name, or a credential.

use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _,
    Window,
    assets::IconName,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        notification::Notification,
        v_flex,
    },
    prelude::FluentBuilder as _,
};
use rmote_core::{Credential, Entry, Secret, VaultError, With};

use super::{Choice, Field, Kind, SessionForm, Who};
use crate::{controls, popup, unlock};

/// A credential that is being made, without leaving the dialog.
pub(super) struct Fresh {
    name: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
}

impl SessionForm {
    fn begin_fresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |hint: &'static str, is_secret: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .masked(is_secret)
            })
        };
        let fresh = Fresh {
            name: field("Work", false),
            user: field("root", false),
            password: field("", true),
        };
        fresh.name.update(cx, |field, cx| field.focus(window, cx));
        self.fresh = Some(fresh);
        self.wrong = None;
        cx.notify();
    }

    fn add_fresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fresh) = &self.fresh else {
            return;
        };
        let (name, user) = (Self::text(&fresh.name, cx), Self::text(&fresh.user, cx));
        let secret = fresh.password.read(cx).value().to_string();
        if user.is_empty() || secret.is_empty() {
            let text = "Enter a user name and a password";
            self.fail((Field::Fresh, text.into()), cx);
            return;
        }
        let name = if name.is_empty() { user.clone() } else { name };
        let credential = Credential::new(name, user, With::Password);
        self.keep_fresh(credential, secret.into(), window, cx);
    }

    fn keep_fresh(
        &self,
        credential: Credential,
        secret: Secret,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let keeper = workspace.read(cx).keeper().clone();
        let (one, kept) = (credential.clone(), secret.clone());
        let keeping = keeper.update(cx, |keeper, cx| {
            keeper.work(
                move |vault| {
                    // The secret first: without it the credential would be of no use.
                    vault.put(&Entry::Credential(one.id), &kept)?;
                    vault.change(|list| list.put_credential(one))
                },
                cx,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let kept = keeping.await;
            let _ = this.update_in(cx, |this, window, cx| match kept {
                Ok(_) => {
                    this.credential = Some(credential.id);
                    this.who = Who::Credential;
                    this.fresh = None;
                    this.wrong = None;
                    this.fields
                        .host
                        .update(cx, |field, cx| field.focus(window, cx));
                    cx.notify();
                }
                Err(VaultError::Locked) => {
                    let form = cx.entity();
                    let then = move |is_open: bool, window: &mut Window, cx: &mut gpui_kit::App| {
                        if is_open {
                            form.update(cx, |form, cx| {
                                form.keep_fresh(credential.clone(), secret.clone(), window, cx);
                            });
                        }
                    };
                    let why = "Your passwords come from another computer. Enter their master password to save this credential.";
                    unlock::ask(why, &keeper, then, window, cx);
                }
                Err(error) => {
                    let why = format!("The credential was not saved: {error}");
                    window.push_notification(Notification::warning(why), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn render_who(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let set = |this: &mut Self, who: Who| {
            this.who = who;
            if who != Who::Credential {
                this.fresh = None;
            }
        };
        let whos = [
            (Who::Asked, "Ask me each time"),
            (Who::User, "This user"),
            (Who::Credential, "Saved credential"),
        ];
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(Self::faint("Who signs in", cx))
                    .child(Self::choose("who", whos, self.who, set, cx)),
            )
            .map(|part| match self.who {
                Who::Asked => part.child(Self::small(
                    "RMote asks for the name, and offers those that it knows here",
                    cx,
                )),
                Who::User => part.child(self.field(
                    "user",
                    "User name",
                    Some(Field::User),
                    Input::new(&self.fields.user),
                    cx,
                )),
                Who::Credential => part.child(match &self.fresh {
                    Some(fresh) => self.render_fresh(fresh, cx).into_any_element(),
                    None => self.render_credentials(cx).into_any_element(),
                }),
            })
            .when(self.kind == Kind::Ftp && self.who == Who::User, |part| {
                part.child(Self::small("anonymous signs in without a password", cx))
            })
            .when(
                self.who != Who::Credential && self.kind != Kind::Ftp,
                |part| part.child(self.render_proof(cx)),
            )
    }

    fn render_credentials(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workspace = self.workspace.upgrade();
        let mut all: Vec<_> = workspace
            .iter()
            .flat_map(|workspace| workspace.read(cx).rules(cx).credentials())
            // FTP knows no keys.
            .filter(|one| self.kind != Kind::Ftp || one.with == With::Password)
            .map(|one| {
                (
                    one.id,
                    one.name.clone(),
                    format!("Signs in as {}", one.user),
                )
            })
            .collect();
        if let Some(id) = self.credential
            && !all.iter().any(|(one, ..)| *one == id)
        {
            let hint = "It was deleted. Choose another one".to_owned();
            all.push((id, "A credential that is gone".to_owned(), hint));
        }
        let is_empty = all.is_empty();
        let cards = all.into_iter().map(|(id, name, hint)| {
            let label = SharedString::from(format!("credential {name}"));
            popup::choice(label, IconName::User, name, hint, cx)
                .when(self.credential == Some(id), |button| {
                    controls::lit(button, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.credential = Some(id);
                    this.wrong = None;
                    cx.notify();
                }))
                .into_any_element()
        });
        let wrong = self.wrong.as_ref();
        let wrong = wrong.filter(|(field, _)| *field == Field::User);
        v_flex()
            .gap_2()
            .when(is_empty, |part| {
                part.child(Self::small(
                    "There is none yet. One sign-in can serve many servers",
                    cx,
                ))
            })
            .when(!is_empty, |part| part.child(Self::cards(cards)))
            .children(wrong.map(|wrong| Self::complaint(wrong, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("new credential")
                            .icon(IconName::Plus)
                            .label("New credential")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.begin_fresh(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("manage passwords")
                            .ghost()
                            .label("Passwords…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let _ = this.workspace.update(cx, |workspace, cx| {
                                    workspace.show_passwords(window, cx);
                                });
                            })),
                    ),
            )
    }

    fn render_proof(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let said = match self.choice {
            Choice::Any => "Your keys first, then a password",
            Choice::Agent => "The keys that the agent of Windows already holds",
            Choice::Key => "RMote asks for its passphrase when there is one",
            Choice::Password => "The saved one, or RMote asks when it connects",
        };
        let choices = [
            (Choice::Any, "Whatever works"),
            (Choice::Key, "Key"),
            (Choice::Password, "Password"),
            (Choice::Agent, "Agent"),
        ];
        let set = |this: &mut Self, choice| this.choice = choice;
        let key = self.fields.key.clone();
        v_flex()
            .gap_1()
            .child(Self::faint("Proves it with", cx))
            .child(Self::choose("way", choices, self.choice, set, cx))
            .child(Self::small(said, cx))
            .when(self.choice == Choice::Key, |way| {
                way.child(
                    h_flex()
                        .items_end()
                        .gap_2()
                        .child(self.field(
                            "key file",
                            "Private key",
                            Some(Field::Key),
                            Input::new(&self.fields.key),
                            cx,
                        ))
                        .child(Button::new("browse").label("Browse…").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.browse(&key, "Choose a private key", window, cx);
                            },
                        ))),
                )
            })
    }

    fn render_fresh(&self, fresh: &Fresh, cx: &Context<Self>) -> impl IntoElement + use<> {
        let wrong = self.wrong.as_ref();
        let wrong = wrong.filter(|(field, _)| *field == Field::Fresh);
        v_flex()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .child(
                Self::row()
                    .child(self.field("fresh name", "Name", None, Input::new(&fresh.name), cx))
                    .child(self.field("fresh user", "User", None, Input::new(&fresh.user), cx)),
            )
            .child(self.field(
                "fresh password",
                "Password",
                None,
                Input::new(&fresh.password).mask_toggle(),
                cx,
            ))
            .children(wrong.map(|wrong| Self::complaint(wrong, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("add credential")
                            .primary()
                            .label("Add")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_fresh(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("no credential")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                (this.fresh, this.wrong) = (None, None);
                                cx.notify();
                            })),
                    ),
            )
    }
}
