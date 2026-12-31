//! What has to be asked on the way to a server: is this the right key, and who are you?

use gpui_kit::{
    App, AppContext as _, ClickEvent, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        clipboard::Clipboard,
        dialog::{DialogFooter, DialogId},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{Answer, Encryption, Policy, Question, Secret, SeenCertificate};

use crate::{
    connection::Connection, controls, file_panel::minute, keeper::Keeper, popup, theme, unlock,
};

/// `back` gets the keys after the answer.
pub fn ask(
    connection: &Entity<Connection>,
    question: &Question,
    keeper: &Entity<Keeper>,
    back: FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let name = connection.read(cx);
    let name = name.asked_by().unwrap_or_else(|| name.name());
    let asked = Asked {
        connection: connection.clone(),
        back,
    };
    match question {
        Question::User { names, kept } => who(names, kept, &name, asked, window, cx),
        Question::Unlock { is_again } => {
            let form = Form {
                title: "Unlock your passwords".into(),
                about: None,
                text: format!(
                    "They come from another computer. RMote needs their master password once to read \
                     the one for {name}, or asks for the password of the server."
                )
                .into(),
                fields: vec![("password".into(), SharedString::default(), false)],
                complaint: complaint(*is_again, false),
                labels: ("Unlock", "Not now"),
                no: Answer::Secret(String::new().into()),
                keeper: Some(keeper.clone()),
            };
            form.open(asked, one_secret, window, cx)
        }
        Question::NewKey { kind, fingerprint } => {
            let label = format!("{kind} key");
            let fingerprint = fingerprint.clone();
            let main = cx.focus_handle();
            let focus = main.clone();
            let id = window.open_alert_dialog(cx, move |dialog, _, cx| {
                let [enter, escape, yes, no] = [(); 4].map(|()| asked.clone());
                dialog
                    .confirm()
                    .width(theme::QUESTION_WIDTH)
                    .title(format!("First connection to {name}"))
                    .child(body().child(
                        "RMote does not know this server yet. Compare its key with the one you \
                         got from whoever runs it.",
                    )
                    .child(key("fingerprint", &label, &fingerprint, cx))
                    .child(faint(
                        "RMote remembers the key and warns you if it ever changes.",
                        cx,
                    )))
                    .footer(
                        DialogFooter::new()
                            .child(
                                Button::new("cancel")
                                    .label("Cancel")
                                    .on_click(no.on_click(Answer::Cancel)),
                            )
                            .child(
                                Button::new("ok")
                                    .primary()
                                    .track_focus(&main)
                                    .label("Trust and connect")
                                    .on_click(yes.on_click(Answer::Trust)),
                            ),
                    )
                    .on_ok(move |_, window, cx| enter.answer(Answer::Trust, window, cx))
                    .on_cancel(move |_, window, cx| escape.answer(Answer::Cancel, window, cx))
            });
            // Otherwise the first button would have it, which copies.
            focus.focus(window, cx);
            id
        }
        Question::ChangedKey { before, now } => {
            let (before, now) = (before.join("\n"), now.clone());
            let main = cx.focus_handle();
            let focus = main.clone();
            let id = window.open_alert_dialog(cx, move |dialog, _, cx| {
                // Enter and Escape are the safe way. The other one needs a click on purpose.
                let [enter, escape, button, replace] = [(); 4].map(|()| asked.clone());
                dialog
                    .confirm()
                    .width(theme::QUESTION_WIDTH)
                    .title(format!("The key of {name} has changed"))
                    .child(body().child(
                        "Somebody may be between you and the server, or the server was installed \
                         again. RMote has not sent your password or key.",
                    )
                    .child(key("before", "Known until now", &before, cx))
                    .child(key("now", "Sent now", &now, cx))
                    .child(faint(
                        "Ask whoever runs the server whether the key is new before you replace it.",
                        cx,
                    )))
                    .footer(
                        DialogFooter::new()
                            .child(
                                Button::new("replace")
                                    .danger()
                                    .outline()
                                    .label("Replace key and connect")
                                    .on_click(replace.on_click(Answer::Trust)),
                            )
                            .child(
                                Button::new("refuse")
                                    .primary()
                                    .track_focus(&main)
                                    .label("Do not connect")
                                    .on_click(button.on_click(Answer::Cancel)),
                            ),
                    )
                    .on_ok(move |_, window, cx| enter.answer(Answer::Cancel, window, cx))
                    .on_cancel(move |_, window, cx| escape.answer(Answer::Cancel, window, cx))
            });
            focus.focus(window, cx);
            id
        }
        Question::Unencrypted { did_encrypt } => {
            let title = if *did_encrypt {
                format!("{name} does not encrypt any more")
            } else {
                format!("{name} cannot encrypt")
            };
            let doubt = Doubt {
                title,
                go: "Connect anyway",
                is_grave: *did_encrypt,
            };
            let said: [&'static str; 2] = if *did_encrypt {
                [
                    "It did before. Somebody between you and the server may have switched it off to \
                     read your password.",
                    "Ask whoever runs the server before you go on.",
                ]
            } else {
                [
                    "Anybody on the way could read your password and your files. In your own network \
                     that may be fine.",
                    "To stop this question, choose Encryption: None for this server.",
                ]
            };
            let connection = asked.clone();
            doubt.open(asked, window, cx, move |cx| {
                body()
                    .child(NOTHING_SENT)
                    .child(road_with(&connection, false, cx))
                    .child(said[0])
                    .child(faint(said[1], cx))
            })
        }
        Question::NewCertificate(seen) => {
            let seen = seen.clone();
            let main = cx.focus_handle();
            let focus = main.clone();
            let id = window.open_alert_dialog(cx, move |dialog, _, cx| {
                let [enter, escape, yes, no] = [(); 4].map(|()| asked.clone());
                dialog
                    .confirm()
                    .width(theme::QUESTION_WIDTH)
                    .title(format!("Is this really {name}?"))
                    .child(
                        body()
                            .child(format!("The server shows a certificate. {}.", seen.why))
                            .child(facts_of(&seen, cx))
                            .child(key("fingerprint", "SHA-256", &seen.fingerprint, cx))
                            .child(faint(
                                "Compare the fingerprint with the one you got from whoever runs \
                                 the server. RMote remembers it and warns you if it ever changes.",
                                cx,
                            )),
                    )
                    .footer(
                        DialogFooter::new()
                            .child(
                                Button::new("cancel")
                                    .label("Cancel")
                                    .on_click(no.on_click(Answer::Cancel)),
                            )
                            .child(
                                Button::new("ok")
                                    .primary()
                                    .track_focus(&main)
                                    .label("Trust and connect")
                                    .on_click(yes.on_click(Answer::Trust)),
                            ),
                    )
                    .on_ok(move |_, window, cx| enter.answer(Answer::Trust, window, cx))
                    .on_cancel(move |_, window, cx| escape.answer(Answer::Cancel, window, cx))
            });
            focus.focus(window, cx);
            id
        }
        Question::ChangedCertificate { before, now } => {
            let (before, now) = (before.clone(), now.clone());
            let doubt = Doubt {
                title: format!("The certificate of {name} has changed"),
                go: "Replace and connect",
                is_grave: true,
            };
            doubt.open(asked, window, cx, move |cx| {
                body()
                    .child(NOTHING_SENT)
                    .child(match &before {
                        Some(before) => {
                            key("before", "Known until now", before, cx).into_any_element()
                        }
                        None => div()
                            .id("trusted before")
                            .test_support()
                            .child(
                                "Until now Windows trusted its certificate, and now it does not.",
                            )
                            .into_any_element(),
                    })
                    .child(key("now", "Sent now", &now.fingerprint, cx))
                    .child(facts_of(&now, cx))
                    .child(faint(
                        "It may have been renewed, or somebody may be in between. Ask whoever runs \
                         the server before you replace it.",
                        cx,
                    ))
            })
        }
        Question::Password {
            user,
            is_again,
            was_kept,
            is_free,
            said,
        } => {
            let policy = keeper.read(cx).rules().policy;
            let form = Form {
                title: format!("Sign in to {name}").into(),
                about: Some(About {
                    user: user.clone().into(),
                    is_free: *is_free,
                    hint: (policy == Policy::Ask)
                        .then_some("If it is right, RMote offers to save it."),
                }),
                text: SharedString::default(),
                fields: vec![("password".into(), "Password".into(), false)],
                complaint: complaint(*is_again, *was_kept).map(|complaint| match said {
                    Some(said) => format!("{complaint} The server says: {said}").into(),
                    None => complaint,
                }),
                labels: SIGN_IN,
                no: Answer::Cancel,
                keeper: None,
            };
            form.open(asked, one_secret, window, cx)
        }
        Question::Passphrase {
            file,
            is_again,
            was_kept,
        } => {
            let form = Form {
                title: "Passphrase for your key".into(),
                about: None,
                text: format!(
                    "{}\nLeave it empty to go on without this key.",
                    file.display()
                )
                .into(),
                fields: vec![("password".into(), SharedString::default(), false)],
                complaint: complaint(*is_again, *was_kept),
                labels: SIGN_IN,
                no: Answer::Cancel,
                keeper: None,
            };
            form.open(asked, one_secret, window, cx)
        }
        Question::Server {
            name: about,
            text,
            prompts,
            is_again,
        } => {
            let said = [about, text].map(|part| part.trim());
            let said: Vec<_> = said.into_iter().filter(|part| !part.is_empty()).collect();
            let fields = prompts.iter().enumerate().map(|(ix, prompt)| {
                let id = format!("prompt {ix}").into();
                (id, prompt.text.trim().to_owned().into(), prompt.is_shown)
            });
            let form = Form {
                // Whoever writes the text, it is not RMote.
                title: format!("{name} asks").into(),
                about: None,
                text: said.join("\n").into(),
                fields: fields.collect(),
                complaint: complaint(*is_again, false),
                labels: SIGN_IN,
                no: Answer::Cancel,
                keeper: None,
            };
            form.open(asked, Answer::Secrets, window, cx)
        }
    }
}

const NOTHING_SENT: &str = "RMote has not sent your password.";

/// A question where the safe way is not to go on. That one has Enter and Escape, and the other one
/// needs a click on purpose.
struct Doubt {
    title: String,
    /// On the button that goes on.
    go: &'static str,
    is_grave: bool,
}

impl Doubt {
    fn open(
        self,
        asked: Asked,
        window: &mut Window,
        cx: &mut App,
        body: impl Fn(&App) -> Div + 'static,
    ) -> DialogId {
        let main = cx.focus_handle();
        let focus = main.clone();
        let Self {
            title,
            go,
            is_grave,
        } = self;
        let id = window.open_alert_dialog(cx, move |dialog, _, cx| {
            let [enter, escape, refuse, trust] = [(); 4].map(|()| asked.clone());
            dialog
                .confirm()
                .width(theme::QUESTION_WIDTH)
                .title(title.clone())
                .child(body(cx))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("go on")
                                .outline()
                                .when(is_grave, |button| button.danger().outline())
                                .label(go)
                                .on_click(trust.on_click(Answer::Trust)),
                        )
                        .child(
                            Button::new("refuse")
                                .primary()
                                .track_focus(&main)
                                .label("Do not connect")
                                .on_click(refuse.on_click(Answer::Cancel)),
                        ),
                )
                .on_ok(move |_, window, cx| enter.answer(Answer::Cancel, window, cx))
                .on_cancel(move |_, window, cx| escape.answer(Answer::Cancel, window, cx))
        });
        focus.focus(window, cx);
        id
    }
}

