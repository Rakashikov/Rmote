//! Drives the panel with the files of a server.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui_kit::{
    AppContext as _, ExternalPaths, FileDropEvent, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, PlatformInput, SharedString, TestAppContext, VisualTestContext,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use rmote::{actions::Quit, place::Place};
use rmote_core::{Change, State, Store, Transfer, Way};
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
    window.let_time_pass(cx);
    window.keys("enter", cx);
    window.until_path("/home/me/logs", cx);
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

// What goes up and down.

/// So big and so slow that a test sees it on its way.
fn slow(tree: &Tree) {
    tree.quirk(|quirks| quirks.pause = Duration::from_millis(60));
}

const BIG: usize = 12 << 20;

impl Fixture {
    /// Something on this computer.
    fn here(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.folder.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn drop_on(&self, id: &str, paths: &[&Path], cx: &mut TestAppContext) {
        // Before the first folder is there, nothing can go into it.
        self.until("a folder", cx, |cx| !self.path(cx).is_empty());
        let id = SharedString::from(id.to_owned());
        self.until(&id, cx, |cx| self.sees(id.clone(), cx));
        let position = self.in_window(cx, |window, _| window.find(id).bounds().center());
        let paths = ExternalPaths(paths.iter().map(|path| path.to_path_buf()).collect());
        // One after the other, as Windows sends them.
        for event in [
            FileDropEvent::Entered { position, paths },
            FileDropEvent::Pending { position },
            FileDropEvent::Submit { position },
        ] {
            self.in_window(cx, |window, cx| {
                window.dispatch_event(PlatformInput::FileDrop(event), cx);
            });
        }
    }

    fn transfers(&self, cx: &mut TestAppContext) -> Vec<Transfer> {
        self.view.read_with(cx, |view, cx| {
            let panel = view.file_panel(cx).unwrap().read(cx);
            panel.transfers(cx).to_vec()
        })
    }

    fn until_transfer(&self, what: &str, cx: &mut TestAppContext, is_so: impl Fn(&State) -> bool) {
        self.until(what, cx, |cx| {
            let transfers = self.transfers(cx);
            transfers.last().is_some_and(|one| is_so(&one.state))
        });
    }

    fn until_done(&self, cx: &mut TestAppContext) {
        self.until("done", cx, |cx| {
            let transfers = self.transfers(cx);
            let is_done = |one: &Transfer| matches!(one.state, State::Done { .. });
            !transfers.is_empty() && transfers.iter().all(is_done)
        });
    }

    fn summary(&self, cx: &mut TestAppContext) -> String {
        self.view.read_with(cx, |view, cx| view.summary(cx))
    }
}

#[gpui_kit::test]
async fn dropped_files_go_into_the_folder_in_sight(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    let one = window.here("one.txt", b"one");
    window.here("dir/two.txt", b"two");
    let dir = window.folder.path().join("dir");
    window.drop_on("file list", &[&one, &dir], cx);
    window.until_done(cx);
    window.until_file("one.txt", cx);
    window.until_file("dir", cx);
    assert_eq!(tree.read("/home/me/dir/two.txt").unwrap(), b"two");
    assert_eq!(window.picked(cx), ["notes.txt"]);
}

#[gpui_kit::test]
async fn dropped_on_a_folder_they_go_into_it(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    let one = window.here("one.txt", b"one");
    window.drop_on("file site", &[&one], cx);
    window.until_done(cx);
    assert!(tree.has("/home/me/site/one.txt"));
    assert!(!tree.has("/home/me/one.txt"));
    // A file is no folder, so it goes beside it.
    let two = window.here("two.txt", b"two");
    window.drop_on("file notes.txt", &[&two], cx);
    window.until_file("two.txt", cx);
}

#[gpui_kit::test]
async fn the_terminal_takes_no_files(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    window.until_file("notes.txt", cx);
    let one = window.here("one.txt", b"one");
    window.drop_on("terminal", &[&one], cx);
    window.let_time_pass(cx);
    assert!(window.transfers(cx).is_empty());
}

#[gpui_kit::test]
async fn files_to_upload_can_be_chosen(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    window.until_file("notes.txt", cx);
    let one = window.here("one.txt", b"one");
    window.click("upload", cx);
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && options.multiple);
        Some(vec![one])
    });
    window.until_file("one.txt", cx);
}

