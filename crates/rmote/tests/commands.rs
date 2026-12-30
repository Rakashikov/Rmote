//! Drives the real window with a shell that marks its commands.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::time::Duration;

use gpui_kit::{
    Action, Modifiers, MouseMoveEvent, PlatformInput, TestAppContext, component::WindowExt as _,
    point, px, test::TestWindowExt as _,
};
use rmote::{
    actions::{CopyCommand, Duplicate},
    terminal::{Finished, TerminalEvent},
};
use rmote_core::{Change, Done, History, Host, Store};
use rmote_terminal::{Block, BlockState};
use window::{Before, Fixture, prepare};

const BASH: &str = "/bin/bash\nGNU bash, version 5.2.21(1)-release (x86_64-pc-linux-gnu)\n";

impl Fixture {
    /// The timers of the program run on the clock of the test.
    fn until_so(
        &self,
        what: &str,
        cx: &mut TestAppContext,
        is_so: impl Fn(&mut TestAppContext) -> bool,
    ) {
        self.until(what, cx, |cx| {
            cx.executor().advance_clock(Duration::from_millis(20));
            is_so(cx)
        });
    }

    fn knows_commands(&self, cx: &mut TestAppContext) -> bool {
        let terminal = self.terminal(cx);
        terminal.read_with(cx, |terminal, _| terminal.knows_commands())
    }

    fn blocks(&self, cx: &mut TestAppContext) -> Vec<Block> {
        let terminal = self.terminal(cx);
        terminal.update(cx, |terminal, cx| {
            terminal.look(|screen| screen.blocks().to_vec(), cx)
        })
    }

    /// Lets everything happen that happens after a while.
    fn rest(&self, cx: &mut TestAppContext) {
        for _ in 0..40 {
            cx.executor().advance_clock(Duration::from_millis(100));
            self.in_window(cx, |_, _| {});
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Puts the mouse on a row of the terminal, near the left.
    fn hover_row(&self, row: u16, cx: &mut TestAppContext) {
        self.in_window(cx, |window, cx| {
            let terminal = window.find("terminal").bounds();
            // The text begins 12 pixels below the edge, and a row is between 15 and 25 high.
            let position = terminal.origin + point(px(60.), px(20. + 20. * f32::from(row)));
            let moved = MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::default(),
            };
            window.dispatch_event(PlatformInput::MouseMove(moved), cx);
        });
        for _ in 0..3 {
            self.in_window(cx, |_, _| {});
        }
    }

    fn acts(&self, action: impl Action, cx: &mut TestAppContext) {
        self.in_window(cx, |window, cx| {
            window.dispatch_action(Box::new(action), cx);
        });
        self.let_time_pass(cx);
    }

    fn text(&self, cx: &mut TestAppContext) -> String {
        self.rows(cx).join("\n").trim_end().to_owned()
    }
}

async fn open(cx: &mut TestAppContext) -> Fixture {
    prepare(cx);
    let window = Before::new().open(cx).await;
    window.befriend();
    window.server.rule(|rules| rules.shell = Some(BASH));
    window
}

/// Without the greeting, so that every row is known.
fn quiet(cx: &mut TestAppContext) {
    cx.update(|cx| {
        rmote::settings::change(cx, |choices| choices.greets = false);
    });
}

/// The rows that are selected.
fn selected(window: &Fixture, cx: &mut TestAppContext) -> Vec<String> {
    let terminal = window.terminal(cx);
    terminal.read_with(cx, |terminal, _| {
        let snapshot = terminal.snapshot();
        let rows = snapshot.selection.iter();
        rows.map(|(row, _)| {
            snapshot.rows[usize::from(*row)]
                .text()
                .trim_end()
                .to_owned()
        })
        .collect()
    })
}

#[gpui_kit::test]
async fn the_bar_looks_in_one_command_when_asked(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    before.server.rule(|rules| rules.shell = Some(BASH));
    let window = before.open(cx).await;
    window.befriend();
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.greets = false));
    window.connect(cx);
    window.until_so("the marks", cx, |cx| window.knows_commands(cx));
    for text in ["echo needle one", "echo needle two"] {
        window.command(text, cx);
        window.rest(cx);
    }
    window.hover_row(1, cx);
    window.keys("ctrl-shift-f", cx);
    window.let_time_pass(cx);
    window.types("needle", cx);
    assert_eq!(selected(&window, cx), ["needle two"], "everywhere at first");
    window.click("in one command", cx);
    assert_eq!(selected(&window, cx), ["needle one"]);
    window.keys("enter", cx);
    assert_eq!(selected(&window, cx), ["$ echo needle one"]);
    window.keys("enter", cx);
    assert_eq!(selected(&window, cx), ["needle one"]);
    window.click("in one command", cx);
    assert_eq!(selected(&window, cx), ["needle two"]);
}

