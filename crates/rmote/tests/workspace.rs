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
    AnyWindowHandle, App, AppContext as _, ClipboardItem, Entity, Modifiers, ScrollDelta,
    TestAppContext, Window, WindowOptions, point, px, size,
    test::{ClickOptions, TestWindowExt as _},
};
use rmote::{
    actions,
    terminal::{State, Terminal},
    theme,
    workspace::Workspace,
};
use rmote_core::Program;
use rmote_terminal::{Mouse, Row, Snapshot};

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
            .read_with(cx, |view, _| view.terminal().unwrap().clone())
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

    fn state(&self, cx: &mut TestAppContext) -> State {
        self.terminal(cx)
            .read_with(cx, |terminal, _| terminal.state().clone())
    }

    fn until_state(&self, cx: &mut TestAppContext, state: &State) {
        let start = Instant::now();
        while self.state(cx) != *state {
            assert!(start.elapsed() < PATIENCE, "still {:?}", self.state(cx));
            self.until(cx, "anything", |_| true);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn prompt(&self, cx: &mut TestAppContext) {
        self.until(cx, "the prompt", |rows| {
            rows.iter().any(|row| row.ends_with('>'))
        });
    }

    /// Acts on a freshly drawn window and waits for everything that follows.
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

    /// Clicks twice on the first word of the row with this text.
    fn double_click(&self, text: &str, modifiers: Modifiers, cx: &mut TestAppContext) {
        let line = self.rows(cx).iter().position(|row| row == text).unwrap();
        let down = theme::terminal_row_height(theme::letter_size(13)) * (line as f32 + 0.5);
        let place = point(theme::TERMINAL_EDGE + px(12.), theme::TERMINAL_TOP + down);
        let options = ClickOptions::new()
            .with_offset(place)
            .with_count(2)
            .with_modifiers(modifiers);
        self.in_window(cx, |window, cx| {
            window.click_with_options("terminal", options, cx)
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

#[gpui_kit::test]
async fn copy_puts_the_selection_into_the_clipboard(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    window.command("echo wonderful", cx);
    window.until(cx, "the word", |rows| {
        rows.iter().any(|row| row == "wonderful")
    });
    cx.write_to_clipboard(ClipboardItem::new_string("before".to_owned()));
    // Without a selection nothing changes.
    cx.simulate_keystrokes(window.window, "ctrl-shift-c");
    let copied = |cx: &mut TestAppContext| cx.read_from_clipboard().unwrap().text().unwrap();
    assert_eq!(copied(cx), "before");
    window.double_click("wonderful", Modifiers::default(), cx);
    cx.simulate_keystrokes(window.window, "ctrl-shift-c");
    assert_eq!(copied(cx), "wonderful");
}

#[gpui_kit::test]
async fn several_lines_are_asked_about_first(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    cx.write_to_clipboard(ClipboardItem::new_string("echo one\necho two\n".to_owned()));
    let is_asked =
        |cx: &mut TestAppContext| window.in_window(cx, |window, _| window.try_find("ok").is_some());

    cx.simulate_keystrokes(window.window, "ctrl-shift-v");
    assert!(is_asked(cx));
    window.in_window(cx, |window, cx| window.click("cancel", cx));
    assert!(!window.rows(cx).concat().contains("echo"));

    cx.simulate_keystrokes(window.window, "ctrl-shift-v");
    window.in_window(cx, |window, cx| window.click("ok", cx));
    window.until(cx, "both answers", |rows| {
        rows.iter().any(|row| row == "one") && rows.iter().any(|row| row == "two")
    });
    // And the keys belong to the terminal again.
    window.command("echo three", cx);
    window.until(cx, "the third", |rows| {
        rows.iter().any(|row| row == "three")
    });
}

#[gpui_kit::test]
async fn one_line_is_pasted_at_once(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    cx.write_to_clipboard(ClipboardItem::new_string("echo pasted".to_owned()));
    window.in_window(cx, |window, cx| window.right_click("terminal", cx));
    window.until(cx, "the text", |rows| {
        rows.iter().any(|row| row.ends_with(">echo pasted"))
    });
}

#[gpui_kit::test]
async fn the_mouse_belongs_to_a_program_that_wants_it(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    window.command("echo wonderful", cx);
    window.until(cx, "the word", |rows| {
        rows.iter().any(|row| row == "wonderful")
    });
    // As if the program had asked for the mouse. The console of Windows lets this through for Linux only.
    window.terminal(cx).update(cx, |terminal, cx| {
        terminal.look(|screen| screen.feed(b"\x1b[?1000h"), cx);
    });
    assert_eq!(window.snapshot(cx).modes.mouse, Mouse::Click);
    window.double_click("wonderful", Modifiers::default(), cx);
    assert_eq!(window.snapshot(cx).selection, []);
    window.double_click("wonderful", Modifiers::shift(), cx);
    assert_eq!(window.snapshot(cx).selection.len(), 1);
}

#[gpui_kit::test]
async fn the_past_can_be_looked_at(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    window.command("for /l %i in (1,1,200) do @echo line %i", cx);
    window.until(cx, "the last line", |rows| {
        rows.iter().any(|row| row == "line 200")
    });
    window.prompt(cx);
    let lines = usize::from(window.snapshot(cx).size.lines);
    cx.simulate_keystrokes(window.window, "shift-pageup");
    assert_eq!(window.snapshot(cx).offset, lines);
    let turn = |cx: &mut TestAppContext, lines| {
        let turn = ScrollDelta::Lines(point(0., lines));
        window.in_window(cx, |window, cx| window.scroll("terminal", turn, cx));
    };
    turn(cx, 3.);
    assert_eq!(window.snapshot(cx).offset, lines + 3);
    turn(cx, -1.);
    assert_eq!(window.snapshot(cx).offset, lines + 2);
    // What is typed can be seen.
    cx.simulate_input(window.window, "x");
    assert_eq!(window.snapshot(cx).offset, 0);
}

#[gpui_kit::test]
async fn text_is_found_and_escape_goes_back_to_the_program(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    window.command("for /l %i in (1,1,200) do @echo line %i", cx);
    window.until(cx, "the last line", |rows| {
        rows.iter().any(|row| row == "line 200")
    });
    window.prompt(cx);
    cx.simulate_keystrokes(window.window, "ctrl-shift-f");
    cx.simulate_input(window.window, "line 7");
    let found = |cx: &mut TestAppContext| {
        let snapshot = window.snapshot(cx);
        let (line, _) = snapshot.selection.first()?.clone();
        Some(snapshot.rows[usize::from(line)].text())
    };
    assert_eq!(found(cx).as_deref(), Some("line 79"));
    cx.simulate_keystrokes(window.window, "enter");
    assert_eq!(found(cx).as_deref(), Some("line 78"));
    cx.simulate_keystrokes(window.window, "shift-enter");
    assert_eq!(found(cx).as_deref(), Some("line 79"));
    cx.simulate_input(window.window, "x");
    assert_eq!(found(cx), None);
    let is_missing = window.in_window(cx, |window, _| window.try_find("nothing-found").is_some());
    assert!(is_missing);

    cx.simulate_keystrokes(window.window, "escape");
    window.command("echo back", cx);
    window.until(cx, "the answer", |rows| {
        rows.iter().any(|row| row == "back")
    });
}

#[gpui_kit::test]
async fn every_tab_has_its_own_shell(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    window.command("set WHO=first", cx);
    let count = |cx: &mut TestAppContext| window.view.read_with(cx, |view, _| view.count());
    window.in_window(cx, |window, cx| {
        window.dispatch_action(Box::new(actions::NewTab), cx);
    });
    assert_eq!(count(cx), 2);
    window.prompt(cx);
    // PowerShell, because that is what a new tab starts.
    window.command("\"[$env:WHO]\"", cx);
    window.until(cx, "nothing in there", |rows| {
        rows.iter().any(|row| row == "[]")
    });
    cx.simulate_keystrokes(window.window, "ctrl-tab");
    window.command("echo [%WHO%]", cx);
    window.until(cx, "its own name", |rows| {
        rows.iter().any(|row| row == "[first]")
    });
    cx.simulate_keystrokes(window.window, "ctrl-shift-tab");
    window.until(cx, "the other tab", |rows| {
        rows.iter().any(|row| row == "[]")
    });
}

#[gpui_kit::test]
async fn a_shell_that_ended_leaves_its_tab(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    window.command("echo before", cx);
    window.command("exit 3", cx);
    let ended = State::Ended { code: Some(3) };
    window.until_state(cx, &ended);
    assert!(window.rows(cx).iter().any(|row| row == "before"));
    // Resetting must not send the cursor back to the top.
    assert!(window.snapshot(cx).cursor.unwrap().line > 0);
    let says = |cx: &mut TestAppContext, id: &'static str| {
        window.in_window(cx, |window, _| window.try_find(id).is_some())
    };
    assert!(says(cx, "Ended with code 3"));
    // Other keys do nothing.
    cx.simulate_input(window.window, "x");
    assert_eq!(window.state(cx), ended);
    cx.simulate_keystrokes(window.window, "enter");
    assert_eq!(window.state(cx), State::Runs);
    assert!(!says(cx, "Ended with code 3"));
    window.prompt(cx);
    window.command("echo after", cx);
    window.until(cx, "the new shell", |rows| {
        rows.iter().any(|row| row == "after")
    });
}

#[gpui_kit::test]
async fn a_shell_that_did_not_start_says_why(cx: &mut TestAppContext) {
    let missing = Program {
        file: PathBuf::from("C:\\nowhere\\shell.exe"),
        ..cmd(&[])
    };
    let window = Fixture::open(missing, cx).await;
    let start = Instant::now();
    let reason = loop {
        window.until(cx, "anything", |_| true);
        if let State::NotStarted { reason } = window.state(cx) {
            break reason;
        }
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        reason.starts_with("Command Prompt did not start: "),
        "{reason}"
    );
    window.in_window(cx, |window, _| window.find("not started"));
}

#[gpui_kit::test]
async fn closing_a_tab_ends_its_program(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    let terminal = window.terminal(cx);
    let process = terminal.read_with(cx, |terminal, _| terminal.process().unwrap());
    drop(terminal);
    assert!(runs(process));
    cx.simulate_keystrokes(window.window, "ctrl-shift-w");
    let start = Instant::now();
    while runs(process) {
        assert!(start.elapsed() < PATIENCE, "{process} still runs");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[gpui_kit::test]
async fn closing_the_last_tab_leaves_the_window(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    window.in_window(cx, |window, cx| window.click("close 0", cx));
    let count = |cx: &mut TestAppContext| window.view.read_with(cx, |view, _| view.count());
    assert_eq!(count(cx), 0);
    window.in_window(cx, |window, cx| window.click("start PowerShell", cx));
    assert_eq!(count(cx), 1);
    window.prompt(cx);
    // The new one has the keys.
    window.command("'he' + 're'", cx);
    window.until(cx, "the answer", |rows| {
        rows.iter().any(|row| row == "here")
    });
}

fn runs(process: u32) -> bool {
    let list = std::process::Command::new("tasklist")
        .args(["/NH", "/FI", &format!("PID eq {process}")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&list.stdout).contains(&process.to_string())
}

/// Clicks into the middle of the window, so far from its top or bottom.
fn click_at(window: &Fixture, x: f32, y: f32, cx: &mut TestAppContext) {
    window.in_window(cx, |window, cx| {
        let height = window.viewport_size().height;
        let y = if y < 0. { height + px(y) } else { px(y) };
        for event in [
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                position: point(px(x), y),
                button: gpui_kit::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                position: point(px(x), y),
                button: gpui_kit::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
        ] {
            window.dispatch_event(event, cx);
        }
    });
}

#[gpui_kit::test]
async fn the_menu_leaves_the_keys_to_the_tab_in_sight(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    // Down twice is New Terminal Here.
    window.in_window(cx, |window, cx| window.within(0_usize).click("menu", cx));
    cx.simulate_keystrokes(window.window, "down down enter");
    assert_eq!(window.view.read_with(cx, |view, _| view.count()), 2);
    window.prompt(cx);
    window.command("'he' + 're'", cx);
    window.until(cx, "the answer", |rows| {
        rows.iter().any(|row| row == "here")
    });
    // And six times is Close Tab.
    window.in_window(cx, |window, cx| window.within(0_usize).click("menu", cx));
    cx.simulate_keystrokes(window.window, "down down down down down down enter");
    assert_eq!(window.view.read_with(cx, |view, _| view.count()), 1);
    window.command("echo again", cx);
    window.until(cx, "the first tab", |rows| {
        rows.iter().any(|row| row == "again")
    });
}

#[gpui_kit::test]
async fn a_click_beside_the_terminal_does_not_take_the_keys(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    // The status bar.
    click_at(&window, 300., -8., cx);
    window.command("echo here", cx);
    window.until(cx, "the answer", |rows| {
        rows.iter().any(|row| row == "here")
    });
    window.command("exit 3", cx);
    window.until_state(cx, &State::Ended { code: Some(3) });
    window.in_window(cx, |window, cx| window.click("Ended with code 3", cx));
    cx.simulate_keystrokes(window.window, "enter");
    assert_eq!(window.state(cx), State::Runs);
}

#[gpui_kit::test]
async fn many_tabs_leave_room_for_the_window_controls(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    for _ in 0..19 {
        window.in_window(cx, |window, cx| {
            window.dispatch_action(Box::new(actions::NewTab), cx);
        });
    }
    window.in_window(cx, |window, _| {
        let width = window.viewport_size().width;
        let controls = window.find("window-controls").bounds();
        assert!(controls.right() <= width, "{controls:?} in {width:?}");
        let more = window.find("shells").bounds();
        assert!(more.right() <= controls.left(), "{more:?}");
        // The new one is in sight.
        let last = window.find(("tab", 19_usize)).bounds();
        assert!(last.left() < more.left(), "{last:?}");
    });
}

#[gpui_kit::test]
async fn alt_f4_and_alt_space_belong_to_windows(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    for (keys, is_taken) in [("alt-f4", false), ("alt-space", false), ("alt-x", true)] {
        let keystroke = gpui_kit::Keystroke::parse(keys).unwrap();
        let taken = window.in_window(cx, |window, cx| {
            let event = gpui_kit::KeyDownEvent {
                keystroke,
                is_held: false,
                prefer_character_input: false,
            };
            let result = window.dispatch_event(gpui_kit::PlatformInput::KeyDown(event), cx);
            !result.propagate
        });
        assert_eq!(taken, is_taken, "{keys}");
    }
}

#[gpui_kit::test]
async fn selecting_ends_with_the_button(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    window.command("echo one two three", cx);
    window.until(cx, "the answer", |rows| {
        rows.iter().any(|row| row == "one two three")
    });
    let line = window
        .rows(cx)
        .iter()
        .position(|row| row == "one two three");
    let y = theme::TITLE_BAR_HEIGHT
        + theme::TERMINAL_TOP
        + theme::terminal_row_height(theme::letter_size(13)) * (line.unwrap() as f32 + 0.5);
    let place = |x: f32| point(px(x), y);
    window.in_window(cx, |window, cx| {
        let down = gpui_kit::MouseDownEvent {
            position: place(20.),
            button: gpui_kit::MouseButton::Left,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(gpui_kit::PlatformInput::MouseDown(down), cx);
        // The button went up elsewhere, for example over another tab.
        let moved = gpui_kit::MouseMoveEvent {
            position: place(80.),
            pressed_button: None,
            ..Default::default()
        };
        window.dispatch_event(gpui_kit::PlatformInput::MouseMove(moved), cx);
    });
    let selected = window.terminal(cx).update(cx, |terminal, cx| {
        terminal.look(|screen| screen.selected_text(), cx)
    });
    assert_eq!(selected, None);
}

#[gpui_kit::test]
async fn an_ended_program_leaves_nothing_behind(cx: &mut TestAppContext) {
    let window = Fixture::open(cmd(&[]), cx).await;
    window.prompt(cx);
    // As if it had said this and then ended, before anything else is seen: frame signs, insert mode, another colour, and half a picture.
    window.terminal(cx).update(cx, |terminal, cx| {
        terminal.look(
            |screen| {
                screen.feed(b"\x1b(0\x1b[4h\x1b]4;1;#00ff00\x07\x1b[?2026h\x1b[?1003hpanic: boom")
            },
            cx,
        );
    });
    window.command("exit", cx);
    window.until_state(cx, &State::Ended { code: Some(0) });
    let modes = window
        .terminal(cx)
        .read_with(cx, |terminal, _| terminal.modes());
    assert_eq!(modes.mouse, Mouse::Off);
    cx.simulate_keystrokes(window.window, "enter");
    window.prompt(cx);
    window.command("echo hello", cx);
    window.until(cx, "plain letters", |rows| {
        rows.iter().any(|row| row == "hello")
    });
}