#[gpui_kit::test]
async fn downloads_ask_once_where_to(cx: &mut TestAppContext) {
    let (before, window) = open(&home(), cx).await;
    let folder = window.folder.path().join("downloads");
    fs::create_dir(&folder).unwrap();
    window.pick("notes.txt", Modifiers::default(), cx);
    window.click("download", cx);
    window.until("the question", cx, |cx| cx.did_prompt_for_paths());
    let chosen = folder.clone();
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.multiple);
        Some(vec![chosen])
    });
    window.until_done(cx);
    assert_eq!(fs::read(folder.join("notes.txt")).unwrap(), b"12345");
    // Not a second time, and a whole folder comes, too.
    window.pick("site", Modifiers::default(), cx);
    window.click("download", cx);
    window.until("the folder", cx, |_| {
        folder.join("site/index.html").is_file()
    });
    assert!(!cx.did_prompt_for_paths());
    // It is remembered.
    let places = Store::<Place>::new(before.files().join("session.json"));
    window.let_time_pass(cx);
    window.until("the place", cx, |_| {
        places.read().unwrap().downloads.as_ref() == Some(&folder)
    });
    // Another folder for once does not change that.
    window.right_click("file site", cx);
    window.click_label("Download to…", cx);
    window.until("the question", cx, |cx| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    window.let_time_pass(cx);
    assert_eq!(places.read().unwrap().downloads, Some(folder.clone()));
    // A folder that is gone is asked for again.
    fs::remove_dir_all(&folder).unwrap();
    window.click("download", cx);
    window.until("the question", cx, |cx| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
}

#[gpui_kit::test]
async fn a_transfer_can_be_stopped_and_begun_again(cx: &mut TestAppContext) {
    let tree = home();
    slow(&tree);
    let (_before, window) = open(&tree, cx).await;
    let big = window.here("big", &vec![7; BIG]);
    window.drop_on("file list", &[&big], cx);
    window.until_transfer(
        "a part of it",
        cx,
        |state| matches!(state, State::Runs { done, .. } if *done > 0),
    );
    assert_eq!(window.summary(cx), "1 host connected, 1 transfer running");
    window.click("cancel", cx);
    window.until_transfer("the end", cx, |state| *state == State::Cancelled);
    assert_eq!(window.summary(cx), "1 host connected");
    tree.quirk(|quirks| quirks.pause = Duration::ZERO);
    window.click("Try again", cx);
    window.until_done(cx);
    assert_eq!(tree.read("/home/me/big").unwrap().len(), BIG);
    window.click("clear transfers", cx);
    window.until("an empty list", cx, |cx| !window.sees("transfers", cx));
}

#[gpui_kit::test]
async fn a_name_that_is_there_already_is_a_question(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    let new = window.here("notes.txt", b"new");
    window.drop_on("file list", &[&new], cx);
    window.until_seen("clash", cx);
    // Enter loses nothing.
    window.presses("enter", cx);
    window.until_file("notes (2).txt", cx);
    assert_eq!(tree.read("/home/me/notes.txt").unwrap(), b"12345");
    window.let_time_pass(cx);
    window.drop_on("file list", &[&new], cx);
    window.click("clash replace", cx);
    window.until_done(cx);
    assert_eq!(tree.read("/home/me/notes.txt").unwrap(), b"new");
}

/// The server went away in the middle of an upload.
async fn cut_off(tree: &Tree, cx: &mut TestAppContext) -> (Before, Fixture) {
    slow(tree);
    let (before, window) = open(tree, cx).await;
    let big = window.here("big", &vec![7; BIG / 2]);
    window.drop_on("file list", &[&big], cx);
    window.until_transfer(
        "a start",
        cx,
        |state| matches!(state, State::Runs { done, .. } if *done > 0),
    );
    before.server.stay_away(true);
    before.server.hang_up();
    window.until_seen("connection lost", cx);
    tree.quirk(|quirks| quirks.pause = Duration::ZERO);
    (before, window)
}

#[gpui_kit::test]
async fn another_way_to_sign_in_does_not_lose_the_queue(cx: &mut TestAppContext) {
    let tree = home();
    let (before, window) = cut_off(&tree, cx).await;
    let mut web = window.hosts(cx).hosts()[0].clone();
    web.way = Way::Password;
    window.change(Change::Put(web), cx);
    assert_eq!(window.transfers(cx).len(), 1);
    before.server.stay_away(false);
    // The keys do not count any more.
    window.until_seen("sign in", cx);
    window.click("sign in", cx);
    window.until_seen("password", cx);
    window.fill("password", "right", cx);
    window.keys("enter", cx);
    window.until_done(cx);
    assert_eq!(tree.read("/home/me/big").unwrap().len(), BIG / 2);
}

#[gpui_kit::test]
async fn another_address_does_not_lose_the_queue(cx: &mut TestAppContext) {
    let tree = home();
    let (before, window) = cut_off(&tree, cx).await;
    let mut web = window.hosts(cx).hosts()[0].clone();
    web.address = "me@127.0.0.1:1".parse().unwrap();
    window.change(Change::Put(web), cx);
    assert_eq!(window.transfers(cx).len(), 1);
    before.server.stay_away(false);
    window.until_done(cx);
    assert_eq!(tree.read("/home/me/big").unwrap().len(), BIG / 2);
}

#[gpui_kit::test]
async fn a_double_click_answers_only_one_question(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/home/me/a", "old");
    tree.file("/home/me/b", "old");
    let (_before, window) = open(&tree, cx).await;
    let (a, b) = (window.here("a", b"new"), window.here("b", b"new"));
    window.drop_on("file list", &[&a, &b], cx);
    window.click("clash replace", cx);
    let is_done = |one: &Transfer| matches!(one.state, State::Done { .. });
    window.until("the first", cx, |cx| {
        window.transfers(cx).iter().any(is_done)
    });
    window.until_seen("clash", cx);
    window.let_time_pass(cx);
    // The second half of the click comes to the next question.
    window.in_window(cx, |window, cx| {
        let position = window.find("clash replace").bounds().center();
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        let down = MouseDownEvent {
            button,
            position,
            modifiers,
            click_count: 2,
            first_mouse: false,
        };
        window.dispatch_event(PlatformInput::MouseDown(down), cx);
        let up = MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: 2,
        };
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    });
    window.let_time_pass(cx);
    assert!(window.sees("clash", cx));
    let replaced = ["/home/me/a", "/home/me/b"].map(|name| tree.read(name).unwrap() == b"new");
    assert_eq!(replaced.iter().filter(|is_new| **is_new).count(), 1);
}

