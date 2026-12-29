//! Who signs in: whoever is typed each time, a name, or a credential.

use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Credential, Entry, Secret, VaultError, With};

use super::{Field, SessionForm};
use crate::{controls, theme, unlock};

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
                    this.names_user = true;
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
        let set = |this: &mut Self, is_on: bool| {
            this.names_user = is_on;
            if !is_on {
                this.fresh = None;
            }
        };
        let tick = Self::tick("specify user", "Specify username", self.names_user, set, cx);
        let is_named = self.names_user && self.fresh.is_none();
        v_flex()
            .gap_2()
            .child(tick)
            .when(!self.names_user, |who| {
                who.child(Self::faint(
                    "RMote asks who signs in, and offers the names that it knows here.",
                    cx,
                ))
            })
            .when(is_named, |who| who.child(self.render_name(cx)))
            .children(
                self.fresh
                    .as_ref()
                    .map(|fresh| self.render_fresh(fresh, cx)),
            )
    }

    fn render_name(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workspace = self.workspace.upgrade();
        let keeper = workspace.map(|workspace| workspace.read(cx).keeper().clone());
        let rules = keeper.map(|keeper| keeper.read(cx).rules().clone());
        let all: Vec<_> = rules
            .iter()
            .flat_map(|rules| rules.credentials())
            .map(|one| (one.id, one.name.clone(), one.user.clone()))
            .collect();
        let chosen = self.credential.map(|id| {
            all.iter().find(|(one, ..)| *one == id).map_or_else(
                || "A credential that is gone".to_owned(),
                |(_, name, user)| format!("{name} ({user})"),
            )
        });
        let form = cx.entity();
        let menu = controls::icon("credentials")
            .icon(IconName::ChevronDown)
            .tooltip("Credentials")
            .dropdown_menu(move |menu, _, _| {
                let one = |id: Option<u64>, label: String| {
                    let form = form.clone();
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        form.update(cx, |form, cx| {
                            form.credential = id;
                            form.wrong = None;
                            cx.notify();
                        });
                    })
                };
                let menu = all.iter().fold(menu, |menu, (id, name, user)| {
                    menu.item(one(Some(*id), format!("{name} ({user})")))
                });
                let menu = if all.is_empty() {
                    menu
                } else {
                    menu.separator()
                };
                let form = form.clone();
                menu.item(one(None, "Only a name".to_owned())).item(
                    PopupMenuItem::new("New credential…").on_click(move |_, window, cx| {
                        form.update(cx, |form, cx| form.begin_fresh(window, cx));
                    }),
                )
            });
        let input = match chosen {
            Some(chosen) => div()
                .id("credential")
                .test_support()
                .h(theme::CONTROL_HEIGHT)
                .flex()
                .items_center()
                .child(SharedString::from(chosen))
                .into_any_element(),
            None => Input::new(&self.fields.user).into_any_element(),
        };
        let label = if self.credential.is_some() {
            "Credential"
        } else {
            "User"
        };
        h_flex()
            .items_end()
            .gap_2()
            .child(self.field("user", label, Some(Field::User), input, cx))
            .child(menu)
            .child(
                Button::new("manage passwords")
                    .label("Passwords…")
                    .on_click(cx.listener(|this, _, window, cx| {
                        let _ = this.workspace.update(cx, |workspace, cx| {
                            workspace.show_passwords(window, cx);
                        });
                    })),
            )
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
