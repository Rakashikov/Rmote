//! The window with a list of servers in a folder of its own, and a server to connect to.
#![allow(
    dead_code,
    clippy::unwrap_used,
    reason = "every test uses a part of it, and a failed setup must fail the test"
)]

use std::{
    cell::RefCell,
    fs,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use crate::server::{Rules, Server, new_key};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, ElementId, Entity, KeyDownEvent, KeyUpEvent, Keystroke,
    PlatformInput, TestAppContext, VisualTestContext, Window, WindowOptions,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use rmote::{
    actions,
    library::Kept,
    motion::Motion,
    opener::{How, Opener},
    terminal::{State, Terminal},
    theme,
    workspace::Workspace,
};
use rmote_core::{
    Agent, Change, Host, Hosts, KnownHosts, Route, Settings, Store, Times, Vault, Way,
};
use rmote_terminal::Row;
use russh::keys::{Algorithm, ssh_key::LineEnding};

pub const PATIENCE: Duration = Duration::from_secs(15);

pub struct Fixture {
    pub window: AnyWindowHandle,
    pub view: Entity<Workspace>,
    pub folder: Rc<tempfile::TempDir>,
    pub server: Rc<Server>,
    pub vault: Vault,
    /// What went to other programs. None of them starts.
    pub opened: Rc<RefCell<Vec<(How, PathBuf)>>>,
}

/// What is there before the window opens, and stays when it closes.
#[derive(Clone)]
pub struct Before {
    pub folder: Rc<tempfile::TempDir>,
    pub server: Rc<Server>,
    pub vault: Vault,
    pub again: Vec<u64>,
}

impl Before {
    pub fn new() -> Self {
        Self {
            folder: Rc::new(tempfile::tempdir().unwrap()),
            server: Rc::new(Server::start(Rules::default())),
            vault: Vault::in_memory(),
            again: vec![100, 200, 400],
        }
    }

    pub fn files(&self) -> PathBuf {
        self.folder.path().join("RMote")
    }

    pub fn hosts(&self) -> Store<Hosts> {
        Store::new(self.files().join("hosts.json"))
    }

    /// Written down before RMote starts.
    pub fn host(&self, name: &str, folder: Option<&str>) -> Host {
        let address = format!("me@127.0.0.1:{}", self.server.port);
        let host = Host {
            folder: folder.map(str::to_owned),
            ..Host::new(name.to_owned(), address.parse().unwrap())
        };
        let put = Change::Put(host.clone());
        self.hosts().change(|hosts| hosts.apply(put)).unwrap();
        host
    }

    pub async fn open(&self, cx: &mut TestAppContext) -> Fixture {
        let folder = self.folder.path();
        let again = self.again.iter().copied();
        let settings = Settings {
            known_hosts: KnownHosts::new(folder.join("known_hosts")),
            keys: vec![folder.join("id")],
            agent: Agent::None,
            times: Times {
                connect: Duration::from_secs(5),
                alive: Duration::from_millis(100),
                files: Duration::from_secs(30),
                again: again.map(Duration::from_millis).collect(),
            },
            vault: self.vault.clone(),
            way: Way::Any,
            credential: None,
            route: Route::default(),
            compression: false,
            ftp: None,
        };
        let mut kept = Kept::read(&self.files());
        // Tests of animations say so themselves.
        if !self.files().join("settings.json").exists() {
            kept.choices.animations = Motion::Off;
        }
        // Never the one of whoever runs the tests.
        kept.desktop = Some(self.folder.path().join("desktop"));
        let opened = Rc::new(RefCell::new(Vec::new()));
        let seen = opened.clone();
        cx.update(|cx| {
            cx.set_global(Opener(Rc::new(move |how, file, _| {
                seen.borrow_mut().push((how, file.to_owned()));
                Ok(())
            })));
        });
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Workspace::with_settings(Some(settings), kept, window, cx))
                })
            })
            .await
            .unwrap();
        cx.run_until_parked();
        Fixture {
            window,
            view,
            folder: self.folder.clone(),
            server: self.server.clone(),
            vault: self.vault.clone(),
            opened,
        }
    }
}