#[gpui_kit::test]
async fn leaving_from_a_question_asks_about_the_rest(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = open(&tree, cx).await;
    let new = window.here("notes.txt", b"new");
    window.drop_on("file list", &[&new], cx);
    window.until_seen("clash", cx);
    window.let_time_pass(cx);
    window.in_window(cx, |window, cx| window.dispatch_action(Box::new(Quit), cx));
    window.let_time_pass(cx);
    window.until_seen("still running", cx);
}

#[gpui_kit::test]
async fn enter_opens_what_is_picked(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/home/me/work/index.php", "1");
    let (_before, window) = open(&tree, cx).await;
    window.pick("site", Modifiers::default(), cx);
    window.pick("work", Modifiers::control(), cx);
    window.pick("work", Modifiers::control(), cx);
    assert_eq!(window.picked(cx), ["site"]);
    window.keys("enter", cx);
    window.until_file("index.html", cx);
}

#[gpui_kit::test]
async fn one_answer_can_be_for_the_rest(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/home/me/a", "old");
    tree.file("/home/me/b", "old");
    let (_before, window) = open(&tree, cx).await;
    let (a, b) = (window.here("a", b"new"), window.here("b", b"new"));
    window.drop_on("file list", &[&a, &b], cx);
    window.until_seen("clash", cx);
    window.click("for all", cx);
    window.click("clash replace", cx);
    window.until_done(cx);
    for name in ["/home/me/a", "/home/me/b"] {
        assert_eq!(tree.read(name).unwrap(), b"new");
    }
}

