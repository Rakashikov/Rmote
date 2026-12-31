//! Drives the real window against a real server of SSH that runs inside the test.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use gpui_kit::TestAppContext;
use rmote::{actions, terminal::State};
use rmote_core::Program;
use rmote_terminal::Mouse;
use window::Fixture;

// Getting there.

#[gpui_kit::test]
async fn an_address_opens_a_tab_on_the_server(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.command("echo hello", cx);
    window.until_row("hello", cx);
    assert_eq!(window.count(cx), 1);
    assert!(window.sees("wire", cx));
    window.until("the time", cx, |cx| window.note(cx).ends_with(" ms"));
    // A local shell has none.
    window.in_window(cx, |window, cx| {
        window.dispatch_action(Box::new(actions::NewTab), cx);
    });
    assert!(!window.sees("wire", cx));
}

#[gpui_kit::test]
async fn a_server_is_greeted_once(cx: &mut TestAppContext) {
    let window = Fixture::with(&[50], cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    let greetings = |cx: &mut TestAppContext| {
        let rows = window.rows(cx);
        let is_one = |row: &&String| row.contains("me@127.0.0.1, port");
        rows.iter().filter(is_one).count()
    };
    assert_eq!(greetings(cx), 1);
    assert!(!window.sees("upload tool", cx) && !window.sees("download picked", cx));
    window.keys("ctrl-shift-w", cx);
    window.in_window(cx, |_, cx| {
        rmote::settings::change(cx, |choices| choices.greets = false);
    });
    window.connect(cx);
    window.prompt(cx);
    assert_eq!(greetings(cx), 0);
}

#[gpui_kit::test]
async fn a_wrong_address_stays_in_its_field(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.types("me@web:0", cx);
    window.keys("enter", cx);
    assert_eq!(window.count(cx), 0);
    assert!(window.sees("wrong address", cx));
    // Typing on takes the complaint away.
    window.types("1", cx);
    assert!(!window.sees("wrong address", cx));
}

#[gpui_kit::test]
async fn the_field_can_be_reached_beside_other_tabs(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.keys("ctrl-shift-n", cx);
    assert!(window.sees("address", cx));
    window.keys("escape", cx);
    assert!(!window.sees("address", cx));
    window.command("echo here", cx);
    window.until_row("here", cx);
    window.keys("ctrl-shift-n", cx);
    window.connect(cx);
    window.prompt(cx);
    assert_eq!(window.count(cx), 2);
}

#[gpui_kit::test]
async fn nobody_there_is_said_in_the_tab(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.server.stay_away(true);
    window.connect(cx);
    window.until_seen("not connected", cx);
    // It does not try by itself, but on demand.
    let connections = window.server.connections();
    window.let_time_pass(cx);
    assert_eq!(window.server.connections(), connections);
    window.server.stay_away(false);
    window.befriend();
    window.click("again", cx);
    window.prompt(cx);
    assert!(!window.sees("not connected", cx));
}

// Questions.

#[gpui_kit::test]
async fn a_new_server_and_a_password(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.connect(cx);
    window.until_seen("fingerprint", cx);
    window.click("copy fingerprint", cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(window.server.fingerprint()));
    window.presses("enter", cx);
    window.until_seen("password", cx);
    window.types("wrong", cx);
    window.keys("enter", cx);
    window.until_seen("not right", cx);
    // The first window is gone by now, and has not taken the keys with it.
    window.let_time_pass(cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    // The keys belong to the terminal at once.
    window.command("echo here", cx);
    window.until_row("here", cx);
    window.let_time_pass(cx);
    window.command("echo there", cx);
    window.until_row("there", cx);
}

#[gpui_kit::test]
async fn cancel_keeps_the_tab(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.connect(cx);
    window.until_seen("fingerprint", cx);
    window.click("cancel", cx);
    window.until_seen("not connected", cx);
    assert_eq!(window.count(cx), 1);
    assert_eq!(window.server.offers(), [""; 0]);
}

#[gpui_kit::test]
async fn a_changed_key_is_replaced_only_on_purpose(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.server.change_key();
    for keys in ["enter", "escape"] {
        window.keys("ctrl-shift-n", cx);
        window.connect(cx);
        window.until_seen("replace", cx);
        window.presses(keys, cx);
        window.until_seen("not connected", cx);
        window.let_time_pass(cx);
    }
    assert_eq!(window.server.offers(), [""; 0]);
    window.click("again", cx);
    window.until_seen("replace", cx);
    window.keys("shift-tab", cx);
    window.presses("space", cx);
    window.prompt(cx);
}

#[gpui_kit::test]
async fn questions_of_the_server_are_answered_one_by_one(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.meet();
    window.server.rule(|rules| {
        rules.password = None;
        rules.prompts = vec![("Password: ", false, "right"), ("Code: ", true, "123")];
    });
    window.connect(cx);
    window.until_seen("prompt 0", cx);
    window.types("right", cx);
    window.keys("tab", cx);
    window.types("123", cx);
    window.keys("enter", cx);
    window.prompt(cx);
}

#[gpui_kit::test]
async fn a_tab_out_of_sight_waits_with_its_question(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    let (view, port) = (window.view.clone(), window.server.port);
    window.in_window(cx, |window, cx| {
        view.update(cx, |view, cx| {
            let address = format!("me@127.0.0.1:{port}").parse().unwrap();
            view.connect(address, window, cx);
            // At once to another tab.
            view.open(Program::powershell(), window, cx);
        });
    });
    let status = |cx: &mut TestAppContext| {
        window
            .view
            .read_with(cx, |view, cx| view.waits_for_the_user(0, cx))
    };
    window.until("the question", cx, status);
    assert!(!window.sees("fingerprint", cx));
    window.keys("ctrl-tab", cx);
    window.until_seen("fingerprint", cx);
}

// Losing it.

#[gpui_kit::test]
async fn a_lost_connection_comes_back_below_the_old_text(cx: &mut TestAppContext) {
    let window = Fixture::with(&[60_000], cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.command("echo before", cx);
    window.until_row("before", cx);
    // As if a program had the whole mouse.
    window.terminal(cx).update(cx, |terminal, cx| {
        terminal.look(|screen| screen.feed(b"\x1b[?1003h"), cx);
    });
    window.server.hang_up();
    window.until_seen("connection lost", cx);
    assert_eq!(window.state(cx), State::Lost);
    assert!(window.rows(cx).iter().any(|row| row == "before"));
    let modes = window
        .terminal(cx)
        .read_with(cx, |terminal, _| terminal.modes());
    assert_eq!(modes.mouse, Mouse::Off);
    // Goes nowhere, also not later.
    window.command("echo secret", cx);
    window.click("again", cx);
    window.prompt(cx);
    window.command("echo after", cx);
    window.until_row("after", cx);
    let rows = window.rows(cx);
    let line = |text: &str| rows.iter().position(|row| row == text);
    assert!(line("before") < line("after"), "{rows:#?}");
    assert!(!rows.iter().any(|row| row.contains("secret")), "{rows:#?}");
    assert!(!window.sees("connection lost", cx));
}

#[gpui_kit::test]
async fn every_tab_of_a_lost_connection_gets_a_new_shell(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.keys("ctrl-shift-d", cx);
    window.prompt(cx);
    assert_eq!((window.count(cx), window.server.sign_ins()), (2, 1));
    window.server.hang_up();
    window.until("both shells again", cx, |_| {
        window.server.sign_ins() == 2 && window.server.open_shells() == 2
    });
    for _ in 0..2 {
        window.prompt(cx);
        window.command("echo here", cx);
        window.until_row("here", cx);
        window.keys("ctrl-tab", cx);
    }
}

#[gpui_kit::test]
async fn a_tab_that_was_just_opening_comes_back_too(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.server.hang_up();
    window.server.rule(|rules| rules.holds_shells = true);
    window.until("a shell that hangs", cx, |_| {
        window.server.offers().contains(&"shell".to_owned())
    });
    window.server.rule(|rules| rules.holds_shells = false);
    window.server.hang_up();
    window.until("a shell", cx, |_| window.server.open_shells() == 1);
    window.prompt(cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn a_shell_that_ended_starts_again_without_a_new_sign_in(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.command("exit 3", cx);
    window.until_seen("Ended with code 3", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    assert_eq!(window.server.sign_ins(), 1);
}

#[gpui_kit::test]
async fn the_last_tab_closes_the_connection(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.keys("ctrl-shift-d", cx);
    window.prompt(cx);
    window.keys("ctrl-shift-w", cx);
    window.until("one shell", cx, |_| window.server.open_shells() == 1);
    window.command("echo here", cx);
    window.until_row("here", cx);
    window.keys("ctrl-shift-w", cx);
    window.until("no shell", cx, |_| window.server.open_shells() == 0);
}

#[gpui_kit::test]
async fn a_local_tab_is_duplicated_too(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    let view = window.view.clone();
    window.in_window(cx, |window, cx| {
        view.update(cx, |view, cx| view.open(Program::powershell(), window, cx));
    });
    window.keys("ctrl-shift-d", cx);
    assert_eq!(window.count(cx), 2);
}

// Questions after a loss: whoever is typing must not answer them by accident.

#[gpui_kit::test]
async fn a_password_after_a_loss_waits_for_a_click(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.meet();
    window.connect(cx);
    // The first time there is nothing else to do.
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.let_time_pass(cx);
    // The one that was typed is not right any more.
    window
        .server
        .rule(|rules| rules.password = Some("new".to_owned()));
    window.server.hang_up();
    window.until_seen("sign in", cx);
    assert!(!window.sees("password", cx));
    let before = window.server.offers();
    window.command("rm -rf build", cx);
    window.let_time_pass(cx);
    assert_eq!(window.server.offers(), before);
    assert!(!window.sees("password", cx));
    window.click("sign in", cx);
    window.until_seen("password", cx);
    window.types("new", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn a_changed_key_after_a_loss_waits_for_a_click(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.server.change_key();
    window.server.hang_up();
    window.until_seen("look at the key", cx);
    assert!(!window.sees("replace", cx));
    window.click("look at the key", cx);
    window.until_seen("replace", cx);
    window.presses("enter", cx);
    window.until_seen("not connected", cx);
}
