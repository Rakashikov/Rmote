//! Who signs in, and what is remembered of it.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::time::Duration;

use gpui_kit::TestAppContext;
use rmote::terminal::State;
use rmote_core::{AskMaster, Change, Credential, Entry, Policy, Secret, With};
use window::{Before, Fixture, prepare};

fn secret(text: &str) -> Secret {
    text.to_owned().into()
}

fn entry(window: &Fixture) -> Entry {
    let address = format!("me@127.0.0.1:{}", window.server.port);
    Entry::password(&address.parse().unwrap())
}

/// Without saying who.
fn connect(window: &Fixture, cx: &mut TestAppContext) {
    window.types(&format!("127.0.0.1:{}", window.server.port), cx);
    window.keys("enter", cx);
}

fn again(window: &Fixture, cx: &mut TestAppContext) {
    window.let_time_pass(cx);
    window.keys("ctrl-shift-w", cx);
}

async fn open(before: &Before, cx: &mut TestAppContext) -> Fixture {
    prepare(cx);
    let window = before.open(cx).await;
    window.meet();
    window
}

#[gpui_kit::test]
async fn the_name_and_the_password_are_asked_and_then_only_the_name(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = open(&before, cx).await;
    connect(&window, cx);
    window.until_seen("user name", cx);
    window.types("me", cx);
    window.keys("enter", cx);
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.let_time_pass(cx);
    window.until_seen("save offer", cx);
    // The keys belong to the terminal, also with the offer in sight.
    window.command("echo here", cx);
    window.until_row("here", cx);
    window.click("save it", cx);
    let saved = entry(&window);
    window.until("the password", cx, |_| {
        before.vault.get(&saved).unwrap().is_some()
    });
    assert!(!window.sees("save offer", cx));
    window.command("echo again", cx);
    window.until_row("again", cx);
    // The next time the name is there already.
    again(&window, cx);
    connect(&window, cx);
    window.until_seen("user name", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.let_time_pass(cx);
    assert!(!window.sees("save offer", cx));
}

#[gpui_kit::test]
async fn nobody_signs_in_without_a_name(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    connect(&window, cx);
    window.until_seen("user name", cx);
    // Whoever uses this computer is the first guess.
    window.keys("backspace", cx);
    window.keys("enter", cx);
    window.let_time_pass(cx);
    assert!(window.sees("user name", cx));
    window.keys("escape", cx);
    window.until_seen("not connected", cx);
}

#[gpui_kit::test]
async fn another_known_name_is_one_key_away(cx: &mut TestAppContext) {
    let before = Before::new();
    let port = before.server.port;
    for (user, word) in [("me", "right"), ("you", "wrong")] {
        let address = format!("{user}@127.0.0.1:{port}").parse().unwrap();
        let entry = Entry::password(&address);
        before.vault.put(&entry, &secret(word)).unwrap();
    }
    let window = open(&before, cx).await;
    connect(&window, cx);
    window.until_seen("user name", cx);
    // What is typed takes the place of what was filled in.
    window.types("somebody", cx);
    window.click("name you", cx);
    window.keys("down", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    assert_eq!(window.server.sign_ins(), 1);
}

#[gpui_kit::test]
async fn not_now_asks_again_and_never_does_not(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = open(&before, cx).await;
    for button in ["not now", "never save", ""] {
        window.connect(cx);
        window.until_seen("password", cx);
        window.types("right", cx);
        window.keys("enter", cx);
        window.prompt(cx);
        window.let_time_pass(cx);
        if button.is_empty() {
            assert!(!window.sees("save offer", cx));
        } else {
            window.click(button, cx);
            assert!(!window.sees("save offer", cx));
        }
        again(&window, cx);
    }
    assert!(before.vault.get(&entry(&window)).unwrap().is_none());
    assert_eq!(before.vault.rules().unwrap().never.len(), 1);
}

#[gpui_kit::test]
async fn a_newer_password_takes_the_place_of_the_old_one(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = open(&before, cx).await;
    let saved = entry(&window);
    before.vault.put(&saved, &secret("old")).unwrap();
    window.connect(cx);
    window.until_seen("not right", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.click("save it", cx);
    window.until("the new one", cx, |_| {
        let kept = before.vault.get(&saved).unwrap();
        kept.is_some_and(|kept| kept.reveal() == "right")
    });
}

#[gpui_kit::test]
async fn a_server_with_a_credential_asks_nothing(cx: &mut TestAppContext) {
    let before = Before::new();
    let mut host = before.host("web-01", None);
    let one = Credential::new("work".into(), "me".into(), With::Password);
    let id = one.id;
    before
        .vault
        .change(|rules| rules.put_credential(one))
        .unwrap();
    before
        .vault
        .put(&Entry::Credential(id), &secret("right"))
        .unwrap();
    host.credential = Some(id);
    host.address.user = None;
    before
        .hosts()
        .change(|hosts| hosts.apply(Change::Put(host.clone())))
        .unwrap();
    let window = open(&before, cx).await;
    window.click(("host", host.id), cx);
    window.prompt(cx);
    window.let_time_pass(cx);
    assert!(!window.sees("save offer", cx));
}

fn with_master(ask: AskMaster) -> Before {
    let before = Before::new();
    let address = format!("me@127.0.0.1:{}", before.server.port);
    let entry = Entry::password(&address.parse().unwrap());
    before.vault.put(&entry, &secret("right")).unwrap();
    before.vault.set_master(Some(&secret("master"))).unwrap();
    before.vault.change(|rules| rules.ask_master = ask).unwrap();
    before.vault.lock();
    before
}

#[gpui_kit::test]
async fn one_master_password_is_enough_for_two_tabs(cx: &mut TestAppContext) {
    let before = with_master(AskMaster::WhenNeeded);
    let window = open(&before, cx).await;
    window.connect(cx);
    window.until_seen("password", cx);
    let (view, address) = (
        window.view.clone(),
        format!("me@127.0.0.1:{}", window.server.port)
            .parse()
            .unwrap(),
    );
    window.in_window(cx, |window, cx| {
        view.update(cx, |view, cx| view.connect(address, window, cx));
    });
    window.until("both questions", cx, |cx| {
        window.view.read_with(cx, |view, cx| {
            view.waits_for_the_user(0, cx) && view.waits_for_the_user(1, cx)
        })
    });
    window.let_time_pass(cx);
    window.types("master", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.keys("ctrl-tab", cx);
    window.prompt(cx);
    assert_eq!(window.server.sign_ins(), 2);
}

#[gpui_kit::test]
async fn without_the_master_password_the_server_asks(cx: &mut TestAppContext) {
    let before = with_master(AskMaster::WhenNeeded);
    let window = open(&before, cx).await;
    window.connect(cx);
    window.until_seen("password", cx);
    window.types("wrong", cx);
    window.keys("enter", cx);
    window.until_seen("not right", cx);
    window.let_time_pass(cx);
    window.keys("escape", cx);
    window.let_time_pass(cx);
    window.until_seen("password", cx);
    assert!(!window.sees("not right", cx));
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
}

#[gpui_kit::test]
async fn saving_behind_a_locked_list_asks_for_the_master_password(cx: &mut TestAppContext) {
    let before = with_master(AskMaster::WhenNeeded);
    let window = open(&before, cx).await;
    window
        .server
        .rule(|rules| rules.password = Some("new".into()));
    window.connect(cx);
    window.until_seen("password", cx);
    window.let_time_pass(cx);
    window.keys("escape", cx);
    window.let_time_pass(cx);
    window.until_seen("password", cx);
    window.types("new", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.click("save it", cx);
    window.until_seen("master password", cx);
    window.types("master", cx);
    window.keys("enter", cx);
    let saved = entry(&window);
    window.until(
        "the new one",
        cx,
        |_| matches!(before.vault.get(&saved), Ok(Some(kept)) if kept.reveal() == "new"),
    );
    window.let_time_pass(cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn it_is_asked_at_the_start_when_wanted(cx: &mut TestAppContext) {
    let before = with_master(AskMaster::AtStart);
    let window = open(&before, cx).await;
    window.until_seen("master password", cx);
    window.types("wrong", cx);
    window.keys("enter", cx);
    window.until_seen("not right", cx);
    window.let_time_pass(cx);
    window.types("master", cx);
    window.keys("enter", cx);
    window.until("the lock", cx, |_| !before.vault.is_locked().unwrap());
    window.let_time_pass(cx);
    assert!(!window.sees("master password", cx));
    window.connect(cx);
    window.prompt(cx);
}

#[gpui_kit::test]
async fn it_locks_when_nobody_is_there(cx: &mut TestAppContext) {
    let before = with_master(AskMaster::AfterIdle(1));
    before.vault.unlock(&secret("master")).unwrap();
    let window = open(&before, cx).await;
    window.until("the rules", cx, |cx| {
        window.view.read_with(cx, |view, cx| {
            view.keeper().read(cx).rules().ask_master == AskMaster::AfterIdle(1)
        })
    });
    for _ in 0..4 {
        cx.executor().advance_clock(Duration::from_secs(25));
        window.keys("a", cx);
    }
    assert!(!before.vault.is_locked().unwrap());
    cx.executor().advance_clock(Duration::from_secs(75));
    window.until("the lock", cx, |_| before.vault.is_locked().unwrap());
}

#[gpui_kit::test]
async fn the_policy_decides_without_a_question(cx: &mut TestAppContext) {
    let before = Before::new();
    let policy = |policy| before.vault.change(move |rules| rules.policy = policy);
    policy(Policy::Always).unwrap();
    let window = open(&before, cx).await;
    window.connect(cx);
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    let saved = entry(&window);
    window.until("the password", cx, |_| {
        before.vault.get(&saved).unwrap().is_some()
    });
    assert!(!window.sees("save offer", cx));
    assert_eq!(window.state(cx), State::Runs);
}

#[gpui_kit::test]
async fn a_forgotten_master_password_can_only_be_erased(cx: &mut TestAppContext) {
    let before = with_master(AskMaster::WhenNeeded);
    before.host("web-01", None);
    let window = open(&before, cx).await;
    window.connect(cx);
    window.click("forgotten", cx);
    window.let_time_pass(cx);
    window.until_seen("erase question", cx);
    // Whoever thinks again is asked again.
    window.keys("escape", cx);
    window.let_time_pass(cx);
    assert!(before.vault.is_locked().unwrap());
    window.click("forgotten", cx);
    window.let_time_pass(cx);
    window.click_label("Erase saved passwords", cx);
    window.until("the end of it", cx, |_| {
        !before.vault.rules().unwrap().is_mastered()
    });
    window.let_time_pass(cx);
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    assert_eq!(window.hosts(cx).hosts().len(), 1);
}