#[gpui_kit::test]
async fn a_question_does_not_come_between_somebody_and_their_terminal(cx: &mut TestAppContext) {
    let tree = home();
    slow(&tree);
    tree.file("/home/me/z", "old");
    let (_before, window) = open(&tree, cx).await;
    let (big, z) = (
        window.here("big", &vec![7; BIG / 4]),
        window.here("dir/z", b"new"),
    );
    window.drop_on("file list", &[&big], cx);
    window.drop_on("file list", &[&z], cx);
    window.keys("escape", cx);
    window.until_transfer("the question", cx, |state| {
        matches!(state, State::Asks { .. })
    });
    window.let_time_pass(cx);
    assert!(!window.sees("clash", cx));
    window.command("echo here", cx);
    window.until_row("here", cx);
    window.click("Answer", cx);
    window.until_seen("clash", cx);
    // Escape puts it off, and it does not come back by itself.
    window.keys("escape", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("clash", cx));
    window.click("Answer", cx);
    window.click("clash skip", cx);
    window.until_transfer("the end", cx, State::is_over);
    assert_eq!(tree.read("/home/me/z").unwrap(), b"old");
}

#[gpui_kit::test]
async fn an_answer_counts_also_while_the_connection_is_lost(cx: &mut TestAppContext) {
    let tree = home();
    let (before, window) = open(&tree, cx).await;
    let new = window.here("notes.txt", b"new");
    window.drop_on("file list", &[&new], cx);
    window.until_seen("clash", cx);
    before.server.stay_away(true);
    before.server.hang_up();
    window.until_seen("connection lost", cx);
    window.click("clash replace", cx);
    window.let_time_pass(cx);
    assert_eq!(tree.read("/home/me/notes.txt").unwrap(), b"12345");
    before.server.stay_away(false);
    window.until_done(cx);
    assert_eq!(tree.read("/home/me/notes.txt").unwrap(), b"new");
}

#[gpui_kit::test]
async fn a_failure_says_why(cx: &mut TestAppContext) {
    let tree = home();
    tree.set_mode("/home/me/site", 0o555);
    let (_before, window) = open(&tree, cx).await;
    let one = window.here("one.txt", b"one");
    window.drop_on("file site", &[&one], cx);
    window.until_transfer("the reason", cx, |state| matches!(state, State::Failed(_)));
    tree.set_mode("/home/me/site", 0o755);
    window.click("Try again", cx);
    window.until_done(cx);
    assert!(tree.has("/home/me/site/one.txt"));
}

#[gpui_kit::test]
async fn closing_the_last_tab_asks_first(cx: &mut TestAppContext) {
    let tree = home();
    slow(&tree);
    let (_before, window) = open(&tree, cx).await;
    let big = window.here("big", &vec![7; BIG]);
    window.drop_on("file list", &[&big], cx);
    window.until_transfer("a start", cx, |state| matches!(state, State::Runs { .. }));
    // Another tab on the server keeps it going.
    window.keys("ctrl-shift-d", cx);
    window.keys("ctrl-shift-w", cx);
    assert_eq!(window.count(cx), 1);
    assert!(!window.sees("still running", cx));
    window.keys("ctrl-shift-w", cx);
    window.until_seen("still running", cx);
    window.presses("enter", cx);
    window.let_time_pass(cx);
    assert_eq!(window.count(cx), 1);
    window.keys("ctrl-shift-w", cx);
    window.click("stop and close", cx);
    window.until("no tab", cx, |cx| window.count(cx) == 0);
    window.until("nothing left", cx, |_| {
        tree.paths("/home/me") == home().paths("/home/me")
    });
}

#[gpui_kit::test]
async fn closing_the_window_asks_first(cx: &mut TestAppContext) {
    let tree = home();
    slow(&tree);
    let (_before, window) = open(&tree, cx).await;
    let mut close = VisualTestContext::from_window(window.window, cx);
    let big = window.here("big", &vec![7; BIG]);
    window.drop_on("file list", &[&big], cx);
    window.until_transfer("a start", cx, |state| matches!(state, State::Runs { .. }));
    assert!(!close.simulate_close());
    window.until_seen("still running", cx);
    // Once is enough.
    assert!(!close.simulate_close());
    window.click("keep running", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("still running", cx));
    assert!(!close.simulate_close());
    window.click("stop and close", cx);
    let start = Instant::now();
    while cx.update_window(window.window, |_, _, _| {}).is_ok() {
        assert!(start.elapsed() < window::PATIENCE);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(tree.paths("/home/me"), home().paths("/home/me"));
}

#[gpui_kit::test]
async fn an_idle_window_closes_at_once(cx: &mut TestAppContext) {
    let (_before, window) = open(&home(), cx).await;
    window.until_file("notes.txt", cx);
    assert!(VisualTestContext::from_window(window.window, cx).simulate_close());
}
