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
use rmote::{actions::Quit, opener::How, place::Place};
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
async fn the_first_row_leads_up(cx: &mut TestAppContext) {
    let (_before, window) = open(&home(), cx).await;
    window.enter("site", cx);
    window.until_file("index.html", cx);
    window.click("one up", cx);
    assert!(window.picked(cx).is_empty());
    window.keys("ctrl-a", cx);
    assert_eq!(window.picked(cx), ["index.html"], "it is no file");
    window.in_window(cx, |window, cx| window.double_click("one up", cx));
    window.until_path("/home/me", cx);
    // Now with the keys alone.
    window.pick("site", Modifiers::default(), cx);
    window.keys("up", cx);
    assert!(window.picked(cx).is_empty());
    window.keys("down", cx);
    assert_eq!(window.picked(cx), ["site"]);
    window.keys("up enter", cx);
    window.until_path("/home", cx);
    window.keys("backspace", cx);
    window.until_path("/", cx);
    assert!(!window.sees("one up", cx), "there is nothing above");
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
    window.until("the width", cx, |_| is_written(470.));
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
    assert!(!window.sees("drop here", cx));
    window.until_file("one.txt", cx);
    window.until_file("dir", cx);
    assert_eq!(tree.read("/home/me/dir/two.txt").unwrap(), b"two");
    assert_eq!(window.picked(cx), ["notes.txt"]);
}