/// Whose certificate it is, and for how long.
fn facts_of(seen: &SeenCertificate, cx: &App) -> impl IntoElement + use<> {
    let name = |name: &str| {
        if name.is_empty() {
            "Nobody it could name".to_owned()
        } else {
            name.to_owned()
        }
    };
    let by = if seen.is_own {
        format!("{}, by itself", name(&seen.by))
    } else {
        name(&seen.by)
    };
    let until = seen.until.and_then(|until| u64::try_from(until).ok());
    let rows = [
        ("Issued to", Some(name(&seen.to))),
        ("Issued by", Some(by)),
        ("Valid until", until.map(minute)),
    ];
    let colors = cx.theme();
    v_flex()
        .id("certificate")
        .test_support()
        .gap_1()
        .children(rows.into_iter().filter_map(|(label, value)| {
            let value = value?;
            Some(
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .flex_none()
                            .w(theme::FACT_LABEL)
                            .text_color(colors.muted_foreground)
                            .child(label),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(value)),
            )
        }))
}

const SIGN_IN: (&str, &str) = ("Sign in", "Cancel");

fn one_secret(mut secrets: Vec<Secret>) -> Answer {
    Answer::Secret(secrets.pop().unwrap_or_else(|| String::new().into()))
}

/// The first of the names is filled in. The arrows go through all of them.
fn who(
    names: &[String],
    kept: &[String],
    server: &str,
    asked: Asked,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let field = cx.new(|cx| InputState::new(window, cx));
    let input = field.clone();
    let names: Vec<(SharedString, bool)> = names
        .iter()
        .map(|name| (name.clone().into(), kept.contains(name)))
        .collect();
    if let Some((name, _)) = names.first() {
        write(&field, name, window, cx);
    }
    let title = format!("Sign in to {server}");
    let id = window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (yes, no) = (asked.clone(), asked.clone());
        let (typed, walked, all) = (field.clone(), field.clone(), names.clone());
        let now = field.read(cx).value();
        let now = now.trim();
        let is_kept = names.iter().any(|(name, is_kept)| *is_kept && name == now);
        let others = names.iter().map(|(name, is_kept)| {
            let (field, written) = (field.clone(), name.clone());
            Button::new(SharedString::from(format!("name {name}")))
                .outline()
                .when(name == now, |button| controls::lit(button, cx))
                .when(*is_kept, |button| button.icon(IconName::KeyRound))
                .label(name.clone())
                .on_click(move |_, window, cx| write(&field, &written, window, cx))
        });
        let others: Vec<_> = others.collect();
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title(title.clone())
            .ok_text("Continue")
            .cancel_text("Cancel")
            .child(
                body()
                    .child(road(&asked, cx))
                    .child(
                        v_flex()
                            .id("user name")
                            .test_support()
                            .gap_1()
                            .child("Who are you there?")
                            .child(Input::new(&field).prefix(Icon::new(IconName::User)))
                            .capture_key_down(move |event, window, cx| {
                                let step = match &*event.keystroke.key {
                                    "down" => 1,
                                    "up" => all.len().saturating_sub(1),
                                    _ => return,
                                };
                                let now = walked.read(cx).value();
                                let ix = all.iter().position(|(name, _)| *name == now);
                                let next = ix.map_or(0, |ix| (ix + step) % all.len().max(1));
                                if let Some((name, _)) = all.get(next) {
                                    write(&walked, name, window, cx);
                                }
                                cx.stop_propagation();
                            }),
                    )
                    .when(others.len() > 1, |body| {
                        body.child(h_flex().flex_wrap().gap_2().children(others))
                    })
                    .children(is_kept.then(|| {
                        h_flex()
                            .id("password is kept")
                            .test_support()
                            .gap_2()
                            .text_color(cx.theme().muted_foreground)
                            .child(Icon::new(IconName::KeyRound))
                            .child("The password of this user is saved")
                    })),
            )
            .on_ok(move |_, window, cx| {
                let user = typed.read(cx).value().trim().to_owned();
                // Nobody signs in without a name.
                !user.is_empty() && yes.answer(Answer::User(user), window, cx)
            })
            .on_cancel(move |_, window, cx| no.answer(Answer::Cancel, window, cx))
    });
    input.update(cx, |input, cx| {
        input.focus(window, cx);
        input.select_all(window, cx);
    });
    id
}

