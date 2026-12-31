//! Keeps commands, fills them in and runs them.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::fs;

use gpui_kit::{TestAppContext, component::WindowExt as _, test::TestWindowExt as _};
use rmote_core::{Snippet, Snippets, Store, Where};
use window::{Before, Fixture, prepare};

fn snippet(name: &str, command: &str) -> Snippet {
    Snippet {
        id: Snippet::new_id(),
        name: name.to_owned(),
        command: command.to_owned(),
        ..Snippet::default()
    }
}

fn store(before: &Before) -> Store<Snippets> {
    Store::new(before.files().join("snippets.json"))
}

const BASH: &str = "/bin/bash\nGNU bash, version 5.2.21(1)-release (x86_64-pc-linux-gnu)\n";

/// Only these are kept, and the shell of a server waits. It tells where commands begin.
async fn with(kept: Vec<Snippet>, cx: &mut TestAppContext) -> (Before, Fixture) {
    let (before, window) = unmarked(kept, Some(BASH), cx).await;
    window.until_marked(cx);
    (before, window)
}

async fn unmarked(
    kept: Vec<Snippet>,
    shell: Option<&'static str>,
    cx: &mut TestAppContext,
) -> (Before, Fixture) {
    prepare(cx);
    let before = Before::new();
    before.server.rule(|rules| rules.shell = shell);
    before.host("web-01", Some("Production"));
    before.host("db-main", Some("Databases"));
    store(&before)
        .change(|all| {
            let ids: Vec<_> = all.all().iter().map(|one| one.id).collect();
            ids.iter().for_each(|id| all.remove(*id));
            for one in kept {
                all.put(one);
            }
        })
        .unwrap();
    let window = before.open(cx).await;
    window.befriend();
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.greets = false));
    window.connect(cx);
    window.prompt(cx);
    (before, window)
}