#[gpui_kit::test]
async fn the_place_to_drop_shows_only_while_files_are_dragged(cx: &mut TestAppContext) {
    let (_before, window) = open(&home(), cx).await;
    window.until_file("notes.txt", cx);
    let one = window.here("one.txt", b"one");
    let send = |event, cx: &mut TestAppContext| {
        window.in_window(cx, |window, cx| {
            window.dispatch_event(PlatformInput::FileDrop(event), cx);
        });
        window.let_time_pass(cx);
    };
    let middle = |id: &'static str, cx: &mut TestAppContext| {
        window.in_window(cx, |window, _| window.find(id).bounds().center())
    };
    let is_shown = |cx: &mut TestAppContext| window.sees("drop here", cx);
    assert!(!is_shown(cx));
    // Already over the terminal it tells where they can go.
    let position = middle("terminal", cx);
    let paths = ExternalPaths([one].into_iter().collect());
    send(FileDropEvent::Entered { position, paths }, cx);
    assert!(is_shown(cx));
    let whole = window.in_window(cx, |window, _| {
        window.find("drop here").bounds() == window.find("files").bounds()
    });
    assert!(whole, "it covers the whole panel");
    let position = middle("file site", cx);
    send(FileDropEvent::Pending { position }, cx);
    assert!(window.sees("drop into /home/me/site", cx));
    let position = middle("file notes.txt", cx);
    send(FileDropEvent::Pending { position }, cx);
    assert!(window.sees("drop into /home/me", cx));
    send(FileDropEvent::Exited, cx);
    assert!(!is_shown(cx));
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
    window.click_label("Download To…", cx);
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
    // Its speed follows as soon as it is known.
    let summary = window.summary(cx);
    assert!(summary.starts_with("1 server connected, 1 transfer running"));
    window.click("cancel", cx);
    window.until_transfer("the end", cx, |state| *state == State::Cancelled);
    assert_eq!(window.summary(cx), "1 server connected");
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
async fn the_last_pane_of_a_server_asks_first(cx: &mut TestAppContext) {
    let tree = home();
    slow(&tree);
    let (_before, window) = open(&tree, cx).await;
    window.keys("alt-shift--", cx);
    window.prompt(cx);
    let big = window.here("big", &vec![7; BIG]);
    window.drop_on("file list", &[&big], cx);
    window.until_transfer("a start", cx, |state| matches!(state, State::Runs { .. }));
    let panes = |cx: &mut TestAppContext| {
        let terminals = window.view.read_with(cx, |view, _| view.terminals());
        terminals.len()
    };
    // The other pane keeps the connection, and with it the files.
    window.keys("ctrl-shift-w", cx);
    assert_eq!(panes(cx), 1);
    assert!(!window.sees("still running", cx));
    window.keys("ctrl-shift-w", cx);
    window.until_seen("still running", cx);
    assert_eq!(window.count(cx), 1);
    window.click("stop and close", cx);
    window.until("no tab", cx, |cx| window.count(cx) == 0);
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

// More about a file, and more to do with it.

/// A panel that has room for every column.
async fn wide(tree: &Tree, cx: &mut TestAppContext) -> (Before, Fixture) {
    prepare(cx);
    let before = Before::new();
    before.server.rule(|rules| rules.files = Some(tree.clone()));
    fs::create_dir_all(before.files()).unwrap();
    let place = Place {
        files_width: Some(700.),
        ..Place::default()
    };
    Store::new(before.files().join("session.json"))
        .replace(&place)
        .unwrap();
    let window = before.open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.until_file("notes.txt", cx);
    window.let_time_pass(cx);
    (before, window)
}

impl Fixture {
    fn order(&self, names: &[&str], cx: &mut TestAppContext) -> Vec<String> {
        let mut places: Vec<_> = names
            .iter()
            .map(|name| {
                let id = SharedString::from(format!("file {name}"));
                let top = self.in_window(cx, |window, _| window.find(id).bounds().top());
                (top, (*name).to_owned())
            })
            .collect();
        places.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        places.into_iter().map(|(_, name)| name).collect()
    }

    fn choose(&self, name: &str, entry: &str, cx: &mut TestAppContext) {
        self.right_click(SharedString::from(format!("file {name}")), cx);
        self.click_label(entry, cx);
        self.let_time_pass(cx);
    }

    fn opened(&self) -> Vec<(How, PathBuf)> {
        self.opened.borrow().clone()
    }
}

#[gpui_kit::test]
async fn a_head_sorts(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/home/me/big.log", "1234567890");
    tree.file("/home/me/a.txt", "1");
    let (_before, window) = wide(&tree, cx).await;
    let names = ["site", "a.txt", "big.log", "notes.txt"];
    assert_eq!(window.order(&names, cx), names);
    window.pick("notes.txt", Modifiers::default(), cx);
    window.click("sort Size", cx);
    // The largest first: that is what people look for.
    let by_size = ["site", "big.log", "notes.txt", "a.txt"];
    assert_eq!(window.order(&names, cx), by_size);
    assert_eq!(window.picked(cx), ["notes.txt"], "it stays picked");
    window.click("sort Size", cx);
    assert_eq!(
        window.order(&names, cx),
        ["site", "a.txt", "notes.txt", "big.log"]
    );
}

#[gpui_kit::test]
async fn a_narrow_panel_drops_columns(cx: &mut TestAppContext) {
    let (_before, window) = wide(&home(), cx).await;
    for head in ["Name", "Size", "Type", "Changed", "Rights", "Owner"] {
        assert!(window.sees(format!("sort {head}"), cx), "{head}");
    }
    let window = Fixture::open(cx).await;
    window.server.rule(|rules| rules.files = Some(home()));
    window.befriend();
    window.connect(cx);
    window.until_file("notes.txt", cx);
    window.let_time_pass(cx);
    assert!(window.sees("sort Size", cx));
    assert!(!window.sees("sort Owner", cx));
}

#[gpui_kit::test]
async fn hidden_files_hide(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/home/me/.bashrc", "1");
    let (_before, window) = wide(&tree, cx).await;
    window.until_file(".bashrc", cx);
    window.click("hidden files", cx);
    window.let_time_pass(cx);
    assert!(!window.file(".bashrc", cx) && window.file("notes.txt", cx));
    window.click("hidden files", cx);
    window.until_file(".bashrc", cx);
}

#[gpui_kit::test]
async fn a_picked_file_is_told_in_words(cx: &mut TestAppContext) {
    let tree = home();
    tree.set_mode("/home/me/notes.txt", 0o640);
    let (_before, window) = wide(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.until_seen("picked file", cx);
    assert!(!window.sees("picked file warning", cx));
    assert!(window.sees("picked rights rw-r----- 640", cx));
    window.click("picked file edit", cx);
    window.until("the editor", cx, |_| !window.opened().is_empty());
}

#[gpui_kit::test]
async fn a_picture_opens_and_is_not_edited_as_text(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/home/me/cat.png", "1");
    let (_before, window) = wide(&tree, cx).await;
    window.until_file("cat.png", cx);
    window.pick("cat.png", Modifiers::default(), cx);
    window.until_seen("picked file", cx);
    assert!(!window.sees("picked file edit", cx));
    window.click("picked file open", cx);
    window.until("the viewer", cx, |_| !window.opened().is_empty());
}

#[gpui_kit::test]
async fn the_whole_menu_of_a_file_is_in_sight(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = wide(&tree, cx).await;
    window.until_file("notes.txt", cx);
    window.pick("notes.txt", Modifiers::default(), cx);
    window.right_click("file notes.txt", cx);
    window.let_time_pass(cx);
    window.click_label("Rights and Properties…", cx);
    window.until_seen("properties", cx);
}

#[gpui_kit::test]
async fn a_file_open_to_everybody_is_marked(cx: &mut TestAppContext) {
    let tree = home();
    tree.set_mode("/home/me/notes.txt", 0o777);
    tree.link("/home/me/there", "/home/me/notes.txt");
    let (_before, window) = wide(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.until_seen("picked file warning", cx);
    window.click("picked file download", cx);
    window.until("the question", cx, |cx| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    window.pick("there", Modifiers::default(), cx);
    window.until_seen("picked file", cx);
    assert!(
        !window.sees("picked file warning", cx),
        "the rights of a link mean nothing"
    );
}

#[gpui_kit::test]
async fn cut_and_paste_moves(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = wide(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("ctrl-x", cx);
    window.enter("site", cx);
    window.until_file("index.html", cx);
    window.keys("ctrl-v", cx);
    window.until_file("notes.txt", cx);
    assert!(tree.has("/home/me/site/notes.txt") && !tree.has("/home/me/notes.txt"));
    // It cannot be moved twice.
    window.keys("ctrl-v", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("files complaint", cx));
}

#[gpui_kit::test]
async fn copy_and_paste_copies(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = wide(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("ctrl-c", cx);
    window.keys("ctrl-v", cx);
    window.until_file("notes (2).txt", cx);
    window.keys("ctrl-v", cx);
    window.until_file("notes (3).txt", cx);
    assert!(tree.has("/home/me/notes.txt"));
}

#[gpui_kit::test]
async fn the_menu_does_what_it_says(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = wide(&tree, cx).await;
    window.choose("notes.txt", "Make a Copy", cx);
    window.until_file("notes (2).txt", cx);
    window.choose("notes.txt", "New File…", cx);
    window.fill("file name", "empty.conf", cx);
    window.keys("enter", cx);
    window.until_file("empty.conf", cx);
    window.choose("site", "Pack Into an Archive", cx);
    window.until_file("site.tar.gz", cx);
    window.choose("notes.txt", "Move To…", cx);
    window.fill("file name", "/home/me/site", cx);
    window.keys("enter", cx);
    window.until("the move", cx, |_| tree.has("/home/me/site/notes.txt"));
    let before = window.count(cx);
    window.until_file("site", cx);
    window.choose("site", "Open in a New Terminal", cx);
    assert_eq!(window.count(cx), before + 1);
    let wanted = "cd '/home/me/site'";
    window.until("the folder", cx, |_| {
        let commands = window.server.commands();
        commands.iter().any(|command| command.starts_with(wanted))
    });
}

#[gpui_kit::test]
async fn a_file_is_edited_here_and_goes_back(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = wide(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("f4", cx);
    window.until("the editor", cx, |_| !window.opened().is_empty());
    let (how, file) = window.opened().remove(0);
    assert_eq!(how, How::Edit);
    assert_eq!(fs::read(&file).unwrap(), b"12345");
    window.until_seen("edited files", cx);
    fs::write(&file, "changed").unwrap();
    window.until("the way back", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        tree.read("/home/me/notes.txt") == Some(b"changed".to_vec())
    });
    // Somebody else writes, too.
    tree.rewrite("/home/me/notes.txt", b"theirs");
    fs::write(&file, "mine again").unwrap();
    window.until("the question", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        window.sees("send mine", cx)
    });
    assert_eq!(tree.read("/home/me/notes.txt"), Some(b"theirs".to_vec()));
    window.click("send mine", cx);
    window.until("mine", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        tree.read("/home/me/notes.txt") == Some(b"mine again".to_vec())
    });
    window.click("stop editing", cx);
    window.until("the end", cx, |cx| {
        !window.sees("edited files", cx) && !file.exists()
    });
}

#[gpui_kit::test]
async fn enter_opens_a_file_to_read(cx: &mut TestAppContext) {
    let (_before, window) = wide(&home(), cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("enter", cx);
    window.until("the program", cx, |_| !window.opened().is_empty());
    let (how, file) = window.opened().remove(0);
    assert_eq!(how, How::View);
    assert!(fs::metadata(file).unwrap().permissions().readonly());
    assert!(!window.sees("edited files", cx));
}

#[gpui_kit::test]
async fn rights_can_be_ticked_or_typed(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = wide(&tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("alt-enter", cx);
    window.until_seen("properties", cx);
    let number = |window: &Fixture, cx: &mut TestAppContext| {
        window.in_window(cx, |window, _| {
            window.try_find("rights 644").is_some() || window.try_find("rights 744").is_some()
        })
    };
    assert!(number(&window, cx));
    // Owner, run.
    window.click("right 0o100", cx);
    assert!(window.sees("rights 744", cx));
    window.fill("rights number", "9x", cx);
    window.click("apply rights", cx);
    assert!(window.sees("wrong rights", cx));
    window.fill("rights number", "4711", cx);
    assert!(window.sees("rights 4711", cx));
    window.click("apply rights", cx);
    window.until("the change", cx, |_| {
        tree.mode("/home/me/notes.txt") == 0o4711
    });
}

#[gpui_kit::test]
async fn several_files_get_rights_together(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/home/me/run.sh", "123");
    tree.set_mode("/home/me/run.sh", 0o755);
    let (_before, window) = wide(&tree, cx).await;
    window.until_file("run.sh", cx);
    window.pick("notes.txt", Modifiers::default(), cx);
    window.pick("run.sh", Modifiers::control(), cx);
    window.choose("run.sh", "Rights and Properties…", cx);
    window.until_seen("properties", cx);
    assert!(window.sees("rights mixed", cx));
    // They differ in who may run them, and that stays so.
    window.click("right 0o4", cx);
    window.click("right 0o20", cx);
    window.click("apply rights", cx);
    window.until("the change", cx, |_| tree.mode("/home/me/run.sh") == 0o771);
    assert_eq!(tree.mode("/home/me/notes.txt"), 0o660);
    window.until("the end", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        !window.sees("properties", cx)
    });
}

#[gpui_kit::test]
async fn rights_go_to_everything_in_a_folder(cx: &mut TestAppContext) {
    let tree = home();
    tree.file("/home/me/site/closed", "1");
    tree.lock_away("/home/me/site/closed");
    let (_before, window) = wide(&tree, cx).await;
    window.pick("site", Modifiers::default(), cx);
    window.keys("alt-enter", cx);
    window.until_seen("inside counted", cx);
    window.fill("rights number", "700", cx);
    window.click("inside files", cx);
    window.click("apply rights", cx);
    window.until_seen("unchanged files", cx);
    assert_eq!(tree.mode("/home/me/site"), 0o700);
    assert_eq!(tree.mode("/home/me/site/index.html"), 0o600);
    assert!(!window.sees("apply rights", cx), "it is over");
    window.keys("escape", cx);
    window.until("the end", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        !window.sees("properties", cx)
    });
}

// Questions that say what happens.

/// A slow upload has begun, and somebody wants the tab closed.
async fn half_done(tree: &Tree, cx: &mut TestAppContext) -> (Before, Fixture) {
    slow(tree);
    let (before, window) = open(tree, cx).await;
    let big = window.here("big", &vec![7; BIG]);
    window.drop_on("file list", &[&big], cx);
    window.until_transfer("a start", cx, |state| matches!(state, State::Runs { .. }));
    window.keys("ctrl-shift-w", cx);
    window.until_seen("still running", cx);
    assert!(window.sees("on its way big".to_owned(), cx));
    (before, window)
}

#[gpui_kit::test]
async fn close_when_done_closes(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = half_done(&tree, cx).await;
    window.click("close when done", cx);
    window.let_time_pass(cx);
    assert_eq!(window.count(cx), 1);
    tree.quirk(|quirks| quirks.pause = Duration::ZERO);
    window.until("no tab", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        window.count(cx) == 0
    });
    assert_eq!(tree.read("/home/me/big").unwrap().len(), BIG);
}

#[gpui_kit::test]
async fn close_when_done_can_be_taken_back(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = half_done(&tree, cx).await;
    window.click("close when done", cx);
    window.let_time_pass(cx);
    window.keys("ctrl-shift-w", cx);
    window.click("keep running", cx);
    window.let_time_pass(cx);
    tree.quirk(|quirks| quirks.pause = Duration::ZERO);
    window.until_done(cx);
    window.let_time_pass(cx);
    assert_eq!(window.count(cx), 1);
}

#[gpui_kit::test]
async fn close_when_done_stays_after_a_failure(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window) = half_done(&tree, cx).await;
    window.click("close when done", cx);
    window.let_time_pass(cx);
    tree.quirk(|quirks| quirks.room = Some(0));
    window.until_transfer("the reason", cx, |state| matches!(state, State::Failed(_)));
    window.let_time_pass(cx);
    assert_eq!(window.count(cx), 1);
}

/// `notes.txt` in the editor, and the file on this computer.
async fn edited(tree: &Tree, cx: &mut TestAppContext) -> (Before, Fixture, PathBuf) {
    let (before, window) = open(tree, cx).await;
    window.pick("notes.txt", Modifiers::default(), cx);
    window.keys("f4", cx);
    window.until_seen("edited files", cx);
    let (_, file) = window.opened().remove(0);
    (before, window, file)
}

#[gpui_kit::test]
async fn a_tab_with_an_open_file_asks_before_it_closes(cx: &mut TestAppContext) {
    let (_before, window, file) = edited(&home(), cx).await;
    window.keys("ctrl-shift-w", cx);
    window.until_seen("still running", cx);
    window.click("keep running", cx);
    window.let_time_pass(cx);
    assert_eq!(window.count(cx), 1);
    assert!(file.exists());
    window.keys("ctrl-shift-w", cx);
    window.click("stop and close", cx);
    window.until("no tab", cx, |cx| window.count(cx) == 0);
}

#[gpui_kit::test]
async fn two_panes_do_not_count_an_open_file_twice(cx: &mut TestAppContext) {
    let (_before, window, _) = edited(&home(), cx).await;
    window.in_window(cx, |window, cx| {
        window.dispatch_action(Box::new(rmote::actions::SplitRight), cx);
    });
    window.shells(2, cx);
    window.in_window(cx, |window, cx| window.dispatch_action(Box::new(Quit), cx));
    window.until_seen("still open", cx);
    let says = |label: &str, cx: &mut TestAppContext| {
        window.in_window(cx, |window, _| window.try_find_by_label(label).is_some())
    };
    assert!(says("1 file is open in a program here", cx));
}

#[gpui_kit::test]
async fn what_was_not_sent_is_not_thrown_away_by_one_click(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window, file) = edited(&tree, cx).await;
    tree.rewrite("/home/me/notes.txt", b"theirs");
    fs::write(&file, "mine").unwrap();
    window.until("the question", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        window.sees("send mine", cx)
    });
    window.click("stop editing", cx);
    window.until_seen("not sent", cx);
    window.presses("enter", cx);
    window.let_time_pass(cx);
    assert!(window.sees("edited files", cx) && file.exists());
    window.click("stop editing", cx);
    window.click("throw away", cx);
    window.until("the end", cx, |cx| !window.sees("edited files", cx));
}

