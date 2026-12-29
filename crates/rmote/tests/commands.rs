//! Drives the real window with a shell that marks its commands.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::time::Duration;

use gpui_kit::TestAppContext;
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
