//! Drives the real window with a server that knows what a command can go on with.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::time::Duration;

use gpui_kit::{TestAppContext, test::TestWindowExt as _};
use rmote::{
    completion_list::Sight,
    motion::Motion,
    settings::{self, Completes},
};
use rmote_core::Done;
use window::{Before, Fixture, prepare};

const BASH: &str = "/bin/bash\nGNU bash, version 5.2.21(1)-release (x86_64-pc-linux-gnu)\n";

fn answer(words: &[String], at: usize) -> Vec<String> {
    let word = words[at].as_str();
    let all: &[&str] = match (words[0].as_str(), at) {
        (_, 0) => &["wsystemctl", "wsystem-info"],
        ("systemctl", 1) => &["wrestart", "wstatus", "wstop", "wstart", "wreload", "wcat"],
        ("systemctl", _) => &["wsupervisor", "wssh"],
        ("cd" | "cat", _) => match word.rfind('/').map_or("", |end| &word[..=end]) {
            "" => &["fapp/", "fart/"],
            "app/" => &["fapp/Http/", "fapp/Models/", "fapp/Jobs/"],
            "app/Http/" => &["fapp/Http/Controllers/", "fapp/Http/Middleware/"],
            _ => &[],
        },
        ("echo", 2) => &["wzero", "wone", "wthree", "wtwo"],
        ("make", 1) => &["wall", "wclean"],
        ("many", _) => &[
            "wa0", "wa1", "wa2", "wa3", "wa4", "wa5", "wa6", "wa7", "wa8", "wa9", "wa10", "wa11",
        ],
        _ => &[],
    };
    let fits = all.iter().filter(|one| one[1..].starts_with(word));
    fits.map(|one| (*one).to_owned()).collect()
}

impl Fixture {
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

    fn sight(&self, cx: &mut TestAppContext) -> Option<Sight> {
        self.view.read_with(cx, |view, cx| view.completions(cx))
    }

    /// One that does not fade.
    fn list(&self, cx: &mut TestAppContext) -> Option<Vec<String>> {
        let sight = self.sight(cx).filter(|sight| !sight.is_leaving);
        sight.map(|sight| sight.rows)
    }

    fn chosen(&self, cx: &mut TestAppContext) -> String {
        let sight = self.sight(cx).unwrap();
        sight.rows[sight.chosen].clone()
    }

    /// Types it and lets the server answer, without a pause.
    fn begins(&self, text: &str, asks: bool, cx: &mut TestAppContext) {
        let before = self.server.asked().len();
        self.types(text, cx);
        self.shows(text, cx);
        if asks {
            self.until("the question", cx, |_| self.server.asked().len() > before);
        }
        self.settles(cx);
    }

    /// The last line, without what is only suggested.
    fn line(&self, cx: &mut TestAppContext) -> String {
        let rows = self.rows(cx);
        let last = rows.iter().rev().find(|row| !row.trim().is_empty());
        last.map(|row| row.trim_end().to_owned())
            .unwrap_or_default()
    }

    fn shows(&self, end: &str, cx: &mut TestAppContext) {
        let end = end.trim_end();
        self.until(end, cx, |cx| self.line(cx).ends_with(end));
    }

    /// What is on its way arrives. No time passes for the timers.
    fn settles(&self, cx: &mut TestAppContext) {
        for _ in 0..12 {
            self.in_window(cx, |_, _| {});
            std::thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
        }
    }

    fn passes(&self, time: u64, cx: &mut TestAppContext) {
        self.in_window(cx, |_, _| {});
        cx.executor().advance_clock(Duration::from_millis(time));
        cx.run_until_parked();
        self.in_window(cx, |_, _| {});
    }

    fn column(&self, cx: &mut TestAppContext) -> u16 {
        let terminal = self.terminal(cx);
        terminal.read_with(cx, |terminal, _| terminal.snapshot().cursor.unwrap().column)
    }
}

async fn open_with(cx: &mut TestAppContext, completes: Completes, moves: Motion) -> Fixture {
    open_slow(cx, completes, moves, 0).await
}

