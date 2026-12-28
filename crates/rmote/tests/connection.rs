//! Drives the real window against a real server of SSH that runs inside the test.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;

use std::{
    fs,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, KeyDownEvent, KeyUpEvent, Keystroke,
    PlatformInput, TestAppContext, Window, WindowOptions, test::TestWindowExt as _,
};
use rmote::{
    actions,
    terminal::{State, Terminal},
    theme,
    workspace::Workspace,
};
use rmote_core::{Agent, KnownHosts, Program, Settings, Times, Vault, Way};
use rmote_terminal::{Mouse, Row};
use russh::keys::{Algorithm, ssh_key::LineEnding};
use server::{Rules, Server, new_key};

const PATIENCE: Duration = Duration::from_secs(15);

struct Fixture {
    window: AnyWindowHandle,
    view: Entity<Workspace>,
    folder: tempfile::TempDir,
    server: Server,
}

impl Fixture {
    async fn open(cx: &mut TestAppContext) -> Self {
        Self::with(&[100, 200, 400], cx).await
    }

    /// With pauses of so many milliseconds after a loss.
    async fn with(again: &[u64], cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            actions::init(cx);
        });
        let folder = tempfile::tempdir().unwrap();
        let settings = Settings {
            known_hosts: KnownHosts::new(folder.path().join("known_hosts")),
            keys: vec![folder.path().join("id")],
            agent: Agent::None,
            times: Times {
                connect: Duration::from_secs(5),
                alive: Duration::from_millis(100),
                again: again.iter().copied().map(Duration::from_millis).collect(),
            },
            vault: Vault::in_memory(),
            way: Way::Any,
            first: None,
        };
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Workspace::with_settings([], Some(settings), window, cx))
                })
            })
            .await
            .unwrap();
        cx.run_until_parked();
        Self {
            window,
            view,
            folder,
            server: Server::start(Rules::default()),
        }
    }

    /// The server knows a key of ours, and we know the server.
    fn befriend(&self) {
        let key = new_key(Algorithm::Ed25519);
        let text = key.to_openssh(LineEnding::LF).unwrap();
        fs::write(self.folder.path().join("id"), text.as_bytes()).unwrap();
        self.server
            .rule(|rules| rules.keys = vec![key.public_key().clone()]);
        self.meet();
    }

    fn meet(&self) {
        KnownHosts::new(self.folder.path().join("known_hosts"))
            .remember("127.0.0.1", self.server.port, &self.server.key())
            .unwrap();
    }

    fn in_window<T>(
        &self,
        cx: &mut TestAppContext,
        act: impl FnOnce(&mut Window, &mut App) -> T,
    ) -> T {
        let result = cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        result
    }

    fn keys(&self, keys: &str, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(self.window, keys);
    }

    /// Down and up again: only then a button takes it for a click.
    fn presses(&self, key: &'static str, cx: &mut TestAppContext) {
        let keystroke = Keystroke::parse(key).unwrap();
        self.in_window(cx, |window, cx| {
            let down = KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            };
            window.dispatch_event(PlatformInput::KeyDown(down), cx);
            window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        });
    }

    fn types(&self, text: &str, cx: &mut TestAppContext) {
        cx.simulate_input(self.window, text);
    }

    fn click(&self, id: &'static str, cx: &mut TestAppContext) {
        self.until_seen(id, cx);
        self.in_window(cx, |window, cx| window.click(id, cx));
    }

    fn sees(&self, id: &'static str, cx: &mut TestAppContext) -> bool {
        self.in_window(cx, |window, _| window.try_find(id).is_some())
    }

    fn until(
        &self,
        what: &str,
        cx: &mut TestAppContext,
        is_so: impl Fn(&mut TestAppContext) -> bool,
    ) {
        let start = Instant::now();
        while !is_so(cx) {
            assert!(
                start.elapsed() < PATIENCE,
                "{what} did not come: {:#?}",
                self.view.read_with(cx, |view, cx| view.status(cx))
            );
            self.in_window(cx, |_, _| {});
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn until_seen(&self, id: &'static str, cx: &mut TestAppContext) {
        self.until(id, cx, |cx| self.sees(id, cx));
    }

    /// Dialogs fade away on the clock of the test.
    fn let_time_pass(&self, cx: &mut TestAppContext) {
        for _ in 0..20 {
            cx.executor().advance_clock(Duration::from_millis(50));
            self.in_window(cx, |_, _| {});
        }
    }

    fn connect(&self, cx: &mut TestAppContext) {
        self.types(&format!("me@127.0.0.1:{}", self.server.port), cx);
        self.keys("enter", cx);
    }

    fn terminal(&self, cx: &mut TestAppContext) -> Entity<Terminal> {
        self.view
            .read_with(cx, |view, _| view.terminal().unwrap().clone())
    }

    fn state(&self, cx: &mut TestAppContext) -> State {
        self.terminal(cx)
            .read_with(cx, |terminal, _| terminal.state().clone())
    }

    fn rows(&self, cx: &mut TestAppContext) -> Vec<String> {
        let snapshot = self
            .terminal(cx)
            .read_with(cx, |terminal, _| terminal.snapshot());
        snapshot.rows.iter().map(Row::text).collect()
    }

    fn until_row(&self, wanted: &str, cx: &mut TestAppContext) {
        self.until(wanted, cx, |cx| {
            self.rows(cx).iter().any(|row| row.trim_end() == wanted)
        });
    }

    fn prompt(&self, cx: &mut TestAppContext) {
        self.until("the shell", cx, |cx| self.state(cx) == State::Runs);
        self.until("the prompt", cx, |cx| {
            let rows = self.rows(cx);
            let last = rows.iter().rev().find(|row| !row.is_empty());
            last.is_some_and(|row| row.trim_end() == "$")
        });
    }

    fn command(&self, text: &str, cx: &mut TestAppContext) {
        self.types(text, cx);
        self.keys("enter", cx);
    }

    fn count(&self, cx: &mut TestAppContext) -> usize {
        self.view.read_with(cx, |view, _| view.count())
    }

    /// What stands at the end of the wire.
    fn note(&self, cx: &mut TestAppContext) -> String {
        self.view
            .read_with(cx, |view, cx| view.note(cx).unwrap_or_default().to_string())
    }
}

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
    window.types("right", cx);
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
