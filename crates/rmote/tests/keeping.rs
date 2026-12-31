//! Drives the real window with sessions that go on at the server, which plays tmux.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use gpui_kit::{TestAppContext, component::WindowExt as _};
use rmote::{
    actions::ShowSessions,
    place::{Place, SplitPlace},
    terminal::State,
};
use rmote_core::{Host, Store};
use window::{Before, Fixture, prepare};

fn quiet(cx: &mut TestAppContext, keeps: bool) {
    cx.update(|cx| {
        rmote::settings::change(cx, move |choices| {
            choices.greets = false;
            choices.keeps = keeps;
        });
    });
    cx.run_until_parked();
}

async fn open(keeps: bool, cx: &mut TestAppContext) -> (Before, Host, Fixture) {
    prepare(cx);
    let before = Before::new();
    let host = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    quiet(cx, keeps);
    window.connect_to(&host, cx);
    window.shells(1, cx);
    (before, host, window)
}

impl Fixture {
    fn connect_to(&self, host: &Host, cx: &mut TestAppContext) {
        self.in_window(cx, |window, cx| {
            self.view
                .update(cx, |view, cx| view.open_host(host.id, window, cx));
        });
    }

    fn names(&self) -> Vec<String> {
        self.server
            .tmux(|tmux| tmux.windows.keys().cloned().collect())
    }

    /// The only one there.
    fn name(&self) -> String {
        let mut names = self.names();
        assert_eq!(names.len(), 1, "{names:?}");
        names.remove(0)
    }

    fn typed(&self, name: &str) -> String {
        self.server.tmux(|tmux| tmux.windows[name].typed.clone())
    }

    fn hangs_up(&self, cx: &mut TestAppContext) {
        self.server.hang_up();
        self.until("the loss", cx, |cx| self.state(cx) == State::Lost);
    }

    fn asks(&self, cx: &mut TestAppContext) -> bool {
        self.in_window(cx, |window, cx| window.has_active_dialog(cx))
    }

    fn closes(&self, cx: &mut TestAppContext) {
        self.keys("ctrl-shift-w", cx);
        self.until_seen("leave or end", cx);
    }

    fn texts(&self, cx: &mut TestAppContext) -> String {
        self.text_of(0, cx)
    }
}

#[gpui_kit::test]
async fn a_lost_terminal_comes_back_with_what_it_missed(cx: &mut TestAppContext) {
    let (_before, _host, window) = open(true, cx).await;
    window.command("echo first", cx);
    window.until("the answer", cx, |cx| {
        window.texts(cx).ends_with("first\n$")
    });
    let name = window.name();
    window.server.stay_away(true);
    window.hangs_up(cx);
    window.until_seen("connection lost", cx);
    window
        .server
        .tmux(|tmux| tmux.write(&name, "one\r\ntwo\r\n$ "));
    window.server.stay_away(false);
    window.until_seen("back again", cx);
    let text = window.texts(cx);
    assert!(text.ends_with("first\n$ one\ntwo\n$"), "{text}");
    assert_eq!(text.matches("echo first").count(), 1, "{text}");
    window.command("echo on", cx);
    window.until("the answer", cx, |cx| window.texts(cx).ends_with("on\n$"));
    assert_eq!(window.name(), name);
}

#[gpui_kit::test]
async fn answers_of_the_screen_do_not_reach_a_kept_shell(cx: &mut TestAppContext) {
    let (_before, _host, window) = open(true, cx).await;
    let name = window.name();
    window
        .server
        .tmux(|tmux| tmux.write(&name, "\x1b[6n\x1b[cseen\r\n$ "));
    window.until("the text", cx, |cx| window.texts(cx).contains("seen"));
    window.command("x", cx);
    window.until("the letter", cx, |_| window.typed(&name).ends_with("x\r"));
    assert!(
        !window.typed(&name).contains('\x1b'),
        "{:?}",
        window.typed(&name)
    );
}