#[gpui_kit::test]
async fn a_shell_marks_its_commands_unseen(cx: &mut TestAppContext) {
    let window = open(cx).await;
    quiet(cx);
    window.connect(cx);
    window.until_so("the marks", cx, |cx| window.knows_commands(cx));
    assert_eq!(window.text(cx), "$");
    window.command("echo one", cx);
    window.until_so("the block", cx, |cx| {
        window
            .blocks(cx)
            .first()
            .is_some_and(|block| block.end.is_some())
    });
    window.command("fail 3", cx);
    window.until_so("the other block", cx, |cx| {
        window
            .blocks(cx)
            .get(1)
            .is_some_and(|block| block.end.is_some())
    });
    let blocks = window.blocks(cx);
    assert_eq!(blocks[0].command, "echo one");
    assert_eq!(blocks[1].state, BlockState::Failed(3));
    assert_eq!(window.text(cx), "$ echo one\none\n$ fail 3\n$");
}

#[gpui_kit::test]
async fn what_is_typed_meanwhile_follows_in_order(cx: &mut TestAppContext) {
    let window = open(cx).await;
    quiet(cx);
    window
        .server
        .rule(|rules| rules.thinks = Duration::from_millis(400));
    window.connect(cx);
    // The line is on its way, and the answer is not there yet.
    window.until_so("the line", cx, |_| window.server.hooks() == 1);
    window.command("echo one", cx);
    window.types("echo t", cx);
    window.until_so("the marks", cx, |cx| window.knows_commands(cx));
    window.types("wo", cx);
    window.until_so("the end", cx, |cx| window.text(cx).ends_with("$ echo two"));
    assert_eq!(window.text(cx), "$ echo one\none\n$ echo two");
    assert_eq!(window.blocks(cx)[0].command, "echo one");
}

#[gpui_kit::test]
async fn other_questions_get_no_hidden_line(cx: &mut TestAppContext) {
    let window = open(cx).await;
    for prompt in ["New password: ", "Choose 1-3> "] {
        window.server.rule(|rules| rules.prompt = prompt);
        window.connect(cx);
        window.until_so("the question", cx, |cx| {
            window.text(cx).ends_with(prompt.trim_end())
        });
        window.rest(cx);
        assert_eq!(window.server.hooks(), 0, "{prompt}");
        assert!(!window.knows_commands(cx));
        window.keys("ctrl-shift-n", cx);
    }
}

