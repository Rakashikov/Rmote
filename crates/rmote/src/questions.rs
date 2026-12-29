//! What has to be asked on the way to a server: is this the right key, and who are you?

use gpui_kit::{
    App, AppContext as _, ClickEvent, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, StyledExt as _, WindowExt as _,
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
use rmote_core::{Answer, Question, Secret};

use crate::{connection::Connection, keeper::Keeper, theme, unlock};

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
        Question::User { names } => who(names, &name, asked, window, cx),
        Question::Unlock { is_again } => {
            let form = Form {
                title: "Unlock your passwords".into(),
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
        Question::Password {
            user,
            is_again,
            was_kept,
        } => {
            let form = Form {
                title: format!("Password for {user} on {name}").into(),
                text: SharedString::default(),
                fields: vec![("password".into(), SharedString::default(), false)],
                complaint: complaint(*is_again, *was_kept),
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

const SIGN_IN: (&str, &str) = ("Sign in", "Cancel");

fn one_secret(mut secrets: Vec<Secret>) -> Answer {
    Answer::Secret(secrets.pop().unwrap_or_else(|| String::new().into()))
}

/// The first of the names is filled in. The arrows go through all of them.
fn who(
    names: &[String],
    server: &str,
    asked: Asked,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let field = cx.new(|cx| InputState::new(window, cx));
    let input = field.clone();
    let names: Vec<SharedString> = names.iter().map(|name| name.clone().into()).collect();
    if let Some(name) = names.first() {
        write(&field, name, window, cx);
    }
    let title = format!("Sign in to {server}");
    let id = window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (yes, no) = (asked.clone(), asked.clone());
        let (typed, walked, all) = (field.clone(), field.clone(), names.clone());
        let others = names.iter().map(|name| {
            let (field, name) = (field.clone(), name.clone());
            Button::new(SharedString::from(format!("name {name}")))
                .outline()
                .label(name.clone())
                .on_click(move |_, window, cx| write(&field, &name, window, cx))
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
                    .child(
                        v_flex()
                            .id("user name")
                            .test_support()
                            .gap_1()
                            .child(faint("User name", cx))
                            .child(Input::new(&field))
                            .capture_key_down(move |event, window, cx| {
                                let step = match &*event.keystroke.key {
                                    "down" => 1,
                                    "up" => all.len().saturating_sub(1),
                                    _ => return,
                                };
                                let now = walked.read(cx).value();
                                let ix = all.iter().position(|name| *name == now);
                                let next = ix.map_or(0, |ix| (ix + step) % all.len().max(1));
                                if let Some(name) = all.get(next) {
                                    write(&walked, name, window, cx);
                                }
                                cx.stop_propagation();
                            }),
                    )
                    .when(others.len() > 1, |body| {
                        body.child(h_flex().flex_wrap().gap_2().children(others))
                    }),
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

/// So that whoever types something else simply types it.
fn write(field: &Entity<InputState>, name: &SharedString, window: &mut Window, cx: &mut App) {
    field.update(cx, |field, cx| {
        field.set_value(name.clone(), window, cx);
        field.focus(window, cx);
        field.select_all(window, cx);
    });
}

fn complaint(is_again: bool, was_kept: bool) -> Option<&'static str> {
    if was_kept {
        Some("The saved one was not right.")
    } else {
        is_again.then_some("That was not right. Try again.")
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
    text: SharedString,
    /// Its id, what stands above it, and whether everybody may see what is typed.
    fields: Vec<(SharedString, SharedString, bool)>,
    complaint: Option<&'static str>,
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
                        .when(!text.is_empty(), |body| body.child(faint(&text, cx)))
                        .children(rows)
                        .children(forgotten)
                        .when_some(complaint, |body, complaint| {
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
                .children(fingerprint.lines().map(|line| {
                    let (kind, groups) = groups(line);
                    h_flex()
                        .flex_wrap()
                        .gap_x_2()
                        .child(div().text_color(colors.muted_foreground).child(kind))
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

/// `SHA256:`, and the rest in groups of four, which can be read out on the phone.
fn groups(line: &str) -> (String, Vec<String>) {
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
        assert_eq!(groups("abc"), (String::new(), vec!["abc".to_owned()]));
    }
}