#[gpui_kit::test]
async fn closing_asks_leave_or_end(cx: &mut TestAppContext) {
    let (_before, host, window) = open(true, cx).await;
    window.closes(cx);
    window.click("stay in session", cx);
    window.let_time_pass(cx);
    assert_eq!((window.count(cx), window.names().len()), (1, 1));
    // Enter does the harmless thing.
    window.closes(cx);
    window.presses("enter", cx);
    window.let_time_pass(cx);
    window.until("the tab to go", cx, |cx| window.count(cx) == 0);
    assert_eq!(window.names().len(), 1, "it goes on");
    window.connect_to(&host, cx);
    window.until_seen("sessions waiting", cx);
    window.click("new shell", cx);
    window.let_time_pass(cx);
    window.shells(1, cx);
    assert_eq!(window.names().len(), 2);
    window.closes(cx);
    window.click("end session", cx);
    window.until("one to end", cx, |_| window.names().len() == 1);
    assert_eq!(window.count(cx), 0);
}

#[gpui_kit::test]
async fn without_a_connection_it_can_only_be_left(cx: &mut TestAppContext) {
    let (_before, _host, window) = open(true, cx).await;
    window.server.stay_away(true);
    window.hangs_up(cx);
    window.closes(cx);
    assert!(!window.sees("end session", cx));
    window.click("leave session", cx);
    window.let_time_pass(cx);
    window.until("the tab to go", cx, |cx| window.count(cx) == 0);
    assert_eq!(window.names().len(), 1);
}

#[gpui_kit::test]
async fn sessions_that_wait_are_offered(cx: &mut TestAppContext) {
    let (_before, host, window) = open(true, cx).await;
    window.command("echo before", cx);
    window.until("the answer", cx, |cx| {
        window.texts(cx).ends_with("before\n$")
    });
    let name = window.name();
    window.closes(cx);
    window.click("leave session", cx);
    window.let_time_pass(cx);
    window.connect_to(&host, cx);
    window.until_seen("sessions waiting", cx);
    // The fresh one makes room for it.
    window.until("the fresh one", cx, |_| window.names().len() == 2);
    window.shells(1, cx);
    // The key goes back, and never to the bin.
    window.presses("enter", cx);
    window.let_time_pass(cx);
    window.until("the old text", cx, |cx| window.texts(cx).contains("before"));
    window.until("the fresh one to end", cx, |_| {
        window.names() == [name.clone()]
    });
    assert_eq!(window.count(cx), 1);
    window.command("echo after", cx);
    window.until("the answer", cx, |cx| {
        window.texts(cx).ends_with("after\n$")
    });
    // Nothing waits any more.
    window.in_window(cx, |window, cx| {
        window.dispatch_action(Box::new(ShowSessions), cx);
    });
    window.let_time_pass(cx);
    assert!(!window.asks(cx));
}

#[gpui_kit::test]
async fn one_that_waits_can_be_ended(cx: &mut TestAppContext) {
    let (_before, host, window) = open(true, cx).await;
    window.closes(cx);
    window.click("leave session", cx);
    window.let_time_pass(cx);
    let name = window.name();
    window.connect_to(&host, cx);
    window.until_seen("sessions waiting", cx);
    window.click(("trash waiting", 0_usize), cx);
    assert!(window.names().contains(&name), "it asks first");
    window.click(("end waiting", 0_usize), cx);
    window.until("it to end", cx, |_| !window.names().contains(&name));
}

#[gpui_kit::test]
async fn the_next_start_goes_back_to_it(cx: &mut TestAppContext) {
    let (before, _host, window) = open(true, cx).await;
    window.command("echo before", cx);
    window.until("the answer", cx, |cx| {
        window.texts(cx).ends_with("before\n$")
    });
    let name = window.name();
    window.in_window(cx, |window, _| window.remove_window());
    drop(window);
    // What nobody holds any more is let go after an update.
    cx.update(|_| {});
    cx.run_until_parked();
    let window = before.open(cx).await;
    window.until_seen("not connected", cx);
    window.click("again", cx);
    window.until("the old text", cx, |cx| window.texts(cx).contains("before"));
    assert_eq!(window.name(), name);
}

#[gpui_kit::test]
async fn a_loss_offers_to_keep(cx: &mut TestAppContext) {
    let (_before, host, window) = open(false, cx).await;
    assert!(!window.sees("wish to keep", cx));
    window.hangs_up(cx);
    window.until_seen("wish to keep", cx);
    window.click("keep sessions", cx);
    window.until("it to be written", cx, |cx| {
        let hosts = window.hosts(cx);
        hosts.host(host.id).unwrap().options.ssh.keeps == Some(true)
    });
    assert!(!window.sees("wish to keep", cx));
    assert!(
        window.names().is_empty(),
        "the one that runs is not touched"
    );
    assert_eq!(window.server.sign_ins(), 2, "nor is the connection");
}