/// From here to the server, by an encrypted line, or by one that is not.
fn road(asked: &Asked, cx: &App) -> impl IntoElement + use<> {
    let connection = asked.connection.read(cx);
    let is_secret = connection.ftp() != Some(Encryption::None);
    road_with(asked, is_secret, cx)
}

fn road_with(asked: &Asked, is_secret: bool, cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let connection = asked.connection.read(cx);
    // A server on the way asks for itself.
    let there = connection.asked_by().unwrap_or_else(|| {
        let address = connection.address();
        SharedString::from(format!("{}:{}", address.host, address.port))
    });
    let line = || div().flex_1().h(theme::TERMINAL_LINE).bg(colors.border);
    popup::card(cx).child(
        h_flex()
            .gap_2()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(Icon::new(IconName::Monitor))
            .child("This PC")
            .child(line())
            .child(if is_secret {
                Icon::new(IconName::Lock).text_color(colors.success)
            } else {
                Icon::new(IconName::LockOpen).text_color(colors.warning)
            })
            .child(line())
            .child(Icon::new(IconName::Server))
            .child(div().text_color(colors.foreground).child(there)),
    )
}

/// Who signs in, above the password.
struct About {
    user: SharedString,
    is_free: bool,
    hint: Option<&'static str>,
}

impl About {
    fn render(&self, asked: &Asked, cx: &App) -> impl IntoElement + use<> {
        let other = self.is_free.then(|| {
            Button::new("someone else")
                .ghost()
                .text_color(cx.theme().link)
                .label("Someone else")
                .on_click(asked.clone().on_click(Answer::Else))
        });
        v_flex().gap_3().child(road(asked, cx)).child(
            popup::card(cx).child(
                h_flex()
                    .gap_2()
                    .child(Icon::new(IconName::User).text_color(cx.theme().link))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_semibold()
                            .child(self.user.clone()),
                    )
                    .children(other),
            ),
        )
    }
}