#[gpui_kit::test]
async fn a_command_instead_of_a_shell_is_left_alone(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    web.options.ssh.command = Some("top".to_owned());
    let put = rmote_core::Change::Put(web.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    let window = before.open(cx).await;
    window.befriend();
    window.server.rule(|rules| rules.shell = Some(BASH));
    window.connect(cx);
    window.until("the command", cx, |_| window.server.commands() == ["top"]);
    window.rest(cx);
    assert_eq!(window.server.questions(), 0);
}

#[gpui_kit::test]
async fn a_shell_that_does_not_mark_is_shown_as_it_is(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.server.rule(|rules| rules.ignores_hooks = true);
    window.connect(cx);
    window.until_so("the line", cx, |_| window.server.hooks() == 1);
    std::thread::sleep(Duration::from_secs(3));
    window.until_so("everything", cx, |cx| {
        window.text(cx).contains("__rmote_ended")
    });
    assert!(!window.knows_commands(cx));
    window.command("echo one", cx);
    window.until_row("one", cx);
    assert_eq!(window.server.hooks(), 1);
}

#[gpui_kit::test]
async fn a_reconnected_shell_is_marked_again(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.connect(cx);
    window.until_so("the marks", cx, |cx| window.knows_commands(cx));
    window.command("echo one", cx);
    window.until_so("the block", cx, |cx| window.blocks(cx).len() == 1);
    window.server.hang_up();
    window.until_so("the second line", cx, |_| window.server.hooks() == 2);
    window.until_so("the marks", cx, |cx| window.knows_commands(cx));
    window.command("echo two", cx);
    window.until_so("both blocks", cx, |cx| {
        let commands: Vec<_> = window
            .blocks(cx)
            .iter()
            .map(|it| it.command.clone())
            .collect();
        commands == ["echo one", "echo two"]
    });
}

#[gpui_kit::test]
async fn marks_can_be_switched_off(cx: &mut TestAppContext) {
    let window = open(cx).await;
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.marks = false));
    window.connect(cx);
    window.prompt(cx);
    window.rest(cx);
    assert_eq!((window.server.questions(), window.server.hooks()), (0, 0));
    // The user can still want it here.
    let terminal = window.terminal(cx);
    terminal.update(cx, |terminal, _| terminal.hook_here());
    window.until_so("the marks", cx, |cx| window.knows_commands(cx));
}