#[gpui_kit::test]
async fn an_edited_file_does_not_go_to_another_server(cx: &mut TestAppContext) {
    let tree = home();
    let (before, window, file) = edited(&tree, cx).await;
    before.server.stay_away(true);
    before.server.hang_up();
    window.until_seen("connection lost", cx);
    let mut web = window.hosts(cx).hosts()[0].clone();
    web.address = "me@127.0.0.1:1".parse().unwrap();
    window.change(Change::Put(web), cx);
    fs::write(&file, "mine").unwrap();
    before.server.stay_away(false);
    // Where it came from.
    window.until("the way back", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        tree.read("/home/me/notes.txt") == Some(b"mine".to_vec())
    });
}

#[gpui_kit::test]
async fn a_link_shows_no_rights_of_its_own(cx: &mut TestAppContext) {
    let tree = home();
    tree.link("/home/me/a-link", "/home/me/notes.txt");
    let (_before, window) = wide(&tree, cx).await;
    window.pick("a-link", Modifiers::default(), cx);
    window.keys("alt-enter", cx);
    window.until_seen("properties", cx);
    assert!(!window.sees("rights number", cx));
}

#[gpui_kit::test]
async fn a_save_that_fails_is_not_sent_again_at_once(cx: &mut TestAppContext) {
    let tree = home();
    let (_before, window, file) = edited(&tree, cx).await;
    tree.quirk(|quirks| quirks.room = Some(0));
    fs::write(&file, "a longer text").unwrap();
    let failed = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_millis(700));
        window.in_window(cx, |window, _| window.try_find("not sent yet").is_some())
    };
    window.until("the trouble", cx, failed);
    let before = tree.looks();
    for _ in 0..3 {
        window.let_time_pass(cx);
    }
    assert_eq!(tree.looks(), before);
    // Saved once more, it goes at once. And without that after a while.
    tree.quirk(|quirks| quirks.room = None);
    fs::write(&file, "another text").unwrap();
    window.until("the file", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(700));
        tree.read("/home/me/notes.txt") == Some(b"another text".to_vec())
    });
}