/// Every letter is seen only so many milliseconds after it was typed.
async fn open_slow(
    cx: &mut TestAppContext,
    completes: Completes,
    moves: Motion,
    delay: u64,
) -> Fixture {
    prepare(cx);
    let window = Before::new().open(cx).await;
    window.befriend();
    window.server.rule(|rules| {
        rules.shell = Some(BASH);
        rules.completes = Some(answer);
        rules.echoes_after = Duration::from_millis(delay);
    });
    cx.update(move |cx| {
        settings::change(cx, move |choices| {
            choices.greets = false;
            choices.completes = completes;
            choices.animations = moves;
        });
    });
    window.connect(cx);
    let terminal = window.terminal(cx);
    window.until_so("the marks", cx, |cx| {
        terminal.read_with(cx, |terminal, _| terminal.knows_commands())
    });
    // The helper is there before the first test looks at it.
    window.begins("echo", true, cx);
    window.keys("enter", cx);
    window.until_so("the prompt", cx, |cx| {
        window.line(cx) == "$" && window.column(cx) == 2
    });
    window.settles(cx);
    window
}

#[gpui_kit::test]
async fn a_line_that_is_gone_does_not_stop_the_helper(cx: &mut TestAppContext) {
    prepare(cx);
    let window = Before::new().open(cx).await;
    window.befriend();
    window.server.rule(|rules| {
        rules.shell = Some(BASH);
        rules.completes = Some(answer);
        rules.helper_thinks = Duration::from_millis(400);
    });
    window.connect(cx);
    let terminal = window.terminal(cx);
    window.until_so("the marks", cx, |cx| {
        terminal.read_with(cx, |terminal, _| terminal.knows_commands())
    });
    window.types("echo", cx);
    window.until("the helper", cx, |_| window.server.helpers() == 1);
    window.keys("enter", cx);
    std::thread::sleep(Duration::from_millis(600));
    window.settles(cx);
    window.begins("systemctl st", true, cx);
    window.passes(600, cx);
    assert_eq!(window.list(cx).unwrap(), ["status", "start", "stop"]);
}

async fn open(cx: &mut TestAppContext) -> Fixture {
    open_with(cx, Completes::AfterPause, Motion::Vivid).await
}

#[gpui_kit::test]
async fn nothing_shows_while_one_types(cx: &mut TestAppContext) {
    let window = open(cx).await;
    for letter in "systemctl status s".chars() {
        window.types(&letter.to_string(), cx);
        window.settles(cx);
        for _ in 0..4 {
            window.passes(50, cx);
            assert_eq!(window.sight(cx), None, "after {letter:?}");
        }
    }
}

#[gpui_kit::test]
async fn the_list_comes_after_a_pause(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl ", true, cx);
    window.passes(400, cx);
    assert_eq!(window.sight(cx), None);
    window.passes(200, cx);
    let rows = window.list(cx).unwrap();
    assert_eq!(rows.len(), 6);
    assert!(window.sees("completions", cx));
    // Only the first word of a word is asked about.
    let count = window.server.asked().len();
    window.begins("st", false, cx);
    assert_eq!(window.list(cx).unwrap(), ["status", "start", "stop"]);
    assert_eq!(window.server.asked().len(), count);
}

#[gpui_kit::test]
async fn an_open_list_keeps_its_place(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl ", true, cx);
    window.passes(600, cx);
    window.passes(200, cx);
    let bounds = |cx: &mut TestAppContext| {
        window.in_window(cx, |window, _| window.find("completions").bounds())
    };
    let before = bounds(cx);
    window.begins("st", false, cx);
    let after = bounds(cx);
    assert_eq!(
        (after.origin, after.size.width),
        (before.origin, before.size.width)
    );
    assert!(after.size.height < before.size.height);
}

#[gpui_kit::test]
async fn two_choices_take_two_rows(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let height = |cx: &mut TestAppContext| {
        let bounds = window.in_window(cx, |window, _| window.find("completions").bounds());
        f32::from(bounds.size.height)
    };
    window.begins("cd a", true, cx);
    window.passes(600, cx);
    assert_eq!(window.list(cx).unwrap(), ["app/", "art/"]);
    let two = height(cx);
    window.keys("ctrl-c", cx);
    window.keys("enter", cx);
    window.until_so("a new prompt", cx, |cx| window.line(cx) == "$");
    window.settles(cx);
    window.begins("many ", true, cx);
    window.passes(600, cx);
    assert_eq!(window.list(cx).unwrap().len(), 12);
    let eight = height(cx);
    let row = (eight - two) / 6.;
    assert!((20. ..35.).contains(&row) && (two - row * 2.) < 12.);
}

#[gpui_kit::test]
async fn the_first_down_goes_to_the_second_row(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl ", true, cx);
    window.passes(600, cx);
    let rows = window.list(cx).unwrap();
    assert_eq!(window.chosen(cx), rows[0]);
    window.keys("down", cx);
    assert_eq!(window.chosen(cx), rows[1]);
    window.keys("up", cx);
    assert_eq!(window.chosen(cx), rows[0]);
    window.keys("down enter", cx);
    window.shows(&format!("systemctl {}", rows[1]), cx);
}