#[gpui_kit::test]
async fn a_server_can_go_without_marks(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    web.options.terminal.marks = Some(false);
    let window = before.open(cx).await;
    window.befriend();
    window.server.rule(|rules| rules.shell = Some(BASH));
    window.change(Change::Put(web.clone()), cx);
    let written = std::fs::read_to_string(before.files().join("hosts.json")).unwrap();
    assert!(written.contains(r#""marks":false"#) || written.contains(r#""marks": false"#));
    window.connect(cx);
    window.prompt(cx);
    window.rest(cx);
    assert!(!window.knows_commands(cx));
    assert_eq!(window.server.hooks(), 0);
}

#[gpui_kit::test]
async fn clearing_asks_and_empties_every_file(cx: &mut TestAppContext) {
    let (before, web, window) = listed(cx).await;
    window.runs("echo one", cx);
    // One that no terminal has asked for since the start.
    let other = before.files().join("history").join("77.json");
    let mut history = History::default();
    history.add(Done {
        command: "uptime".to_owned(),
        ..Done::default()
    });
    Store::new(other.clone()).replace(&history).unwrap();
    window.keys("ctrl-,", cx);
    window.let_time_pass(cx);
    window.click("Terminal", cx);
    window.let_time_pass(cx);
    window.scrolls("letters", 340., cx);
    let count = |cx: &mut TestAppContext| {
        let counted = cx.update(|cx| rmote::remembering::count(cx));
        cx.foreground_executor().block_test(counted)
    };
    assert_eq!((count(cx).commands, count(cx).places), (2, 2));
    window.click("clear history", cx);
    window.let_time_pass(cx);
    window.keys("enter", cx);
    window.let_time_pass(cx);
    assert!(other.exists(), "a key alone deletes nothing");
    window.click("clear history", cx);
    window.let_time_pass(cx);
    window.click_label("Forget", cx);
    window.until_so("the end of them", cx, |_| !other.exists());
    window.until_so("the end of the others", cx, |_| {
        on_disk(&before, &web).is_empty()
    });
    assert_eq!(window.remembers(cx), [""; 0]);
    assert_eq!(count(cx).commands, 0);
}

/// Two commands are over, and the shell waits for the next one.
async fn answered(cx: &mut TestAppContext) -> Fixture {
    let window = open(cx).await;
    quiet(cx);
    window.connect(cx);
    window.until_so("the marks", cx, |cx| window.knows_commands(cx));
    for (ix, command) in ["echo one", "fail 3"].into_iter().enumerate() {
        window.command(command, cx);
        window.until_so("the block", cx, |cx| {
            let blocks = window.blocks(cx);
            blocks.get(ix).is_some_and(|block| block.end.is_some())
        });
    }
    window.until_so("the prompt", cx, |cx| window.text(cx).ends_with("\n$"));
    window
}

fn clipboard(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui_kit::test]
async fn the_output_is_copied_without_the_prompt(cx: &mut TestAppContext) {
    let window = answered(cx).await;
    window.acts(CopyCommand, cx);
    assert_eq!(clipboard(cx).as_deref(), Some("fail 3"));
    window.hover_row(0, cx);
    assert!(window.sees("block buttons", cx));
    window.click("copy output", cx);
    assert_eq!(clipboard(cx).as_deref().map(str::trim_end), Some("one"));
    window.hover_row(0, cx);
    window.click("copy command", cx);
    assert_eq!(clipboard(cx).as_deref(), Some("echo one"));
}

#[gpui_kit::test]
async fn repeating_types_but_does_not_run(cx: &mut TestAppContext) {
    let window = answered(cx).await;
    window.hover_row(0, cx);
    window.click("repeat command", cx);
    window.until_so("the command", cx, |cx| {
        window.text(cx).ends_with("\n$ echo one")
    });
    window.rest(cx);
    assert_eq!(window.blocks(cx).len(), 2);
    window.keys("enter", cx);
    window.until_so("the third block", cx, |cx| window.blocks(cx).len() == 3);
}

#[gpui_kit::test]
async fn an_output_is_hidden_and_shown_again(cx: &mut TestAppContext) {
    let window = answered(cx).await;
    window.hover_row(0, cx);
    window.click("fold output", cx);
    assert_eq!(window.text(cx), "$ echo one\n$ fail 3\n$");
    window.hover_row(0, cx);
    window.click("fold output", cx);
    assert_eq!(window.text(cx), "$ echo one\none\n$ fail 3\n$");
}

#[gpui_kit::test]
async fn keys_go_from_command_to_command(cx: &mut TestAppContext) {
    let window = answered(cx).await;
    for _ in 0..30 {
        let before = window.blocks(cx).len();
        window.command("echo more", cx);
        window.until_so("the block", cx, |cx| {
            let blocks = window.blocks(cx);
            blocks.len() > before && blocks.iter().all(|block| block.end.is_some())
        });
    }
    let offset = |cx: &mut TestAppContext| {
        let terminal = window.terminal(cx);
        terminal.read_with(cx, |terminal, _| terminal.snapshot().offset)
    };
    window.keys("ctrl-shift-up", cx);
    let one = offset(cx);
    assert!(one > 0);
    window.keys("ctrl-shift-up", cx);
    assert!(offset(cx) > one);
    assert!(window.rows(cx)[0].starts_with("$ "));
    window.keys("ctrl-shift-down", cx);
    assert_eq!(offset(cx), one);
    for _ in 0..40 {
        window.keys("ctrl-shift-down", cx);
    }
    assert_eq!(offset(cx), 0);
}

#[gpui_kit::test]
async fn a_long_command_out_of_sight_is_told_once(cx: &mut TestAppContext) {
    let window = answered(cx).await;
    let terminal = window.terminal(cx);
    let ends = |seconds: u64, code: i32, cx: &mut TestAppContext| {
        let finished = Finished {
            command: "make all".to_owned(),
            folder: None,
            code: Some(code),
            lasted: Duration::from_secs(seconds),
        };
        terminal.update(cx, |_, cx| cx.emit(TerminalEvent::Finished(finished)));
        window.in_window(cx, |_, _| {});
    };
    let notes =
        |cx: &mut TestAppContext| window.in_window(cx, |window, cx| window.notifications(cx).len());
    // The user has seen it.
    window.in_window(cx, |window, _| window.activate_window());
    ends(20, 0, cx);
    assert_eq!(notes(cx), 0);
    window.acts(Duplicate, cx);
    assert_eq!(window.count(cx), 2);
    // Too short to have gone away for.
    ends(3, 0, cx);
    assert_eq!(notes(cx), 0);
    assert!(!window.sees(("tab news", 0_usize), cx));
    ends(20, 2, cx);
    assert_eq!(notes(cx), 1);
    assert!(window.sees(("tab news", 0_usize), cx));
    window.keys("ctrl-shift-tab", cx);
    assert!(!window.sees(("tab news", 0_usize), cx));
}

/// With a server in the list, whose commands stay.
async fn listed(cx: &mut TestAppContext) -> (Before, Host, Fixture) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let window = again(&before, cx).await;
    (before, web, window)
}

async fn again(before: &Before, cx: &mut TestAppContext) -> Fixture {
    let window = before.open(cx).await;
    window.befriend();
    window.server.rule(|rules| rules.shell = Some(BASH));
    quiet(cx);
    window.connect(cx);
    window.until_so("the marks", cx, |cx| window.knows_commands(cx));
    window
}

fn on_disk(before: &Before, host: &Host) -> Vec<String> {
    let path = before.files().join(format!("history/{}.json", host.id));
    let history = Store::<History>::new(path).read().unwrap_or_default();
    let all = history.done().iter();
    all.map(|done| done.command.clone()).collect()
}

impl Fixture {
    fn runs(&self, command: &str, cx: &mut TestAppContext) {
        let before = self.blocks(cx).len();
        self.command(command, cx);
        self.until_so("the block", cx, |cx| {
            let blocks = self.blocks(cx);
            blocks.len() > before && blocks.iter().all(|block| block.end.is_some())
        });
    }

    fn remembers(&self, cx: &mut TestAppContext) -> Vec<String> {
        let terminal = self.terminal(cx);
        let remembered = terminal.update(cx, |terminal, cx| terminal.remembered(cx));
        remembered.read_with(cx, |remembered, _| {
            let all = remembered.history().done().iter();
            all.map(|done| done.command.clone()).collect()
        })
    }
}

#[gpui_kit::test]
async fn the_commands_of_a_server_stay(cx: &mut TestAppContext) {
    let (before, web, window) = listed(cx).await;
    window.runs("echo one", cx);
    window.runs(" echo hidden", cx);
    window.runs("echo password=hunter2", cx);
    window.runs("fail 3", cx);
    window.until_so("the commands", cx, |cx| window.remembers(cx).len() == 2);
    assert_eq!(window.remembers(cx), ["echo one", "fail 3"]);
    window.until_so("the file", cx, |_| on_disk(&before, &web).len() == 2);
    // Another window has written one meanwhile.
    let path = before.files().join(format!("history/{}.json", web.id));
    let store = Store::<History>::new(path);
    let other = Done {
        command: "echo other".to_owned(),
        ..Done::default()
    };
    store.change(|history| history.add(other)).unwrap();
    window.runs("echo two", cx);
    window.until_so("both", cx, |_| on_disk(&before, &web).len() == 4);
    window.until_so("the other one", cx, |cx| window.remembers(cx).len() == 4);
    let kept = std::fs::read_to_string(before.files().join(format!("history/{}.json", web.id)));
    assert!(!kept.unwrap().contains("hunter2"));
}

#[gpui_kit::test]
async fn the_last_command_is_written_when_the_window_closes(cx: &mut TestAppContext) {
    let (before, web, window) = listed(cx).await;
    window.runs("echo last", cx);
    window.until_so("the command", cx, |cx| window.remembers(cx).len() == 1);
    window.in_window(cx, |window, _| window.remove_window());
    drop(window);
    // What nobody holds any more is let go after an update.
    cx.update(|_| {});
    cx.run_until_parked();
    assert_eq!(on_disk(&before, &web), ["echo last"]);
}

#[gpui_kit::test]
async fn a_deleted_server_takes_its_history_along(cx: &mut TestAppContext) {
    let (before, web, window) = listed(cx).await;
    window.runs("echo one", cx);
    window.until_so("the file", cx, |_| on_disk(&before, &web).len() == 1);
    window.change(Change::Remove(web.id), cx);
    let path = before.files().join(format!("history/{}.json", web.id));
    window.until_so("the end of the file", cx, |_| !path.exists());
    window.runs("echo two", cx);
    window.rest(cx);
    assert!(!path.exists());
}

#[gpui_kit::test]
async fn nothing_is_kept_when_switched_off(cx: &mut TestAppContext) {
    let (before, web, window) = listed(cx).await;
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.remembers = false));
    window.runs("echo one", cx);
    window.rest(cx);
    assert!(window.remembers(cx).is_empty());
    assert!(on_disk(&before, &web).is_empty());
}