pub fn prepare(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        actions::init(cx);
    });
}

impl Fixture {
    pub async fn open(cx: &mut TestAppContext) -> Self {
        prepare(cx);
        Before::new().open(cx).await
    }

    /// With pauses of so many milliseconds after a loss.
    pub async fn with(again: &[u64], cx: &mut TestAppContext) -> Self {
        prepare(cx);
        let before = Before {
            again: again.to_vec(),
            ..Before::new()
        };
        before.open(cx).await
    }

    /// The server knows a key of ours, and we know the server.
    pub fn befriend(&self) {
        let key = new_key(Algorithm::Ed25519);
        let text = key.to_openssh(LineEnding::LF).unwrap();
        fs::write(self.folder.path().join("id"), text.as_bytes()).unwrap();
        self.server
            .rule(|rules| rules.keys = vec![key.public_key().clone()]);
        self.meet();
    }

    pub fn meet(&self) {
        KnownHosts::new(self.folder.path().join("known_hosts"))
            .remember("127.0.0.1", self.server.port, &self.server.key())
            .unwrap();
    }

    /// The same with another window of the program.
    pub fn beside(&self, window: AnyWindowHandle) -> Self {
        Self {
            window,
            view: self.view.clone(),
            folder: self.folder.clone(),
            server: self.server.clone(),
            vault: self.vault.clone(),
            opened: self.opened.clone(),
        }
    }

