//! Types into several terminals at once.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use gpui_kit::{ClipboardItem, TestAppContext, component::WindowExt as _};
use rmote::actions::{SplitDown, SplitRight};
use window::{Before, Fixture, prepare};

impl Fixture {
    fn acts(&self, action: impl gpui_kit::Action, cx: &mut TestAppContext) {
        self.in_window(cx, |window, cx| {
            window.dispatch_action(Box::new(action), cx);
        });
        self.let_time_pass(cx);
    }

    fn together(&self, cx: &mut TestAppContext) -> usize {
        self.view.read_with(cx, |view, cx| view.together(cx).len())
    }

    /// The ends of the texts in all panes.
    fn ends(&self, cx: &mut TestAppContext) -> Vec<String> {
        let count = self.panes(cx).len();
        let last = |pane| {
            let text = self.text_of(pane, cx);
            text.lines().last().unwrap_or_default().to_owned()
        };
        (0..count).map(last).collect()
    }

    fn until_ends(&self, wanted: &[&str], cx: &mut TestAppContext) {
        self.until(&format!("{wanted:?}"), cx, |cx| self.ends(cx) == wanted);
    }

    /// As if the program in it had printed this.
    fn prints(&self, pane: usize, text: &str, cx: &mut TestAppContext) {
        let terminal = self.panes(cx).remove(pane);
        terminal.update(cx, |terminal, cx| {
            terminal.look(|screen| screen.feed(text.as_bytes()), cx);
        });
        self.in_window(cx, |_, _| {});
    }