#[gpui_kit::test]
async fn no_is_remembered(cx: &mut TestAppContext) {
    let (_before, host, window) = open(false, cx).await;
    window.hangs_up(cx);
    window.until_seen("wish to keep", cx);
    window.click("keep no sessions", cx);
    let keeps = window.hosts(cx).host(host.id).unwrap().options.ssh.keeps;
    assert_eq!(keeps, Some(false));
    window.shells(1, cx);
    window.hangs_up(cx);
    window.shells(1, cx);
    assert!(!window.sees("wish to keep", cx));
}

#[gpui_kit::test]
async fn no_tmux_is_said_once(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    before
        .server
        .rule(|rules| rules.no_tmux = Some("rmote-none ubuntu debian\n"));
    let host = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    quiet(cx, true);
    let told =
        |cx: &mut TestAppContext| window.in_window(cx, |window, cx| window.notifications(cx).len());
    window.connect_to(&host, cx);
    window.shells(1, cx);
    window.until("the note", cx, |cx| told(cx) == 1);
    window.keys("alt-shift-=", cx);
    window.shells(2, cx);
    assert_eq!(told(cx), 1);
    // It is a usual shell, so nothing can be left.
    window.keys("ctrl-shift-w", cx);
    window.let_time_pass(cx);
    assert_eq!(window.panes(cx).len(), 1);
}

#[gpui_kit::test]
async fn it_stands_below_the_greeting(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.keeps = true));
    window.connect_to(&host, cx);
    window.shells(1, cx);
    let text = window.texts(cx);
    assert!(text.contains("web-01"), "{text}");
    let script = window.server.tmux(|tmux| tmux.scripts[0].clone());
    assert!(
        script.contains("\\\\'n"),
        "it knows what is above it: {script}"
    );
}

#[gpui_kit::test]
async fn one_that_is_gone_begins_anew_below_the_old_text(cx: &mut TestAppContext) {
    let (_before, _host, window) = open(true, cx).await;
    window.command("echo before", cx);
    window.until("the answer", cx, |cx| {
        window.texts(cx).ends_with("before\n$")
    });
    window.server.stay_away(true);
    window.hangs_up(cx);
    // The computer there has started again.
    window.server.tmux(|tmux| tmux.windows.clear());
    window.server.stay_away(false);
    window.until("the new one", cx, |cx| window.texts(cx).contains("is gone"));
    window.shells(1, cx);
    window.command("echo after", cx);
    window.until("the answer", cx, |cx| {
        window.texts(cx).ends_with("after\n$")
    });
    assert!(!window.sees("back again", cx));
}

#[gpui_kit::test]
async fn one_that_was_taken_can_be_taken_back(cx: &mut TestAppContext) {
    let (before, _host, window) = open(true, cx).await;
    window.command("echo before", cx);
    window.until("the answer", cx, |cx| {
        window.texts(cx).ends_with("before\n$")
    });
    // Another window remembers the same tabs.
    window.until("the place", cx, |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(500));
        let store = Store::<Place>::new(before.files().join("session.json"));
        !store.read().unwrap().kept.is_empty()
    });
    let other = before.open(cx).await;
    other.click("again", cx);
    other.until("the old text", cx, |cx| other.texts(cx).contains("before"));
    window.until("the word", cx, |cx| {
        window.texts(cx).contains("goes on in another window")
    });
    assert!(matches!(window.state(cx), State::Ended { .. }));
    // Closing here asks nothing: it is not ours.
    window.keys("enter", cx);
    other.until("the word", cx, |cx| {
        other.texts(cx).contains("goes on in another window")
    });
    assert_eq!(window.names().len(), 1);
}

#[test]
fn an_old_place_is_read() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("place.json");
    std::fs::write(&file, r#"{"version":1,"tabs":[],"splits":{}}"#).unwrap();
    let place = Store::<Place>::new(file).read().unwrap();
    assert!(place.kept.is_empty());
    let split = r#"{"panes":[],"tree":{"pane":0},"active":0}"#;
    let split: SplitPlace = serde_json::from_str(split).unwrap();
    assert!(split.kept.is_empty());
}