    pub fn in_window<T>(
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

    pub fn keys(&self, keys: &str, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(self.window, keys);
    }

    /// Down and up again: only then a button takes it for a click.
    pub fn presses(&self, key: &'static str, cx: &mut TestAppContext) {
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

    pub fn types(&self, text: &str, cx: &mut TestAppContext) {
        cx.simulate_input(self.window, text);
    }

    pub fn click(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) {
        let id = id.into();
        self.until(&format!("{id:?}"), cx, |cx| self.sees(id.clone(), cx));
        self.in_window(cx, |window, cx| window.click(id, cx));
    }

    pub fn sees(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
        self.in_window(cx, |window, _| window.try_find(id).is_some())
    }

    pub fn until(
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

    pub fn until_seen(&self, id: &'static str, cx: &mut TestAppContext) {
        self.until(id, cx, |cx| self.sees(id, cx));
    }

    /// Dialogs fade away on the clock of the test.
    pub fn let_time_pass(&self, cx: &mut TestAppContext) {
        for _ in 0..20 {
            cx.executor().advance_clock(Duration::from_millis(50));
            self.in_window(cx, |_, _| {});
        }
    }

    pub fn connect(&self, cx: &mut TestAppContext) {
        self.types(&format!("me@127.0.0.1:{}", self.server.port), cx);
        self.keys("enter", cx);
    }

    pub fn terminal(&self, cx: &mut TestAppContext) -> Entity<Terminal> {
        self.view
            .read_with(cx, |view, _| view.terminal().unwrap().clone())
    }

    pub fn state(&self, cx: &mut TestAppContext) -> State {
        self.terminal(cx)
            .read_with(cx, |terminal, _| terminal.state().clone())
    }

    pub fn rows(&self, cx: &mut TestAppContext) -> Vec<String> {
        let snapshot = self
            .terminal(cx)
            .read_with(cx, |terminal, _| terminal.snapshot());
        snapshot.rows.iter().map(Row::text).collect()
    }

    pub fn until_row(&self, wanted: &str, cx: &mut TestAppContext) {
        self.until(wanted, cx, |cx| {
            self.rows(cx).iter().any(|row| row.trim_end() == wanted)
        });
    }

    pub fn prompt(&self, cx: &mut TestAppContext) {
        self.until("the shell", cx, |cx| self.state(cx) == State::Runs);
        self.until("the prompt", cx, |cx| {
            let rows = self.rows(cx);
            let last = rows.iter().rev().find(|row| !row.is_empty());
            last.is_some_and(|row| row.trim_end() == "$")
        });
    }

    pub fn command(&self, text: &str, cx: &mut TestAppContext) {
        self.types(text, cx);
        self.keys("enter", cx);
    }

    pub fn count(&self, cx: &mut TestAppContext) -> usize {
        self.view.read_with(cx, |view, _| view.count())
    }

    /// What stands at the end of the wire.
    pub fn note(&self, cx: &mut TestAppContext) -> String {
        self.view
            .read_with(cx, |view, cx| view.note(cx).unwrap_or_default().to_string())
    }

    /// Scrolls by so many pixels where `id` is.
    #[allow(dead_code, reason = "not every test needs it")]
    pub fn scrolls(&self, id: impl Into<ElementId>, down: f32, cx: &mut TestAppContext) {
        let way = gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-down));
        let turn = gpui_kit::ScrollDelta::Pixels(way);
        self.in_window(cx, |window, cx| window.scroll(id, turn, cx));
        self.in_window(cx, |_, _| {});
    }

    pub fn change(&self, change: Change, cx: &mut TestAppContext) {
        let library = self.view.read_with(cx, |view, _| view.library().clone());
        library.update(cx, |library, cx| library.change(change, cx));
        cx.run_until_parked();
    }

    pub fn hosts(&self, cx: &mut TestAppContext) -> Hosts {
        self.view
            .read_with(cx, |view, cx| view.library().read(cx).hosts().clone())
    }

    /// Clears a field and types into it.
    pub fn fill(&self, id: &'static str, text: &str, cx: &mut TestAppContext) {
        self.click(id, cx);
        self.keys("ctrl-a", cx);
        self.keys("backspace", cx);
        self.types(text, cx);
    }

    pub fn right_click(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) {
        let id = id.into();
        self.in_window(cx, |window, cx| window.right_click(id, cx));
        self.let_time_pass(cx);
    }

    /// A line of a menu or a button, by what stands on it.
    pub fn click_label(&self, label: &str, cx: &mut TestAppContext) {
        self.until(label, cx, |cx| {
            self.in_window(cx, |window, _| window.try_find_by_label(label).is_some())
        });
        self.in_window(cx, |window, cx| {
            let found = window.try_find_by_label(label).unwrap();
            let place = found.bounds().center();
            window.drag(place, place, cx);
        });
    }

    /// In the order in which one reads.
    pub fn panes(&self, cx: &mut TestAppContext) -> Vec<Entity<Terminal>> {
        self.view.read_with(cx, |view, _| view.terminals())
    }

    pub fn pane(&self, cx: &mut TestAppContext) -> usize {
        let (all, active) = (self.panes(cx), self.terminal(cx));
        all.iter().position(|one| *one == active).unwrap()
    }

    pub fn text_of(&self, pane: usize, cx: &mut TestAppContext) -> String {
        let terminal = self.panes(cx).remove(pane);
        let snapshot = terminal.read_with(cx, |terminal, _| terminal.snapshot());
        let rows: Vec<_> = snapshot.rows.iter().map(Row::text).collect();
        rows.join("\n").trim_end().to_owned()
    }

    pub fn shells(&self, count: usize, cx: &mut TestAppContext) {
        self.until("the shells", cx, |cx| {
            let panes = self.panes(cx);
            let runs = |one: &Entity<Terminal>, cx: &mut TestAppContext| {
                one.read_with(cx, |one, _| *one.state() == State::Runs)
            };
            panes.len() == count && panes.iter().all(|one| runs(one, cx))
        });
        for pane in 0..count {
            self.until("a prompt", cx, |cx| self.text_of(pane, cx).ends_with('$'));
        }
    }

    pub fn resize(&self, width: f32, height: f32, cx: &mut TestAppContext) {
        let inside = VisualTestContext::from_window(self.window, cx);
        inside.simulate_resize(gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)));
        self.in_window(cx, |_, _| {});
    }
}
