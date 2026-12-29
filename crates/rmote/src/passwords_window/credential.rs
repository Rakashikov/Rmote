//! Makes and changes a credential: a name with a password or a key, for many servers.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use gpui_kit::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::Button,
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Change, Credential, Entry, Host, Secret, With};

use super::{Act, PasswordsWindow, Then};
use crate::{controls, library::Library, popup, theme};

struct Form {
    before: Option<Credential>,
    name: Entity<InputState>,
    user: Entity<InputState>,
    key: Entity<InputState>,
    secret: Entity<InputState>,
    has_key: bool,
    /// The servers there are, and whether they sign in with it.
    servers: Vec<(Host, bool)>,
    wrong: Option<&'static str>,
}

/// `None` makes a new one.
pub(super) fn open(
    before: Option<Credential>,
    library: Entity<Library>,
    window: &mut Window,
    cx: &mut Context<PasswordsWindow>,
) {
    let (name, user, key) = match &before {
        Some(one) => {
            let key = match &one.with {
                With::Key(file) => file.display().to_string(),
                With::Password => String::new(),
            };
            (one.name.clone(), one.user.clone(), key)
        }
        None => Default::default(),
    };
    let hint = if before.is_some() { "Not changed" } else { "" };
    let has_key = matches!(&before, Some(one) if one.with != With::Password);
    let mut field = |hint: &'static str, text: String| {
        cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(hint)
                .default_value(text)
        })
    };
    let name = field("Work", name);
    let user = field("root", user);
    let key = field(r"C:\Users\me\.ssh\id_ed25519", key);
    let secret = cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(true));
    let first = name.clone();
    let (title, done) = if before.is_some() {
        ("Edit credential", "Save")
    } else {
        ("New credential", "Create")
    };
    let id = before.as_ref().map(|one| one.id);
    let hosts = library.read(cx).hosts().hosts().iter();
    let servers = hosts
        .filter(|host| host.is_server())
        .map(|host| (host.clone(), id.is_some() && host.credential == id))
        .collect();
    let form = cx.new(|_| Form {
        before,
        name,
        user,
        key,
        secret,
        has_key,
        servers,
        wrong: None,
    });
    let view = cx.entity();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (form, view, library) = (form.clone(), view.clone(), library.clone());
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(title)
            .ok_text(done)
            .cancel_text("Cancel")
            .child(form.clone())
            .on_ok(move |_, window, cx| {
                let was_other = form.read(cx).changes_kind();
                let Some((one, secret)) = form.update(cx, Form::read) else {
                    return false;
                };
                let id = one.id;
                let chosen: Vec<_> = form.read(cx).servers.clone();
                let library = library.clone();
                let then: Then = Rc::new(move |_, _, cx| {
                    library.update(cx, |library, cx| point_at(id, &chosen, library, cx));
                });
                let act: Act = Arc::new(move |vault| {
                    match &secret {
                        Some(secret) => vault.put(&Entry::Credential(one.id), secret)?,
                        // A password is no passphrase of a key.
                        None if was_other => vault.forget(&Entry::Credential(one.id))?,
                        None => {}
                    }
                    vault
                        .change(|rules| rules.put_credential(one.clone()))
                        .map(drop)
                });
                view.update(cx, |this, cx| {
                    // What is in sight would be the old one.
                    this.hide(cx);
                    this.run("Saving…", act, then.clone(), window, cx);
                });
                true
            })
    });
    first.update(cx, |field, cx| field.focus(window, cx));
}

/// Says it to the servers whose answer has changed.
fn point_at(id: u64, chosen: &[(Host, bool)], library: &mut Library, cx: &mut Context<Library>) {
    for (host, is_on) in chosen {
        // As it is now: it may have been changed meanwhile.
        let Some(mut now) = library.hosts().host(host.id).cloned() else {
            continue;
        };
        let had_it = now.credential == Some(id);
        if had_it != *is_on {
            now.credential = is_on.then_some(id);
            library.change(Change::Put(now), cx);
        }
    }
}