#[gpui_kit::test]
async fn the_file_of_a_newer_rmote_stays(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let path = before.files().join(format!("history/{}.json", web.id));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let newer = "{\"version\": 9, \"other\": 1}";
    std::fs::write(&path, newer).unwrap();
    let window = again(&before, cx).await;
    window.runs("echo one", cx);
    window.rest(cx);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    // It still helps as long as the window is open.
    assert_eq!(window.remembers(cx), ["echo one"]);
}

impl Fixture {
    /// With what is only suggested.
    fn drawn(&self, cx: &mut TestAppContext) -> Option<String> {
        self.view.read_with(cx, |view, cx| view.suggested(cx))
    }

    fn pauses(&self, cx: &mut TestAppContext) {
        self.in_window(cx, |_, _| {});
        cx.executor().advance_clock(Duration::from_millis(600));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
async fn the_ghost_waits_for_a_pause_and_does_not_flicker(cx: &mut TestAppContext) {
    let (_before, _web, window) = listed(cx).await;
    window.runs("echo one two", cx);
    window.until_so("the command", cx, |cx| window.remembers(cx).len() == 1);
    window.types("ec", cx);
    window.until_row("$ ec", cx);
    assert_eq!(window.drawn(cx), None);
    window.pauses(cx);
    assert_eq!(window.drawn(cx).as_deref(), Some("ho one two"));
    window.types("h", cx);
    window.until_row("$ ech", cx);
    assert_eq!(window.drawn(cx).as_deref(), Some("o one two"));
    window.types("x", cx);
    assert_eq!(window.drawn(cx), None);
}

#[gpui_kit::test]
async fn the_right_arrow_takes_it_and_elsewhere_moves(cx: &mut TestAppContext) {
    let (_before, _web, window) = listed(cx).await;
    window.runs("echo one two", cx);
    window.until_so("the command", cx, |cx| window.remembers(cx).len() == 1);
    window.types("ec", cx);
    window.until_row("$ ec", cx);
    window.pauses(cx);
    window.keys("ctrl-right", cx);
    window.until_row("$ echo", cx);
    window.keys("right", cx);
    window.until_row("$ echo one two", cx);
    assert_eq!(window.blocks(cx).len(), 1, "nothing runs");
    window.keys("enter", cx);
    window.until_so("the second block", cx, |cx| window.blocks(cx).len() == 2);
    // Without anything to take the key belongs to the shell.
    let column = |cx: &mut TestAppContext| {
        let terminal = window.terminal(cx);
        terminal.read_with(cx, |terminal, _| {
            terminal.snapshot().cursor.map(|cursor| cursor.column)
        })
    };
    window.until_so("the prompt", cx, |cx| column(cx) == Some(2));
    window.keys("right", cx);
    window.until_so("the arrow", cx, |cx| column(cx) == Some(3));
}

#[gpui_kit::test]
async fn suggestions_can_be_switched_off(cx: &mut TestAppContext) {
    let (_before, _web, window) = listed(cx).await;
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.suggests = false));
    window.runs("echo one two", cx);
    window.types("ec", cx);
    window.until_row("$ ec", cx);
    window.pauses(cx);
    assert_eq!(window.drawn(cx), None);
}

