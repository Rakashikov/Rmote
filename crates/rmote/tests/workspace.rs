//! Drives the real window without a screen, with real shells of Windows.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Entity, TestAppContext, WindowOptions, px, size,
    test::TestWindowExt as _,
};
use rmote::{actions, terminal::Terminal, theme, workspace::Workspace};
use rmote_core::Program;
use rmote_terminal::{Row, Snapshot};

const PATIENCE: Duration = Duration::from_secs(10);

struct Fixture {
    window: AnyWindowHandle,
    view: Entity<Workspace>,
}

fn cmd(args: &[&str]) -> Program {
    Program {
        name: "Command Prompt".to_owned(),
        file: PathBuf::from("cmd.exe"),
        args: args.iter().map(ToString::to_string).collect(),
    }
}

impl Fixture {
    async fn open(program: Program, cx: &mut TestAppContext) -> Self {
        // Shells run on real threads: the test waits for them instead of failing.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            actions::init(cx);
        });
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Workspace::new([program], window, cx))
                })
            })
            .await
            .unwrap();
        cx.run_until_parked();
        Self { window, view }
    }

    fn terminal(&self, cx: &mut TestAppContext) -> Entity<Terminal> {
        self.view
            .read_with(cx, |view, cx| view.terminal(cx).unwrap())
    }

    fn snapshot(&self, cx: &mut TestAppContext) -> Snapshot {
        self.terminal(cx)
            .read_with(cx, |terminal, _| terminal.snapshot())
    }

    fn rows(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.snapshot(cx).rows.iter().map(Row::text).collect()
    }

    /// Waits until the screen is as it should be.
    fn until(&self, cx: &mut TestAppContext, what: &str, is_so: impl Fn(&[String]) -> bool) {
        let start = Instant::now();
        loop {
            // A frame, as the screen would ask for one.
            cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            cx.run_until_parked();
            let rows = self.rows(cx);
            if is_so(&rows) {
                return;
            }
            assert!(start.elapsed() < PATIENCE, "{what} did not come: {rows:#?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn prompt(&self, cx: &mut TestAppContext) {
        self.until(cx, "the prompt", |rows| {
            rows.iter().any(|row| row.ends_with('>'))
        });
    }

    fn command(&self, text: &str, cx: &mut TestAppContext) {
        cx.simulate_input(self.window, text);
        cx.simulate_keystrokes(self.window, "enter");
    }
}

#[gpui_kit::test]
async fn what_is_typed_shows_up(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    window.command("echo привет", cx);
    window.until(cx, "the greeting", |rows| {
        rows.iter().any(|row| row == "привет")
    });
}

#[gpui_kit::test]
async fn the_program_knows_the_size(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    let before = window.snapshot(cx).size;
    cx.simulate_window_resize(window.window, size(px(700.), px(420.)));
    window.until(cx, "the smaller screen", |rows| {
        rows.len() < usize::from(before.lines)
    });
    let columns = window.snapshot(cx).size.columns;
    assert!(columns < before.columns);
    window.command("mode con", cx);
    window.until(cx, "the size", |rows| {
        rows.iter().any(|row| row.ends_with(&format!(" {columns}")))
    });
}

#[gpui_kit::test]
async fn tab_and_escape_belong_to_the_program(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    // Escape takes back what was typed, Tab completes a name. Then letters still arrive.
    cx.simulate_input(window.window, "wrong");
    window.until(cx, "the word", |rows| {
        rows.iter().any(|row| row.ends_with("wrong"))
    });
    cx.simulate_keystrokes(window.window, "escape");
    window.prompt(cx);
    cx.simulate_input(window.window, "echo \\Windows\\explor");
    cx.simulate_keystrokes(window.window, "tab");
    window.until(cx, "the completed name", |rows| {
        rows.concat().contains("\\explorer.exe")
    });
    cx.simulate_keystrokes(window.window, "escape");
    window.command("echo here", cx);
    window.until(cx, "the answer", |rows| {
        rows.iter().any(|row| row == "here")
    });
}