impl Form {
    fn render_servers(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let servers = self.servers.iter().enumerate().map(|(ix, (host, is_on))| {
            Button::new(SharedString::from(format!("use for {}", host.name)))
                .outline()
                .when(*is_on, |button| controls::lit(button, cx))
                .label(host.name.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some((_, is_on)) = this.servers.get_mut(ix) {
                        *is_on = !*is_on;
                    }
                    cx.notify();
                }))
        });
        let servers: Vec<_> = servers.collect();
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("Use it for"),
            )
            .child(
                div()
                    .id("servers of the credential")
                    .max_h(theme::CHIPS_HEIGHT)
                    .overflow_y_scroll()
                    .child(h_flex().flex_wrap().gap_2().children(servers)),
            )
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(cx.theme().muted_foreground)
                    .child("More can be added later in the server itself"),
            )
    }

    fn changes_kind(&self) -> bool {
        let before = self.before.as_ref();
        before.is_some_and(|one| (one.with != With::Password) != self.has_key)
    }

    fn read(&mut self, cx: &mut Context<Self>) -> Option<(Credential, Option<Secret>)> {
        let text = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
        let (name, user, key) = (text(&self.name), text(&self.user), text(&self.key));
        let key = key.trim_matches('"');
        let secret = self.secret.read(cx).value().to_string();
        let secret = Some(secret).filter(|secret| !secret.is_empty());
        let had_password = matches!(&self.before, Some(one) if one.with == With::Password);
        self.wrong = if user.is_empty() {
            Some("Enter a user name")
        } else if self.has_key && key.is_empty() {
            Some("Choose the file of the key")
        } else if !self.has_key && secret.is_none() && !had_password {
            Some("Enter a password")
        } else {
            None
        };
        cx.notify();
        if self.wrong.is_some() {
            return None;
        }
        let with = if self.has_key {
            With::Key(PathBuf::from(key))
        } else {
            With::Password
        };
        let name = if name.is_empty() { user.clone() } else { name };
        let mut one = Credential::new(name, user, with);
        if let Some(before) = &self.before {
            one.id = before.id;
        }
        Some((one, secret.map(Secret::from)))
    }

    fn browse(&self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a private key".into()),
        });
        let field = self.key.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(path) = paths.first()
            {
                let path = path.display().to_string();
                let _ = cx.update(|window, cx| {
                    field.update(cx, |field, cx| field.set_value(path, window, cx));
                });
            }
        })
        .detach();
    }

    fn field(id: &'static str, label: &'static str, input: Input, cx: &Context<Self>) -> Div {
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_color(cx.theme().muted_foreground).child(label))
            .child(div().id(id).test_support().child(input))
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_key = self.has_key;
        let ways = [
            (
                "with password",
                IconName::Lock,
                "Password",
                "Typed once here",
                false,
            ),
            (
                "with key",
                IconName::FileKey,
                "Key",
                "A file on this computer",
                true,
            ),
        ];
        let ways = ways.map(|(id, icon, label, hint, is_key)| {
            let way = popup::choice(id, icon, label, hint, cx)
                .when(has_key == is_key, |button| controls::lit(button, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.has_key = is_key;
                    this.wrong = None;
                    cx.notify();
                }));
            div().flex_1().child(way)
        });
        v_flex()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("One sign-in for many servers. Change it here, and it changes for all"),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(Self::field(
                        "credential name",
                        "What do you call it?",
                        Input::new(&self.name),
                        cx,
                    ))
                    .child(Self::field(
                        "credential user",
                        "User name on the servers",
                        Input::new(&self.user),
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child("How does it sign in?"),
                    )
                    .child(h_flex().gap_2().children(ways)),
            )
            .when(has_key, |form| {
                form.child(
                    h_flex()
                        .items_end()
                        .gap_2()
                        .child(Self::field(
                            "credential key",
                            "Private key",
                            Input::new(&self.key),
                            cx,
                        ))
                        .child(
                            Button::new("browse key").label("Browse…").on_click(
                                cx.listener(|this, _, window, cx| this.browse(window, cx)),
                            ),
                        ),
                )
            })
            .child(Self::field(
                "credential secret",
                if has_key {
                    "Passphrase, if the key has one"
                } else {
                    "Password"
                },
                Input::new(&self.secret).mask_toggle(),
                cx,
            ))
            .when(!self.servers.is_empty(), |form| {
                form.child(self.render_servers(cx))
            })
            .children(self.wrong.map(|wrong| {
                div()
                    .id("wrong credential")
                    .test_support()
                    .text_color(cx.theme().danger)
                    .child(wrong)
            }))
    }
}

impl PasswordsWindow {
    pub(super) fn edit_credential(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entry = self.rows(cx).into_iter().nth(ix).map(|row| row.entry);
        if let Some(Entry::Credential(id)) = entry
            && let Some(one) = self.rules(cx).credential(id).cloned()
        {
            open(Some(one), self.library.clone(), window, cx);
        }
    }
}
