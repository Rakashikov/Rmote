//! Drives the panel with the files of a server.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use gpui_kit::{
    Modifiers, TestAppContext,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use rmote::place::Place;
use rmote_core::Store;
use server::sftp::Tree;
use window::{Before, Fixture, prepare};

/// A server with these files, and somebody who has signed in.
async fn open(tree: &Tree, cx: &mut TestAppContext) -> (Before, Fixture) {
    prepare(cx);
    let before = Before::new();
    before.server.rule(|rules| rules.files = Some(tree.clone()));
    before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    (before, window)
}

fn home() -> Tree {
    let tree = Tree::default();
    tree.file("/home/me/notes.txt", "12345");
    tree.file("/home/me/site/index.html", "1");
    tree
}

impl Fixture {
    fn file(&self, name: &str, cx: &mut TestAppContext) -> bool {
        self.sees(format!("file {name}"), cx)
    }

    fn until_file(&self, name: &str, cx: &mut TestAppContext) {
        self.until(name, cx, |cx| self.file(name, cx));
    }

    fn pick(&self, name: &str, modifiers: Modifiers, cx: &mut TestAppContext) {
        self.until_file(name, cx);
        self.in_window(cx, |window, cx| {
            window.click_with_modifiers(format!("file {name}"), modifiers, cx);
        });
    }

    fn enter(&self, name: &str, cx: &mut TestAppContext) {
        self.until_file(name, cx);
        self.in_window(cx, |window, cx| {
            window.double_click(format!("file {name}"), cx)
        });
    }

    fn picked(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.view.read_with(cx, |view, cx| {
            let panel = view.file_panel(cx).unwrap().read(cx);
            let picked = panel.picked().into_iter();
            picked.map(|item| rmote_core::shown(&item.name)).collect()
        })
    }

    fn path(&self, cx: &mut TestAppContext) -> String {
        self.view.read_with(cx, |view, cx| {
            let panel = view.file_panel(cx).map(|panel| panel.read(cx));
            let path = panel.and_then(|panel| panel.path().cloned());
            path.map(|path| path.to_string()).unwrap_or_default()
        })
    }

    fn until_path(&self, path: &str, cx: &mut TestAppContext) {
        self.until(path, cx, |cx| self.path(cx) == path);
    }
}

// The panel.