#[gpui_kit::test]
async fn the_window_finds_by_any_part(cx: &mut TestAppContext) {
    let (_before, _web, window) = listed(cx).await;
    for command in ["echo one two", "echo three", "fail 3"] {
        window.runs(command, cx);
    }
    window.until_so("the commands", cx, |cx| window.remembers(cx).len() == 3);
    window.keys("ctrl-shift-r", cx);
    window.until_seen("command history", cx);
    assert!(window.sees(("command", 1_usize), cx));
    assert!(!window.sees(("command", 2_usize), cx), "one has failed");
    window.click("only what worked", cx);
    assert!(window.sees(("command", 2_usize), cx));
    window.types("two ECHO", cx);
    assert!(window.sees(("command", 0_usize), cx));
    assert!(!window.sees(("command", 1_usize), cx));
    window.types("x", cx);
    assert!(window.sees("no such command", cx));
}

#[gpui_kit::test]
async fn enter_inserts_and_ctrl_enter_runs(cx: &mut TestAppContext) {
    let (_before, _web, window) = listed(cx).await;
    window.runs("echo one", cx);
    window.runs("echo two", cx);
    window.until_so("the commands", cx, |cx| window.remembers(cx).len() == 2);
    window.keys("ctrl-shift-r", cx);
    window.until_seen("command history", cx);
    window.keys("down enter", cx);
    window.until_so("the command", cx, |cx| {
        window.text(cx).ends_with("$ echo one")
    });
    window.rest(cx);
    assert_eq!(window.blocks(cx).len(), 2);
    window.keys("enter", cx);
    window.until_so("the third", cx, |cx| window.blocks(cx).len() == 3);
    window.keys("ctrl-shift-r", cx);
    window.until_seen("command history", cx);
    window.keys("down ctrl-enter", cx);
    window.until_so("the fourth", cx, |cx| window.blocks(cx).len() == 4);
    assert_eq!(window.blocks(cx)[3].command, "echo two");
}