/// So that whoever types something else simply types it.
fn write(field: &Entity<InputState>, name: &SharedString, window: &mut Window, cx: &mut App) {
    field.update(cx, |field, cx| {
        field.set_value(name.clone(), window, cx);
        field.focus(window, cx);
        field.select_all(window, cx);
    });
}

fn complaint(is_again: bool, was_kept: bool) -> Option<SharedString> {
    if was_kept {
        Some("The saved one was not right.".into())
    } else {
        is_again.then(|| "That was not right. Try again.".into())
    }
}

#[derive(Clone)]
struct Asked {
    connection: Entity<Connection>,
    back: FocusHandle,
}

impl Asked {
    /// Always true: the dialog may close. It gives the focus back only when it has faded away, and
    /// letters typed until then would be lost.
    fn answer(&self, answer: Answer, window: &mut Window, cx: &mut App) -> bool {
        self.back.focus(window, cx);
        self.connection
            .update(cx, |connection, cx| connection.answer(answer, cx));
        true
    }

    fn on_click(self, answer: Answer) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        move |_, window, cx| {
            window.close_dialog(cx);
            self.answer(answer.clone(), window, cx);
        }
    }
}

struct Form {
    title: SharedString,
    about: Option<About>,
    text: SharedString,
    /// Its id, what stands above it, and whether everybody may see what is typed.
    fields: Vec<(SharedString, SharedString, bool)>,
    complaint: Option<SharedString>,
    /// On the buttons that go on, and that do not.
    labels: (&'static str, &'static str),
    /// What it means not to go on.
    no: Answer,
    /// When it is the master password, which may be forgotten.
    keeper: Option<Entity<Keeper>>,
}