#[gpui_kit::test]
async fn enter_runs_until_the_list_is_entered(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl ", true, cx);
    window.passes(600, cx);
    window.keys("enter", cx);
    window.until_so("the next prompt", cx, |cx| window.line(cx) == "$");
    assert!(
        window
            .rows(cx)
            .iter()
            .any(|row| row.trim_end() == "$ systemctl")
    );
    assert_eq!(window.list(cx), None);
}

#[gpui_kit::test]
async fn up_belongs_to_the_shell_until_the_list_is_entered(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl ", true, cx);
    window.passes(600, cx);
    let cursor = |cx: &mut TestAppContext| {
        let terminal = window.terminal(cx);
        terminal.read_with(cx, |terminal, _| terminal.snapshot().cursor.unwrap().line)
    };
    let before = cursor(cx);
    // This shell only repeats what it gets, so the cursor goes up.
    window.keys("up", cx);
    window.until("the arrow", cx, |cx| cursor(cx) < before);
}

#[gpui_kit::test]
async fn tab_after_tab_walks_down_a_path(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("cd a", true, cx);
    window.passes(600, cx);
    window.passes(200, cx);
    let place = window.sight(cx).unwrap().place;
    let bounds = |cx: &mut TestAppContext| {
        window.in_window(cx, |window, _| window.find("completions").bounds().origin)
    };
    let origin = bounds(cx);
    for (end, rows) in [
        ("cd app/", vec!["Http/", "Jobs/", "Models/"]),
        ("cd app/Http/", vec!["Controllers/", "Middleware/"]),
    ] {
        window.keys("tab", cx);
        window.until(end, cx, |cx| {
            // In every frame.
            let sight = window.sight(cx).unwrap();
            assert!(!sight.is_leaving && sight.place == place);
            assert_eq!(bounds(cx), origin);
            window.line(cx).ends_with(end) && sight.rows == rows
        });
        window.settles(cx);
    }
    window.keys("tab", cx);
    window.shows("cd app/Http/Controllers/", cx);
    window.until("the end of the way", cx, |cx| window.list(cx).is_none());
    // Nothing is there: one more does nothing, neither here nor in the shell.
    let column = window.column(cx);
    window.keys("tab", cx);
    window.settles(cx);
    window.passes(600, cx);
    assert_eq!((window.column(cx), window.list(cx)), (column, None));
}

#[gpui_kit::test]
async fn a_tab_waits_for_the_answer(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("cd a", true, cx);
    window.passes(600, cx);
    // All at once, before the server could say anything.
    window.keys("tab", cx);
    window.keys("tab", cx);
    window.shows("cd app/Http/", cx);
    assert!(!window.line(cx).contains('\t'));
}

#[gpui_kit::test]
async fn a_list_that_fades_keeps_its_rows(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl st", true, cx);
    window.passes(600, cx);
    let rows = window.list(cx).unwrap();
    window.keys("tab", cx);
    for _ in 0..12 {
        if let Some(sight) = window.sight(cx) {
            assert!(sight.is_leaving);
            assert_eq!(sight.rows, rows);
        }
        window.settles(cx);
        window.passes(30, cx);
    }
    assert_eq!(window.line(cx), "$ systemctl status");
    assert_eq!(window.sight(cx), None);
    window.passes(400, cx);
    assert_eq!(window.list(cx).unwrap(), ["ssh", "supervisor"]);
}

#[gpui_kit::test]
async fn another_word_waits_for_a_new_pause(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl s", true, cx);
    window.passes(600, cx);
    assert!(window.list(cx).is_some());
    window.begins("top ", true, cx);
    assert_eq!(window.list(cx), None);
    window.passes(400, cx);
    assert_eq!(window.list(cx), None);
    window.passes(200, cx);
    assert_eq!(window.list(cx).unwrap(), ["ssh", "supervisor"]);
}

#[gpui_kit::test]
async fn tab_opens_it_at_once(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl s", true, cx);
    window.keys("tab", cx);
    assert_eq!(window.list(cx).unwrap(), ["status", "start", "stop"]);
    assert_eq!(window.line(cx), "$ systemctl s");
    window.keys("escape ctrl-space", cx);
    assert!(window.list(cx).is_some());
}