impl Fixture {
    fn until_marked(&self, cx: &mut TestAppContext) {
        let terminal = self.terminal(cx);
        self.until("the marks", cx, |cx| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(20));
            terminal.read_with(cx, |terminal, _| terminal.knows_commands())
        });
    }

    fn show(&self, cx: &mut TestAppContext) {
        self.keys("ctrl-shift-s", cx);
        self.let_time_pass(cx);
        assert!(self.sees("snippets", cx));
    }

    fn until_text(&self, wanted: &str, cx: &mut TestAppContext) {
        self.until(wanted, cx, |cx| self.text_of(0, cx) == wanted);
    }

    fn is_open(&self, cx: &mut TestAppContext) -> bool {
        self.in_window(cx, |window, cx| window.has_active_dialog(cx))
    }

    fn rest(&self, cx: &mut TestAppContext) {
        self.let_time_pass(cx);
        for _ in 0..8 {
            self.in_window(cx, |_, _| {});
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[gpui_kit::test]
async fn a_snippet_is_filled_in_and_run(cx: &mut TestAppContext) {
    let kept = vec![
        snippet("Other", "echo other"),
        snippet("Say it", "echo {{what}} {{more=b}}"),
    ];
    let (_before, window) = with(kept, cx).await;
    window.show(cx);
    window.types("say", cx);
    window.let_time_pass(cx);
    // To the first field, over the one that has a value, and there it runs.
    window.keys("enter", cx);
    window.types("a b", cx);
    window.keys("ctrl-enter", cx);
    window.until_text("$ echo 'a b' b\n'a b' b\n$", cx);
    assert!(!window.is_open(cx));
}

#[gpui_kit::test]
async fn insert_does_not_run(cx: &mut TestAppContext) {
    let (_before, window) = with(vec![snippet("Say it", "echo {{what=x}}")], cx).await;
    window.show(cx);
    window.click("insert snippet", cx);
    window.until_text("$ echo x", cx);
    window.rest(cx);
    window.until_text("$ echo x", cx);
}

#[gpui_kit::test]
async fn where_nobody_sees_a_prompt_it_is_only_typed(cx: &mut TestAppContext) {
    let (_before, window) = unmarked(vec![snippet("Say it", "echo x")], None, cx).await;
    window.show(cx);
    window.click("run snippet", cx);
    window.until_text("$ echo x", cx);
    window.rest(cx);
    window.until_text("$ echo x", cx);
    let notes = window.in_window(cx, |window, cx| window.notifications(cx).len());
    assert_eq!(notes, 1, "it says so");
}

#[gpui_kit::test]
async fn an_empty_field_is_asked_for(cx: &mut TestAppContext) {
    let (_before, window) = with(vec![snippet("Say it", "echo {{what}}")], cx).await;
    window.show(cx);
    window.keys("ctrl-enter", cx);
    window.rest(cx);
    assert!(window.is_open(cx));
    assert_eq!(window.text_of(0, cx), "$");
    // It has the keys now.
    window.types("x", cx);
    window.keys("ctrl-enter", cx);
    window.until_text("$ echo x\nx\n$", cx);
}

#[gpui_kit::test]
async fn a_dangerous_one_asks_and_enter_does_not_confirm(cx: &mut TestAppContext) {
    let dangerous = Snippet {
        asks: true,
        ..snippet("Restart", "echo gone")
    };
    let (_before, window) = with(vec![dangerous], cx).await;
    window.show(cx);
    window.click("run snippet", cx);
    window.let_time_pass(cx);
    assert!(window.sees("run it?", cx));
    window.presses("enter", cx);
    window.rest(cx);
    assert_eq!(window.text_of(0, cx), "$");
    assert!(!window.sees("run it?", cx), "that was a no");
    window.click("run snippet", cx);
    window.click("yes run", cx);
    window.until_text("$ echo gone\ngone\n$", cx);
}

#[gpui_kit::test]
async fn one_is_made_changed_and_deleted(cx: &mut TestAppContext) {
    let (before, window) = with(Vec::new(), cx).await;
    let names = |before: &Before| -> Vec<_> {
        let all = store(before).read().unwrap();
        let all = all.all().iter();
        all.map(|one| (one.name.clone(), one.command.clone(), one.asks))
            .collect()
    };
    window.show(cx);
    window.click("new snippet", cx);
    window.let_time_pass(cx);
    window.fill("snippet name", "Hello", cx);
    window.fill("snippet command", "echo {{a}}", cx);
    window.click("snippet asks", cx);
    window.click("save snippet", cx);
    let wanted = ("Hello".to_owned(), "echo {{a}}".to_owned(), true);
    window.until("it on the disk", cx, |_| names(&before) == [wanted.clone()]);
    assert!(window.sees("snippet field a", cx));
    window.click("edit snippet", cx);
    window.fill("snippet name", "Bye", cx);
    window.click("save snippet", cx);
    window.until("the new name", cx, |_| names(&before)[0].0 == "Bye");
    window.click("delete snippet", cx);
    window.let_time_pass(cx);
    window.presses("enter", cx);
    window.rest(cx);
    assert_eq!(names(&before).len(), 1, "enter does not confirm");
    window.click("delete snippet", cx);
    window.click("yes delete snippet", cx);
    window.until("nothing", cx, |_| names(&before).is_empty());
}

#[gpui_kit::test]
async fn those_of_another_server_are_not_seen(cx: &mut TestAppContext) {
    let at = |name: &str, place| Snippet {
        place,
        ..snippet(name, "x")
    };
    let kept = vec![
        at("all", Where::Everywhere),
        at("ours", Where::Folder("Production".to_owned())),
        at("theirs", Where::Folder("Databases".to_owned())),
    ];
    let (_before, window) = with(kept, cx).await;
    let id = window
        .hosts(cx)
        .hosts()
        .iter()
        .find(|one| one.name == "web-01")
        .unwrap()
        .id;
    window.in_window(cx, |window, cx| window.double_click(("host", id), cx));
    window.until("two tabs", cx, |cx| window.count(cx) == 2);
    window.prompt(cx);
    window.show(cx);
    assert!(window.sees("snippet ours", cx));
    assert!(window.sees("snippet all", cx));
    assert!(!window.sees("snippet theirs", cx));
    window.click("All snippets", cx);
    window.let_time_pass(cx);
    assert!(window.sees("snippet theirs", cx));
}

#[gpui_kit::test]
async fn a_command_of_the_history_becomes_one(cx: &mut TestAppContext) {
    let (before, window) = with(Vec::new(), cx).await;
    let terminal = window.terminal(cx);
    let remembered = terminal.update(cx, |terminal, cx| terminal.remembered(cx));
    remembered.update(cx, |remembered, cx| {
        remembered.add(
            rmote_core::Done {
                command: "echo long ago".to_owned(),
                code: Some(0),
                ..rmote_core::Done::default()
            },
            cx,
        );
    });
    window.keys("ctrl-shift-r", cx);
    window.let_time_pass(cx);
    window.in_window(cx, |window, cx| window.hover(("command", 0_usize), cx));
    window.click(("save command", 0_usize), cx);
    window.let_time_pass(cx);
    window.fill("snippet name", "Old", cx);
    window.click("save snippet", cx);
    window.until("it on the disk", cx, |_| {
        let all = store(&before).read().unwrap();
        all.all()
            .first()
            .is_some_and(|one| one.command == "echo long ago")
    });
}

#[gpui_kit::test]
async fn a_block_becomes_a_snippet(cx: &mut TestAppContext) {
    let (before, window) = with(Vec::new(), cx).await;
    window.command("echo again", cx);
    window.rest(cx);
    window.in_window(cx, |window, cx| {
        window.dispatch_action(Box::new(rmote::actions::SaveCommand), cx);
    });
    window.let_time_pass(cx);
    window.fill("snippet name", "Again", cx);
    window.click("save snippet", cx);
    window.until("it on the disk", cx, |_| {
        let all = store(&before).read().unwrap();
        all.all()
            .last()
            .is_some_and(|one| one.command == "echo again")
    });
}

#[gpui_kit::test]
async fn they_go_into_a_file_and_come_from_one(cx: &mut TestAppContext) {
    let (before, window) = with(vec![snippet("Mine", "echo mine")], cx).await;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("out.json");
    window.show(cx);
    window.click("export snippets", cx);
    let chosen = path.clone();
    cx.simulate_new_path_selection(|_| Some(chosen));
    window.until("the file", cx, |_| path.exists());
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("echo mine"), "{text}");
    fs::write(&path, text.replace("mine", "theirs")).unwrap();
    window.click("import snippets", cx);
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    window.until("both", cx, |_| {
        store(&before).read().unwrap().all().len() == 2
    });
}

#[gpui_kit::test]
async fn a_damaged_file_is_left_alone(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let path = before.files().join("snippets.json");
    fs::create_dir_all(before.files()).unwrap();
    fs::write(&path, "{ mine").unwrap();
    let window = before.open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.show(cx);
    window.until_seen("snippets problem", cx);
    window.click("new snippet", cx);
    window.fill("snippet name", "Hello", cx);
    window.fill("snippet command", "x", cx);
    window.click("save snippet", cx);
    window.rest(cx);
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ mine");
}

#[gpui_kit::test]
async fn a_change_that_was_not_written_is_written_later(cx: &mut TestAppContext) {
    use std::os::windows::fs::OpenOptionsExt as _;

    let (before, window) = with(vec![snippet("Mine", "echo mine")], cx).await;
    window.show(cx);
    window.rest(cx);
    let path = before.files().join("snippets.json");
    // Another program holds it.
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(&path);
    window.click("new snippet", cx);
    window.fill("snippet name", "Hello", cx);
    window.fill("snippet command", "x", cx);
    window.click("save snippet", cx);
    window.until_seen("snippets problem", cx);
    drop(held);
    window.keys("escape", cx);
    window.let_time_pass(cx);
    window.show(cx);
    window.until("the change", cx, |_| {
        store(&before).read().unwrap().all().len() == 2
    });
}

#[gpui_kit::test]
async fn a_place_without_quotes_is_told(cx: &mut TestAppContext) {
    let (_before, window) = with(vec![snippet("Old", "echo `echo {{a}}`")], cx).await;
    window.show(cx);
    window.fill("snippet field a", "x`; echo bad; `", cx);
    window.until_seen("no quotes here", cx);
    window.keys("ctrl-enter", cx);
    window.rest(cx);
    assert_eq!(window.text_of(0, cx), "$");
    window.fill("snippet field a", "fine", cx);
    assert!(!window.sees("no quotes here", cx));
}

#[gpui_kit::test]
async fn the_form_fits_into_its_window(cx: &mut TestAppContext) {
    let (_before, window) = with(vec![snippet("Mine", "echo mine")], cx).await;
    window.show(cx);
    window.click("new snippet", cx);
    window.let_time_pass(cx);
    let (save, keys) = window.in_window(cx, |window, _| {
        let place = |id: &'static str| window.find(id).bounds();
        (place("save snippet"), place("snippet keys"))
    });
    assert!(save.bottom() < keys.top(), "{save:?} {keys:?}");
}

#[gpui_kit::test]
async fn an_unfinished_one_is_not_thrown_away(cx: &mut TestAppContext) {
    let kept = vec![snippet("first", "echo 1"), snippet("second", "echo 2")];
    let (before, window) = with(kept, cx).await;
    window.show(cx);
    window.click("snippet first", cx);
    window.click("edit snippet", cx);
    window.let_time_pass(cx);
    // Without a change there is nothing to ask.
    window.click("snippet second", cx);
    window.let_time_pass(cx);
    assert!(window.sees("run snippet", cx));
    window.click("edit snippet", cx);
    window.let_time_pass(cx);
    window.fill("snippet name", "other", cx);
    window.click("snippet first", cx);
    window.until_seen("unsaved snippet", cx);
    assert!(window.sees("snippet name", cx));
    window.click("go on editing", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("unsaved snippet", cx) && window.sees("snippet name", cx));
    window.presses("escape", cx);
    window.let_time_pass(cx);
    assert!(window.is_open(cx) && window.sees("unsaved snippet", cx));
    window.click("save first", cx);
    window.until("the end", cx, |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(100));
        !window.is_open(cx)
    });
    window.until("it on the disk", cx, |_| {
        let all = store(&before).read().unwrap();
        all.all().iter().any(|one| one.name == "other")
    });
    window.show(cx);
    window.click("new snippet", cx);
    window.let_time_pass(cx);
    window.fill("snippet name", "third", cx);
    window.click("snippet first", cx);
    window.until_seen("unsaved snippet", cx);
    window.click("throw away", cx);
    window.let_time_pass(cx);
    assert!(window.sees("run snippet", cx));
}