#[gpui_kit::test]
async fn a_forgotten_command_is_gone_from_the_file(cx: &mut TestAppContext) {
    let (before, web, window) = listed(cx).await;
    window.runs("echo one", cx);
    window.runs("echo two", cx);
    window.until_so("the file", cx, |_| on_disk(&before, &web).len() == 2);
    window.keys("ctrl-shift-r", cx);
    window.until_seen("command history", cx);
    window.keys("delete", cx);
    window.until_so("the file", cx, |_| on_disk(&before, &web) == ["echo one"]);
    assert!(!window.sees(("command", 1_usize), cx));
}

#[gpui_kit::test]
async fn several_lines_ask_before_they_run(cx: &mut TestAppContext) {
    let (_before, _web, window) = listed(cx).await;
    let terminal = window.terminal(cx);
    let remembered = terminal.update(cx, |terminal, cx| terminal.remembered(cx));
    let several = Done {
        command: "echo one\necho two".to_owned(),
        ..Done::default()
    };
    remembered.update(cx, |remembered, cx| remembered.add(several, cx));
    window.keys("ctrl-shift-r", cx);
    window.until_seen("command history", cx);
    window.keys("ctrl-enter", cx);
    window.until_seen("pasted", cx);
    window.rest(cx);
    assert!(window.blocks(cx).is_empty());
    window.click_label("Run", cx);
    window.until_so("both", cx, |cx| window.blocks(cx).len() == 2);
}

#[gpui_kit::test]
async fn nothing_is_typed_into_a_program(cx: &mut TestAppContext) {
    let (_before, _web, window) = listed(cx).await;
    window.runs("echo one", cx);
    window.until_so("the command", cx, |cx| window.remembers(cx).len() == 1);
    let terminal = window.terminal(cx);
    // Such as vim.
    let begin = b"\x1b[?1049h".to_vec();
    terminal.update(cx, |terminal, cx| terminal.send(begin, cx));
    window.until_so("the other screen", cx, |cx| window.text(cx).is_empty());
    window.keys("ctrl-shift-r", cx);
    window.until_seen("command history", cx);
    window.keys("enter", cx);
    terminal.update(cx, |terminal, _| terminal.hook_here());
    window.rest(cx);
    assert_eq!(window.text(cx), "");
}