#[gpui_kit::test]
async fn the_home_folder_is_in_sight_after_signing_in(cx: &mut TestAppContext) {
    let (_before, window) = open(&home(), cx).await;
    window.until_file("notes.txt", cx);
    assert!(window.file("site", cx));
    assert_eq!(window.path(cx), "/home/me");
    // The keys stay in the terminal.
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn a_shell_of_this_computer_has_no_panel(cx: &mut TestAppContext) {
    let (_before, window) = open(&home(), cx).await;
    window.until_file("notes.txt", cx);
    window.click("start PowerShell", cx);
    assert!(!window.sees("files", cx));
    assert!(!window.sees("toggle files", cx));
    window.keys("ctrl-shift-tab", cx);
    window.until_file("notes.txt", cx);
}

#[gpui_kit::test]
async fn folders_open_and_lead_back(cx: &mut TestAppContext) {
    let (_before, window) = open(&home(), cx).await;
    window.enter("site", cx);
    window.until_file("index.html", cx);
    assert_eq!(window.path(cx), "/home/me/site");
    window.click("up", cx);
    window.until_file("notes.txt", cx);
    // The folder that it came from is picked, so Enter goes in again.
    assert_eq!(window.picked(cx), ["site"]);
    window.pick("site", Modifiers::default(), cx);
    window.keys("enter", cx);
    window.until_file("index.html", cx);
    window.pick("index.html", Modifiers::default(), cx);
    window.keys("backspace backspace backspace backspace backspace", cx);
    window.until_path("/", cx);
    window.keys("escape", cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn a_path_can_be_typed(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/etc/nginx/nginx.conf", "1");
    let (_before, window) = open(&tree, cx).await;
    window.until_file("notes.txt", cx);
    window.fill("path", "/etc/../etc/nginx/", cx);
    window.keys("enter", cx);
    window.until_file("nginx.conf", cx);
    assert_eq!(window.path(cx), "/etc/nginx");
    window.fill("path", "/nowhere", cx);
    window.keys("enter", cx);
    window.until_seen("files complaint", cx);
    assert!(window.file("nginx.conf", cx));
    window.fill("path", "~/site", cx);
    window.keys("enter", cx);
    window.until_file("index.html", cx);
    assert!(!window.sees("files complaint", cx));
    assert_eq!(window.path(cx), "/home/me/site");
}

#[gpui_kit::test]
async fn a_late_answer_does_not_replace_a_newer_one(cx: &mut TestAppContext) {
    let tree = home();
    for number in 0..20_000 {
        tree.file(format!("/many/{number}"), "");
    }
    let (_before, window) = open(&tree, cx).await;
    window.until_file("notes.txt", cx);
    window.fill("path", "/many", cx);
    window.keys("enter", cx);
    window.fill("path", "/home/me/site", cx);
    window.keys("enter", cx);
    window.until_file("index.html", cx);
    std::thread::sleep(std::time::Duration::from_millis(700));
    window.in_window(cx, |_, _| {});
    assert_eq!(window.path(cx), "/home/me/site");
}

#[gpui_kit::test]
async fn a_server_without_files_says_so(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.until_seen("no files", cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn the_same_folder_comes_back_after_a_loss(cx: &mut TestAppContext) {
    let tree = home();
    let (before, window) = open(&tree, cx).await;
    window.enter("site", cx);
    window.until_file("index.html", cx);
    tree.file("/home/me/site/new", "1");
    before.server.hang_up();
    window.until("a new shell", cx, |_| before.server.sign_ins() == 2);
    window.until_file("new", cx);
    assert_eq!(window.path(cx), "/home/me/site");
}

#[gpui_kit::test]
async fn f5_looks_again(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    tree.file("/home/me/new", "1");
    window.keys("f5", cx);
    window.until_file("new", cx);
    assert_eq!(window.picked(cx), ["notes.txt"]);
}

#[gpui_kit::test]
async fn several_can_be_picked(cx: &mut TestAppContext) {
    let tree = Tree::default();
    for name in ["a", "b", "c", "d", "e"] {
        tree.file(format!("/home/me/{name}"), "1");
    }
    let (_before, window) = open(&tree, cx).await;
    window.pick("b", Modifiers::default(), cx);
    window.pick("d", Modifiers::shift(), cx);
    assert_eq!(window.picked(cx), ["b", "c", "d"]);
    window.pick("c", Modifiers::control(), cx);
    window.pick("a", Modifiers::control(), cx);
    assert_eq!(window.picked(cx), ["a", "b", "d"]);
    window.pick("e", Modifiers::default(), cx);
    window.keys("shift-up shift-up", cx);
    assert_eq!(window.picked(cx), ["c", "d", "e"]);
    window.keys("up", cx);
    assert_eq!(window.picked(cx), ["b"]);
    window.keys("ctrl-a", cx);
    assert_eq!(window.picked(cx).len(), 5);
}

#[gpui_kit::test]
async fn only_what_is_in_sight_is_drawn(cx: &mut TestAppContext) {
    let tree = Tree::default();
    for number in 0..50_000 {
        tree.file(format!("/home/me/{number}"), "");
    }
    let (_before, window) = open(&tree, cx).await;
    window.until_file("0", cx);
    assert!(!window.file("4000", cx));
    window.pick("0", Modifiers::default(), cx);
    window.keys("end", cx);
    window.until_file("49999", cx);
    let start = std::time::Instant::now();
    for _ in 0..10 {
        window.in_window(cx, |_, _| {});
    }
    let time = start.elapsed() / 10;
    assert!(time < std::time::Duration::from_millis(100), "{time:?}");
}

#[gpui_kit::test]
async fn the_panel_can_be_hidden_and_stays_so(cx: &mut TestAppContext) {
    let (before, window) = open(&home(), cx).await;
    window.until_file("notes.txt", cx);
    window.click("toggle files", cx);
    assert!(!window.sees("files", cx));
    window.command("echo here", cx);
    window.until_row("here", cx);
    let places = Store::<Place>::new(before.files().join("session.json"));
    window.let_time_pass(cx);
    window.until("the file", cx, |_| places.read().unwrap().files_hidden);
    let again = before.open(cx).await;
    again.click("again", cx);
    again.prompt(cx);
    assert!(!again.sees("files", cx));
    again.keys("ctrl-shift-e", cx);
    again.until_file("notes.txt", cx);
}

#[gpui_kit::test]
async fn the_width_of_the_panel_is_remembered(cx: &mut TestAppContext) {
    let (before, window) = open(&home(), cx).await;
    window.until_file("notes.txt", cx);
    let places = Store::<Place>::new(before.files().join("session.json"));
    let is_written = |wanted: f32| {
        let place = places.read().unwrap();
        place.tabs.len() == 1 && place.files_width.is_some_and(|it| (it - wanted).abs() < 1.)
    };
    window.let_time_pass(cx);
    window.until("the width", cx, |_| is_written(372.));
    let place = Place {
        files_width: Some(450.),
        ..places.read().unwrap()
    };
    places.replace(&place).unwrap();
    let again = before.open(cx).await;
    let width = again.in_window(cx, |window, _| window.find("files").bounds().size.width);
    assert!((f32::from(width) - 450.).abs() < 2., "{width:?}");
    // On a page without files the width is not forgotten.
    again.keys("ctrl-shift-n", cx);
    again.let_time_pass(cx);
    again.let_time_pass(cx);
    assert!(is_written(450.));
}

// Its menu.

#[gpui_kit::test]
async fn a_file_gets_another_name(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("f2", cx);
    window.until_seen("file name", cx);
    // None of these is a name.
    for wrong in ["", "a/b", "..", " "] {
        window.fill("file name", wrong, cx);
        window.keys("enter", cx);
        window.let_time_pass(cx);
        assert!(window.sees("file name", cx), "{wrong:?}");
    }
    window.fill("file name", "заметки 2.txt", cx);
    window.keys("enter", cx);
    window.until_file("заметки 2.txt", cx);
    assert!(!window.file("notes.txt", cx));
    assert_eq!(window.picked(cx), ["заметки 2.txt"]);
    assert_eq!(tree.read("/home/me/заметки 2.txt").unwrap(), b"12345");
}

#[gpui_kit::test]
async fn a_name_that_is_taken_is_refused(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("f2", cx);
    window.fill("file name", "site", cx);
    window.keys("enter", cx);
    window.until_seen("files complaint", cx);
    window.until_file("notes.txt", cx);
    // It stays until the next wish, also after the folder was read again.
    window.let_time_pass(cx);
    assert!(window.sees("files complaint", cx));
}

#[gpui_kit::test]
async fn a_folder_is_made_from_the_menu(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    window.until_file("notes.txt", cx);
    window.right_click("file notes.txt", cx);
    assert_eq!(window.picked(cx), ["notes.txt"]);
    window.click_label("New Folder…", cx);
    window.let_time_pass(cx);
    window.types("logs", cx);
    window.keys("enter", cx);
    window.until_file("logs", cx);
    assert!(tree.has("/home/me/logs"));
    assert_eq!(window.picked(cx), ["logs"]);
}

#[gpui_kit::test]
async fn the_menu_copies_the_path(cx: &mut TestAppContext) {
    let (_before, window) = open(&home(), cx).await;
    window.until_file("notes.txt", cx);
    window.right_click("file notes.txt", cx);
    window.click_label("Copy Path", cx);
    let text = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(text.as_deref(), Some("/home/me/notes.txt"));
}

#[gpui_kit::test]
async fn the_menu_keeps_what_is_picked(cx: &mut TestAppContext) {
    let (_before, window) = open(&home(), cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.pick("site", Modifiers::control(), cx);
    window.right_click("file site", cx);
    assert_eq!(window.picked(cx), ["site", "notes.txt"]);
    // There is no name for two.
    window.in_window(cx, |window, _| {
        assert!(window.try_find_by_label("Delete…").is_some());
        assert!(window.try_find_by_label("Rename…").is_none());
    });
}

#[gpui_kit::test]
async fn deleting_asks_first(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/home/me/site/style.css", vec![0; 2047]);
    let (_before, window) = open(&tree, cx).await;
    window.pick("site", Modifiers::default(), cx);
    window.keys("delete", cx);
    window.until_seen("delete these", cx);
    window.until_seen("2 files, 2.0 KB", cx);
    // Enter is the safe way.
    window.presses("enter", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("delete these", cx));
    assert!(tree.has("/home/me/site/index.html"));
    // The keys are in the list again.
    window.keys("delete", cx);
    window.until_seen("delete these", cx);
    window.click("yes delete", cx);
    window.until("it is gone", cx, |cx| !window.file("site", cx));
    assert!(!tree.has("/home/me/site"));
    assert!(window.file("notes.txt", cx));
}

#[gpui_kit::test]
async fn delete_with_the_keys_alone(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("delete", cx);
    window.until_seen("delete these", cx);
    window.keys("shift-tab", cx);
    window.presses("enter", cx);
    window.until("it is gone", cx, |cx| !window.file("notes.txt", cx));
    assert!(!tree.has("/home/me/notes.txt"));
}

#[gpui_kit::test]
async fn a_server_may_refuse_to_delete(cx: &mut TestAppContext) {
    let tree = home();
    tree.set_mode("/home/me", 0o555);
    let (_before, window) = open(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("delete", cx);
    window.click("yes delete", cx);
    window.until_seen("files complaint", cx);
    window.let_time_pass(cx);
    assert!(window.file("notes.txt", cx));
}

#[gpui_kit::test]
async fn the_terminal_keeps_its_own_delete(cx: &mut TestAppContext) {
    let (_before, window) = open(&home(), cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("escape", cx);
    window.keys("delete", cx);
    window.keys("f2", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("delete these", cx));
    assert!(!window.sees("file name", cx));
}