#[gpui_kit::test]
async fn tab_takes_the_only_choice(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl rel", true, cx);
    window.keys("tab", cx);
    window.shows("systemctl reload", cx);
    window.until("the space", cx, |cx| window.column(cx) == 19);
}

#[gpui_kit::test]
async fn tab_with_nothing_to_offer_goes_to_the_shell(cx: &mut TestAppContext) {
    let window = open(cx).await;
    // An empty line, a word nobody knows, and a program that runs.
    window.keys("tab", cx);
    window.until("the tab", cx, |cx| window.column(cx) == 8);
    window.begins("zzz", true, cx);
    window.keys("tab", cx);
    window.until("the second tab", cx, |cx| window.column(cx) == 16);
}

#[gpui_kit::test]
async fn without_animations_it_is_simply_there(cx: &mut TestAppContext) {
    let window = open_with(cx, Completes::AfterPause, Motion::Off).await;
    window.begins("systemctl s", true, cx);
    window.passes(600, cx);
    assert!(window.list(cx).is_some());
    window.keys("escape", cx);
    assert_eq!(window.sight(cx), None);
}

#[gpui_kit::test]
async fn escape_hides_it_until_the_next_word(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl s", true, cx);
    window.passes(600, cx);
    window.keys("escape", cx);
    window.begins("t", false, cx);
    window.passes(600, cx);
    assert_eq!(window.sight(cx), None);
    window.begins("op ", true, cx);
    window.passes(600, cx);
    assert!(window.list(cx).is_some());
}

#[gpui_kit::test]
async fn moving_the_cursor_offers_other_words(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl restart ssh", true, cx);
    window.keys("left left left left", cx);
    window.until("the arrows", cx, |cx| window.column(cx) == 19);
    window.settles(cx);
    window.passes(600, cx);
    window.settles(cx);
    let rows = window.list(cx).unwrap();
    assert!(rows.contains(&"status".to_owned()) && !rows.contains(&"restart".to_owned()));
}

#[gpui_kit::test]
async fn a_late_answer_does_not_move_the_choice(cx: &mut TestAppContext) {
    let window = open(cx).await;
    for end in ["one", "two"] {
        window.types(&format!("echo slow {end}"), cx);
        window.shows(&format!("echo slow {end}"), cx);
        window.keys("enter", cx);
        window.until_so("the next prompt", cx, |cx| {
            window.line(cx) == "$" && window.column(cx) == 2
        });
    }
    // The answers about those lines come one after another.
    std::thread::sleep(Duration::from_millis(1300));
    window.settles(cx);
    window.begins("echo slow ", true, cx);
    window.passes(600, cx);
    // What was used before is there at once.
    let rows = window.list(cx).unwrap();
    assert_eq!(rows.len(), 2);
    window.keys("down", cx);
    let before = window.chosen(cx);
    window.until("the answer", cx, |cx| window.list(cx).unwrap().len() == 4);
    assert_eq!(window.chosen(cx), before);
}

#[gpui_kit::test]
async fn no_list_in_a_full_screen_program(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl s", true, cx);
    window.passes(600, cx);
    assert!(window.list(cx).is_some());
    let terminal = window.terminal(cx);
    let feed = |text: &'static str, cx: &mut TestAppContext| {
        // This shell repeats what it gets.
        terminal.update(cx, |terminal, cx| terminal.send(text.into(), cx));
        window.settles(cx);
    };
    feed("\x1b[?1049h", cx);
    window.passes(600, cx);
    assert_eq!(window.sight(cx), None);
    let column = window.column(cx);
    window.keys("tab", cx);
    window.until("the tab", cx, |cx| window.column(cx) > column);
}

#[gpui_kit::test]
async fn it_stays_in_the_window(cx: &mut TestAppContext) {
    let window = open(cx).await;
    for _ in 0..40 {
        window.keys("enter", cx);
    }
    window.settles(cx);
    window.begins("systemctl ", true, cx);
    window.passes(600, cx);
    window.passes(200, cx);
    let sight = window.sight(cx).unwrap();
    assert!(sight.is_above && !sight.is_leaving);
    window.in_window(cx, |window, _| {
        let terminal = window.find("terminal").bounds();
        let list = window.find("completions").bounds();
        assert!(list.top() >= terminal.top() && list.bottom() <= terminal.bottom());
        assert!(list.left() >= terminal.left() && list.right() <= terminal.right());
    });
}