    /// What has nowhere to go shows itself only after a while.
    fn settle(&self, cx: &mut TestAppContext) {
        for _ in 0..12 {
            self.in_window(cx, |_, _| {});
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

/// Three panes on one server, the last one active, and all of them typed into.
async fn three(cx: &mut TestAppContext) -> Fixture {
    let window = apart(cx).await;
    window.keys("ctrl-shift-i", cx);
    window.click("begin together", cx);
    window.let_time_pass(cx);
    assert_eq!(window.together(cx), 3);
    window
}

async fn apart(cx: &mut TestAppContext) -> Fixture {
    apart_with(None, cx).await
}

async fn apart_with(shell: Option<&'static str>, cx: &mut TestAppContext) -> Fixture {
    prepare(cx);
    let before = Before::new();
    before.server.rule(|rules| rules.shell = shell);
    let window = before.open(cx).await;
    window.befriend();
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.greets = false));
    window.resize(1600., 1000., cx);
    window.connect(cx);
    window.shells(1, cx);
    window.acts(SplitRight, cx);
    window.acts(SplitDown, cx);
    window.shells(3, cx);
    window
}

#[gpui_kit::test]
async fn keys_reach_all_that_are_named_and_no_other(cx: &mut TestAppContext) {
    let window = apart(cx).await;
    // A tab of its own, which nobody has named.
    window.keys("ctrl-shift-d", cx);
    window.until("its prompt", cx, |cx| window.text_of(0, cx).ends_with('$'));
    let other = window.terminal(cx);
    window.keys("ctrl-shift-tab", cx);
    window.keys("ctrl-shift-i", cx);
    window.click("begin together", cx);
    window.let_time_pass(cx);
    window.types("echo hi", cx);
    window.until_ends(&["$ echo hi"; 3], cx);
    window.keys("enter", cx);
    window.until("the answers", cx, |cx| {
        (0..3).all(|pane| window.text_of(pane, cx) == "$ echo hi\nhi\n$")
    });
    let text = other.read_with(cx, |other, _| other.snapshot().rows[0].text());
    assert_eq!(text.trim(), "$");
    // Off again with the same keys.
    window.keys("ctrl-shift-i", cx);
    window.let_time_pass(cx);
    assert_eq!(window.together(cx), 0);
    window.types("x", cx);
    window.until_ends(&["$", "$", "$ x"], cx);
}

#[gpui_kit::test]
async fn the_choice_can_leave_one_out(cx: &mut TestAppContext) {
    let window = apart(cx).await;
    window.keys("ctrl-shift-i", cx);
    window.click(("together with", 1_usize), cx);
    window.click("begin together", cx);
    window.let_time_pass(cx);
    window.types("a", cx);
    window.until_ends(&["$ a", "$", "$ a"], cx);
}

#[gpui_kit::test]
async fn a_paste_reaches_all_once(cx: &mut TestAppContext) {
    let window = three(cx).await;
    cx.write_to_clipboard(ClipboardItem::new_string("ls /tmp".to_owned()));
    window.keys("ctrl-shift-v", cx);
    window.until_ends(&["$ ls /tmp"; 3], cx);
    window.settle(cx);
    assert_eq!(window.ends(cx), ["$ ls /tmp"; 3]);
}

#[gpui_kit::test]
async fn several_lines_are_asked_about(cx: &mut TestAppContext) {
    let window = three(cx).await;
    let lines = "echo a\necho b";
    cx.write_to_clipboard(ClipboardItem::new_string(lines.to_owned()));
    window.keys("ctrl-shift-v", cx);
    window.until_seen("typing together", cx);
    window.presses("enter", cx);
    window.let_time_pass(cx);
    window.settle(cx);
    assert_eq!(window.ends(cx), ["$"; 3], "enter does not confirm");
    assert_eq!(window.together(cx), 0, "it has stopped it");
}

#[gpui_kit::test]
async fn several_lines_go_to_all_after_a_yes(cx: &mut TestAppContext) {
    let window = three(cx).await;
    let lines = "echo a\necho b";
    cx.write_to_clipboard(ClipboardItem::new_string(lines.to_owned()));
    window.keys("ctrl-shift-v", cx);
    window.click("type into all", cx);
    window.let_time_pass(cx);
    window.until("the answers", cx, |cx| {
        (0..3).all(|pane| window.text_of(pane, cx).starts_with("$ echo a\na\n"))
    });
    window.until_ends(&["$ echo b"; 3], cx);
}

#[gpui_kit::test]
async fn a_question_for_a_password_stops_it(cx: &mut TestAppContext) {
    let window = three(cx).await;
    window.prints(1, "\r\n[sudo] password for me: ", cx);
    window.types("s", cx);
    window.until_seen("typing together", cx);
    window.settle(cx);
    assert_eq!(window.ends(cx), ["$", "[sudo] password for me:", "$"]);
    window.click("type into all", cx);
    window.let_time_pass(cx);
    // Nothing is lost, and nothing comes twice.
    window.types("ecret", cx);
    window.until_ends(
        &["$ secret", "[sudo] password for me: secret", "$ secret"],
        cx,
    );
}

#[gpui_kit::test]
async fn one_in_vim_stops_it(cx: &mut TestAppContext) {
    let window = three(cx).await;
    window.prints(0, "\x1b[?1049h", cx);
    window.keys("down", cx);
    window.until_seen("typing together", cx);
    window.click("stop together", cx);
    window.let_time_pass(cx);
    assert_eq!(window.together(cx), 0);
    // All of them in one is fine.
    for pane in [1, 2] {
        window.prints(pane, "\x1b[?1049h", cx);
    }
    window.keys("ctrl-shift-i", cx);
    window.click("begin together", cx);
    window.let_time_pass(cx);
    window.types("q", cx);
    window.settle(cx);
    assert!(!window.sees("typing together", cx));
}

#[gpui_kit::test]
async fn keys_are_those_of_each_program(cx: &mut TestAppContext) {
    let window = three(cx).await;
    // This one wants other arrows than the rest.
    window.prints(0, "\x1b[?1h", cx);
    window.keys("up", cx);
    // Of `ESC O A` the last letter is seen, and `ESC [ A` moves the cursor.
    window.until_ends(&["$ A", "$", "$"], cx);
}

#[gpui_kit::test]
async fn one_can_be_left_out_and_come_back(cx: &mut TestAppContext) {
    let window = three(cx).await;
    window.click(("leave together", 0_usize), cx);
    assert_eq!(window.together(cx), 2);
    window.types("a", cx);
    window.until_ends(&["$", "$ a", "$ a"], cx);
    window.click(("join together", 0_usize), cx);
    window.types("b", cx);
    window.until_ends(&["$ b", "$ ab", "$ ab"], cx);
}

#[gpui_kit::test]
async fn one_that_is_left_out_has_its_keys_alone(cx: &mut TestAppContext) {
    let window = three(cx).await;
    window.click(("leave together", 2_usize), cx);
    window.types("a", cx);
    window.until_ends(&["$", "$", "$ a"], cx);
    assert_eq!(window.together(cx), 2);
}

#[gpui_kit::test]
async fn one_that_ends_falls_out_and_the_last_ends_it(cx: &mut TestAppContext) {
    let window = three(cx).await;
    window.keys("ctrl-shift-w", cx);
    assert_eq!(window.together(cx), 2);
    window.types("a", cx);
    window.until_ends(&["$ a"; 2], cx);
    window.keys("ctrl-shift-w", cx);
    assert_eq!(window.together(cx), 0);
    let notes = window.in_window(cx, |window, cx| window.notifications(cx).len());
    assert_eq!(notes, 1);
}

#[gpui_kit::test]
async fn a_lost_server_does_not_come_back_into_it(cx: &mut TestAppContext) {
    let window = three(cx).await;
    window.server.hang_up();
    window.until("the end of it", cx, |cx| window.together(cx) == 0);
    window.shells(3, cx);
    window.types("a", cx);
    window.settle(cx);
    let typed = window.ends(cx);
    assert_eq!(typed.iter().filter(|end| end.ends_with('a')).count(), 1);
}

#[gpui_kit::test]
async fn there_is_no_list_and_no_suggestion_meanwhile(cx: &mut TestAppContext) {
    let window = three(cx).await;
    window.types("ec", cx);
    window.until_ends(&["$ ec"; 3], cx);
    window.keys("tab", cx);
    window.let_time_pass(cx);
    let list = |cx: &mut TestAppContext| {
        window
            .view
            .read_with(cx, |view, cx| view.completions(cx).is_some())
    };
    assert!(!list(cx));
}

#[gpui_kit::test]
async fn a_snippet_goes_to_all(cx: &mut TestAppContext) {
    let window = three(cx).await;
    window.keys("ctrl-shift-s", cx);
    window.let_time_pass(cx);
    window.types("not start", cx);
    window.let_time_pass(cx);
    window.click("insert snippet", cx);
    window.until_ends(&["$ systemctl --failed"; 3], cx);
}

#[gpui_kit::test]
async fn one_that_only_got_the_text_is_told(cx: &mut TestAppContext) {
    let window = three(cx).await;
    let notes =
        |cx: &mut TestAppContext| window.in_window(cx, |window, cx| window.notifications(cx).len());
    let before = notes(cx);
    window.keys("ctrl-shift-s", cx);
    window.let_time_pass(cx);
    window.types("not start", cx);
    window.let_time_pass(cx);
    // Their shells do not tell where commands begin.
    window.click("run snippet", cx);
    window.until_ends(&["$ systemctl --failed"; 3], cx);
    assert_eq!(notes(cx), before + 1, "once for all of them");
}

#[gpui_kit::test]
async fn a_repeated_command_goes_to_all(cx: &mut TestAppContext) {
    let bash = "/bin/bash\nGNU bash, version 5.2.21(1)-release (x86_64-pc-linux-gnu)\n";
    let window = apart_with(Some(bash), cx).await;
    window.keys("ctrl-shift-i", cx);
    window.click("begin together", cx);
    window.let_time_pass(cx);
    window.types("echo one", cx);
    window.keys("enter", cx);
    window.until("the answers", cx, |cx| {
        (0..3).all(|pane| window.text_of(pane, cx).ends_with("one\n$"))
    });
    window.acts(rmote::actions::RepeatCommand, cx);
    window.until_ends(&["$ echo one"; 3], cx);
}