/// Two sessions wait on the server, and nobody looks at them.
async fn two_wait(window: &Fixture, host: &Host, cx: &mut TestAppContext) -> Vec<String> {
    window.command("echo one", cx);
    window.until("one", cx, |cx| window.texts(cx).ends_with("one\n$"));
    window.closes(cx);
    window.click("leave session", cx);
    window.let_time_pass(cx);
    window.connect_to(host, cx);
    window.until_seen("sessions waiting", cx);
    window.click("new shell", cx);
    window.let_time_pass(cx);
    window.shells(1, cx);
    window.command("echo two", cx);
    window.until("two", cx, |cx| window.texts(cx).ends_with("two\n$"));
    let names = window.names();
    assert_eq!(names.len(), 2);
    names
}

fn goes_back_to_the_first_of_the_list(window: &Fixture, cx: &mut TestAppContext) {
    window.click(("come back", 0_usize), cx);
    window.until("a second tab", cx, |cx| window.count(cx) == 2);
    for _ in 0..30 {
        window.let_time_pass(cx);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[gpui_kit::test]
async fn going_back_to_a_second_one_leaves_the_first_alone(cx: &mut TestAppContext) {
    let (_before, host, window) = open(true, cx).await;
    let both = two_wait(&window, &host, cx).await;
    window.closes(cx);
    window.click("leave session", cx);
    window.let_time_pass(cx);
    window.connect_to(&host, cx);
    window.until_seen("sessions waiting", cx);
    window.until("the fresh one", cx, |_| window.names().len() == 3);
    window.shells(1, cx);
    window.click(("come back", 0_usize), cx);
    window.until("the fresh one to end", cx, |_| window.names() == both);
    window.until_seen("back again", cx);
    window.in_window(cx, |window, cx| {
        window.dispatch_action(Box::new(ShowSessions), cx);
    });
    window.until_seen("sessions waiting", cx);
    goes_back_to_the_first_of_the_list(&window, cx);
    assert_eq!(window.names(), both);
}

#[gpui_kit::test]
async fn one_from_the_last_start_is_no_fresh_one(cx: &mut TestAppContext) {
    let (before, host, window) = open(true, cx).await;
    let both = two_wait(&window, &host, cx).await;
    window.in_window(cx, |window, _| window.remove_window());
    drop(window);
    cx.update(|_| {});
    cx.run_until_parked();
    let window = before.open(cx).await;
    window.until_seen("not connected", cx);
    window.click("again", cx);
    window.until_seen("sessions waiting", cx);
    window.until("the old text", cx, |cx| window.texts(cx).contains("two"));
    goes_back_to_the_first_of_the_list(&window, cx);
    assert_eq!(window.names(), both);
}

#[gpui_kit::test]
async fn one_that_tmux_let_go_of_comes_back_by_itself(cx: &mut TestAppContext) {
    let (_before, _host, window) = open(true, cx).await;
    window.command("echo first", cx);
    window.until("the answer", cx, |cx| {
        window.texts(cx).ends_with("first\n$")
    });
    let name = window.name();
    window.server.tmux(|tmux| {
        tmux.leave(&name, "%exit too far behind\n");
        tmux.write(&name, "one\r\n$ ");
    });
    window.until_seen("back again", cx);
    let text = window.texts(cx);
    assert!(text.ends_with("first\n$ one\n$"), "{text}");
    assert_eq!(window.name(), name);
}

#[gpui_kit::test]
async fn one_that_does_not_end_is_told(cx: &mut TestAppContext) {
    let (_before, host, window) = open(true, cx).await;
    // One tab more, so that the window stays as it is.
    window.closes(cx);
    window.click("leave session", cx);
    window.let_time_pass(cx);
    window.connect_to(&host, cx);
    window.until_seen("sessions waiting", cx);
    window.server.tmux(|tmux| tmux.is_stubborn = true);
    let notes =
        |cx: &mut TestAppContext| window.in_window(cx, |window, cx| window.notifications(cx).len());
    let before = notes(cx);
    window.click(("trash waiting", 0_usize), cx);
    window.click(("end waiting", 0_usize), cx);
    window.until("the news", cx, |cx| notes(cx) == before + 1);
    assert!(!window.names().is_empty());
}