#[gpui_kit::test]
async fn a_pause_without_tab_shows_nothing_when_so_chosen(cx: &mut TestAppContext) {
    let window = open_with(cx, Completes::OnTab, Motion::Vivid).await;
    window.begins("systemctl s", true, cx);
    window.passes(600, cx);
    assert_eq!(window.sight(cx), None);
    window.keys("tab", cx);
    assert!(window.list(cx).is_some());
}

#[gpui_kit::test]
async fn a_click_takes_a_row(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.begins("systemctl s", true, cx);
    window.passes(600, cx);
    window.passes(200, cx);
    window.click(("completion", 1_usize), cx);
    window.shows("systemctl start", cx);
    assert_eq!(window.list(cx), None);
}

async fn far_away(delay: u64, cx: &mut TestAppContext) -> Fixture {
    open_slow(cx, Completes::AfterPause, Motion::Vivid, delay).await
}

#[gpui_kit::test]
async fn keys_after_a_waiting_tab_keep_their_order(cx: &mut TestAppContext) {
    let window = far_away(30, cx).await;
    window.types("systemctl rel", cx);
    window.keys("tab", cx);
    window.types("ssh", cx);
    window.keys("enter", cx);
    // The clock stands still, so that the limit does not come first.
    window.until("the command", cx, |cx| {
        let rows = window.rows(cx);
        rows.iter()
            .any(|row| row.trim_end() == "$ systemctl reload ssh")
            && window.line(cx) == "$"
    });
}

#[gpui_kit::test]
async fn a_tab_that_waits_too_long_goes_to_the_shell(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.types("hangs ", cx);
    window.shows("hangs", cx);
    window.keys("tab", cx);
    window.types("x", cx);
    // The limit is over before the server gives up.
    window.until_so("the letter", cx, |cx| window.line(cx).ends_with('x'));
    assert_eq!(window.column(cx), 17, "the tab came before it");
}

#[gpui_kit::test]
async fn enter_takes_what_fits_the_line_that_arrives(cx: &mut TestAppContext) {
    let window = far_away(60, cx).await;
    window.types("systemctl ", cx);
    window.shows("systemctl", cx);
    window.until("all of it", cx, |cx| window.column(cx) == 12);
    window.settles(cx);
    window.passes(600, cx);
    let rows = window.list(cx).unwrap();
    assert_eq!(rows[1], "restart");
    window.keys("down", cx);
    window.types("r", cx);
    window.keys("enter", cx);
    window.until("the word", cx, |cx| window.line(cx).ends_with("restart"));
    assert_eq!(window.line(cx), "$ systemctl restart");
}

#[gpui_kit::test]
async fn a_project_is_not_run_before_somebody_asks(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.types("make ", cx);
    window.shows("make", cx);
    window.settles(cx);
    window.passes(600, cx);
    window.settles(cx);
    let asks = || {
        window
            .server
            .asked()
            .iter()
            .any(|words| words.len() > 1 && words[0] == "make")
    };
    assert!(!asks());
    window.keys("tab", cx);
    window.until("the list", cx, |cx| window.list(cx).is_some());
    assert_eq!(window.list(cx).unwrap(), ["all", "clean"]);
    assert!(asks());
}

#[gpui_kit::test]
async fn a_suggestion_of_the_shell_is_left_alone(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let terminal = window.terminal(cx);
    window.begins("systemctl st", true, cx);
    // What fish writes after the cursor.
    let grey = "\x1b[90mop ssh\x1b[0m\x1b[6D".as_bytes().to_vec();
    terminal.update(cx, |terminal, cx| terminal.send(grey, cx));
    window.settles(cx);
    window.passes(600, cx);
    assert_eq!(window.list(cx).unwrap(), ["status", "start", "stop"]);
    assert_eq!(
        window.view.read_with(cx, |view, cx| view.suggested(cx)),
        None
    );
}

#[gpui_kit::test]
async fn a_forgotten_word_is_not_offered_again(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let terminal = window.terminal(cx);
    let remembered = terminal.update(cx, |terminal, cx| terminal.remembered(cx));
    for command in ["foo one", "foo two", "foo three"] {
        let done = Done {
            command: command.to_owned(),
            ..Done::default()
        };
        remembered.update(cx, |remembered, cx| remembered.add(done, cx));
    }
    window.begins("foo ", true, cx);
    window.passes(600, cx);
    assert_eq!(window.list(cx).unwrap().len(), 3);
    remembered.update(cx, |remembered, cx| remembered.forget("foo two", cx));
    window.begins("t", false, cx);
    assert_eq!(window.list(cx).unwrap(), ["three"]);
}