impl Form {
    fn open(
        self,
        asked: Asked,
        make: fn(Vec<Secret>) -> Answer,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        let fields: Vec<_> = self
            .fields
            .into_iter()
            .map(|(id, label, is_shown)| {
                let input = cx.new(|cx| InputState::new(window, cx).masked(!is_shown));
                (id, label, is_shown, input)
            })
            .collect();
        let top = fields.first().map(|(_, _, _, input)| input.clone());
        let (title, text, complaint) = (self.title, self.text, self.complaint);
        let about = self.about;
        let hint = about.as_ref().and_then(|about| about.hint);
        let ((go, stay), refusal) = (self.labels, self.no);
        let keeper = self.keeper;
        let id = window.open_alert_dialog(cx, move |dialog, _, cx| {
            let (yes, no) = (asked.clone(), asked.clone());
            let refusal = refusal.clone();
            let forgotten = keeper.clone().map(|keeper| {
                let asked = asked.clone();
                unlock::forgotten(move |window, cx| {
                    // The question waits until it is decided.
                    asked.connection.update(cx, Connection::postpone);
                    let asked = asked.clone();
                    let then = move |_: bool, window: &mut Window, cx: &mut App| {
                        asked.back.focus(window, cx);
                        asked.connection.update(cx, Connection::expect);
                    };
                    unlock::erase(&keeper, then, window, cx);
                })
            });
            let inputs: Vec<_> = fields.iter().map(|field| field.3.clone()).collect();
            let rows = fields.iter().map(|(id, label, is_shown, input)| {
                v_flex()
                    .id(id.clone())
                    .test_support()
                    .gap_1()
                    .when(!label.is_empty(), |row| row.child(label.clone()))
                    .child(Input::new(input).when(!is_shown, Input::mask_toggle))
            });
            dialog
                .confirm()
                .width(theme::QUESTION_WIDTH)
                .title(title.clone())
                .ok_text(go)
                .cancel_text(stay)
                .child(
                    body()
                        .children(about.as_ref().map(|about| about.render(&asked, cx)))
                        .when(!text.is_empty(), |body| body.child(faint(&text, cx)))
                        .children(rows)
                        .children(
                            hint.filter(|_| complaint.is_none())
                                .map(|hint| faint(hint, cx)),
                        )
                        .children(forgotten)
                        .when_some(complaint.clone(), |body, complaint| {
                            body.child(
                                div()
                                    .id("not right")
                                    .test_support()
                                    .text_color(cx.theme().danger)
                                    .child(complaint),
                            )
                        }),
                )
                .on_ok(move |_, window, cx| {
                    let secrets = inputs.iter().map(|input| {
                        let secret = Secret::from(input.read(cx).value().to_string());
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                        secret
                    });
                    let secrets = secrets.collect();
                    yes.answer(make(secrets), window, cx)
                })
                .on_cancel(move |_, window, cx| no.answer(refusal.clone(), window, cx))
        });
        if let Some(input) = top {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        id
    }
}

/// What stands between the title and the buttons.
fn body() -> gpui_kit::Div {
    v_flex().gap_3().text_sm()
}

fn faint(text: &str, cx: &App) -> impl IntoElement + use<> {
    let text = SharedString::from(text.to_owned());
    div().text_color(cx.theme().muted_foreground).child(text)
}

/// A fingerprint in full, to compare or to copy.
fn key(id: &'static str, label: &str, fingerprint: &str, cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme();
    v_flex()
        .id(id)
        .test_support()
        .p_3()
        .gap_1()
        .bg(colors.muted)
        .rounded(colors.radius)
        .child(
            h_flex()
                .justify_between()
                .text_color(colors.muted_foreground)
                .child(label.to_owned())
                .child(
                    Clipboard::new(SharedString::from(format!("copy {id}")))
                        .value(fingerprint.to_owned())
                        .tooltip("Copy"),
                ),
        )
        .child(
            div()
                .font_medium()
                .font_family(colors.mono_font_family.clone())
                .text_size(colors.mono_font_size)
                .children(rows(fingerprint).into_iter().map(|line| {
                    let (kind, groups) = groups(&line);
                    h_flex()
                        .flex_wrap()
                        .gap_x_2()
                        .when(!kind.is_empty(), |row| {
                            row.child(div().text_color(colors.muted_foreground).child(kind))
                        })
                        .children(groups.into_iter().enumerate().map(|(ix, group)| {
                            // The eye finds its place again in what changes.
                            let light = if ix % 2 == 0 { 1. } else { 0.7 };
                            div()
                                .text_color(colors.foreground.opacity(light))
                                .child(group)
                        }))
                })),
        )
}

/// That of a certificate is told in rows of sixteen, as other programs show it.
fn rows(fingerprint: &str) -> Vec<String> {
    let mut rows = Vec::new();
    for line in fingerprint.lines() {
        let pairs: Vec<&str> = line.split(':').collect();
        if pairs.len() > 2 {
            rows.extend(pairs.chunks(16).map(|row| row.join(":")));
        } else {
            rows.push(line.to_owned());
        }
    }
    rows
}

/// `SHA256:`, and the rest in groups of four, which can be read out on the phone.
fn groups(line: &str) -> (String, Vec<String>) {
    // That of a certificate stands in groups already.
    if line.matches(':').count() > 1 {
        return (String::new(), line.split(':').map(str::to_owned).collect());
    }
    let (kind, print) = line
        .rsplit_once(':')
        .map_or(("", line), |(kind, print)| (kind, print));
    let letters: Vec<char> = print.chars().collect();
    let groups = letters.chunks(4).map(|group| group.iter().collect());
    (kind.to_owned(), groups.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_stands_in_groups() {
        let (kind, print) = groups("SHA256:AbCdEfGhIj");
        assert_eq!(kind, "SHA256");
        assert_eq!(print, ["AbCd", "EfGh", "Ij"]);
        let pairs = ["4F", "9A", "1C"].map(str::to_owned).to_vec();
        assert_eq!(groups("4F:9A:1C"), (String::new(), pairs));
        let long = ["4F"; 32].join(":");
        assert_eq!(rows(&long), [["4F"; 16].join(":"), ["4F"; 16].join(":")]);
        assert_eq!(rows("SHA256:Ab\nMD5:Cd"), ["SHA256:Ab", "MD5:Cd"]);
        assert_eq!(groups("abc"), (String::new(), vec!["abc".to_owned()]));
    }
}
