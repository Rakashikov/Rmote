//! A tab with the files of both sides, how tabs look, and shortcuts.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::{fs, path::Path, time::Duration};

use gpui_kit::{
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    TestAppContext, component::WindowExt as _, test::TestWindowExt as _,
};
use rmote::{motion::Motion, settings};
use rmote_core::{Change, Color, Entry, Host, What};
use server::sftp::Tree;
use window::{Before, Fixture, prepare};

/// A server that asks nothing.
fn known(before: &Before, name: &str, change: impl FnOnce(&mut Host)) -> Host {
    let mut host = before.host(name, None);
    change(&mut host);
    let secret = "right".to_owned().into();
    before
        .vault
        .put(&Entry::password(&host.address), &secret)
        .unwrap();
    let put = Change::Put(host.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    host
}

struct Both {
    window: Fixture,
    tree: Tree,
    /// Of this computer.
    here: tempfile::TempDir,
}

impl std::ops::Deref for Both {
    type Target = Fixture;

    fn deref(&self) -> &Fixture {
        &self.window
    }
}

impl Both {
    async fn open(cx: &mut TestAppContext) -> Self {
        Self::open_by(|_| {}, cx).await
    }

    /// The server keeps the rules that it has when it is entered.
    async fn open_by(rule: impl FnOnce(&mut server::Rules), cx: &mut TestAppContext) -> Self {
        prepare(cx);
        let here = tempfile::tempdir().unwrap();
        fs::write(here.path().join("mine.txt"), "mine").unwrap();
        fs::create_dir(here.path().join("folder")).unwrap();
        fs::write(here.path().join("folder/deep.txt"), "deep").unwrap();
        let tree = Tree::default();
        tree.file("/home/me/theirs.txt", "theirs");
        tree.file("/home/me/site/index.html", "1");
        let before = Before::new();
        before.server.rule(|rules| {
            rules.files = Some(tree.clone());
            rule(rules);
        });
        let host = known(&before, "files", |host| host.what = What::Sftp);
        let window = before.open(cx).await;
        window.meet();
        window.click(("host", host.id), cx);
        let this = Self { window, tree, here };
        this.until_seen("file theirs.txt", cx);
        this.go_here(this.here.path(), cx);
        this.until_seen("here mine.txt", cx);
        this
    }

    fn go_here(&self, path: &Path, cx: &mut TestAppContext) {
        self.fill("path here", &path.display().to_string(), cx);
        self.keys("enter", cx);
    }

    fn drag(&self, from: &'static str, to: &'static str, cx: &mut TestAppContext) {
        let place = |id: &'static str, cx: &mut TestAppContext| {
            self.in_window(cx, |window, _| window.find(id).bounds().center())
        };
        let (from, to) = (place(from, cx), place(to, cx));
        let middle = from + (to - from) / 2.;
        self.in_window(cx, |window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: from,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
        });
        for position in [middle, to, to] {
            self.in_window(cx, |window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Modifiers::default(),
                    }),
                    cx,
                );
            });
        }
        self.in_window(cx, |window, cx| {
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: to,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }),
                cx,
            );
        });
    }
}

#[gpui_kit::test]
async fn both_sides_are_in_sight_and_no_shell_begins(cx: &mut TestAppContext) {
    let window = Both::open(cx).await;
    assert!(!window.sees("terminal", cx));
    assert!(window.server.sizes().is_empty(), "a shell was opened");
    // There is nothing to hide here.
    assert!(!window.sees("toggle files", cx));
    window.keys("ctrl-shift-e", cx);
    assert!(window.sees("file theirs.txt", cx));
}

#[gpui_kit::test]
async fn folders_and_disks_of_this_computer_open(cx: &mut TestAppContext) {
    let window = Both::open(cx).await;
    window.in_window(cx, |window, cx| window.double_click("here folder", cx));
    window.until_seen("here deep.txt", cx);
    window.click("up here", cx);
    window.until_seen("here mine.txt", cx);
    window.click("disks", cx);
    let disk = std::env::var("SystemDrive").unwrap();
    let disk: &'static str = Box::leak(format!("here {disk}\\").into_boxed_str());
    window.until_seen(disk, cx);
    window.go_here(Path::new("C:\\no such folder"), cx);
    window.until_seen("complaint here", cx);
    // A half path would mean something else than the user thinks.
    window.go_here(Path::new("C:"), cx);
    window.until_seen("complaint here", cx);
}

#[gpui_kit::test]
async fn the_arrows_send_and_fetch(cx: &mut TestAppContext) {
    let window = Both::open(cx).await;
    window.click("here mine.txt", cx);
    window.click("send", cx);
    window.until_seen("file mine.txt", cx);
    assert_eq!(window.tree.read("/home/me/mine.txt").unwrap(), b"mine");
    window.click("file theirs.txt", cx);
    window.click("fetch", cx);
    // The list on this side sees it by itself.
    window.until_seen("here theirs.txt", cx);
    let text = fs::read_to_string(window.here.path().join("theirs.txt")).unwrap();
    assert_eq!(text, "theirs");
}

#[gpui_kit::test]
async fn files_are_dragged_to_both_sides(cx: &mut TestAppContext) {
    let window = Both::open(cx).await;
    window.drag("here mine.txt", "file theirs.txt", cx);
    window.until_seen("file mine.txt", cx);
    // Into a folder.
    window.drag("here folder", "file site", cx);
    window.until("the folder", cx, |_| {
        window.tree.read("/home/me/site/folder/deep.txt").is_some()
    });
    window.drag("file theirs.txt", "here mine.txt", cx);
    window.until_seen("here theirs.txt", cx);
    window.drag("file site", "here folder", cx);
    window.until("the site", cx, |_| {
        window.here.path().join("folder/site/index.html").exists()
    });
}

#[gpui_kit::test]
async fn what_is_dropped_on_the_first_row_goes_one_folder_up(cx: &mut TestAppContext) {
    let window = Both::open(cx).await;
    let here = window.here.path().to_owned();
    window.in_window(cx, |window, cx| window.double_click("here folder", cx));
    window.until_seen("here deep.txt", cx);
    window.tree.file("/home/me/site/about.txt", "about");
    window.in_window(cx, |window, cx| window.double_click("file site", cx));
    window.until_seen("file index.html", cx);
    // Each side among itself.
    window.drag("file index.html", "one up", cx);
    window.until("the move there", cx, |_| {
        window.tree.has("/home/me/index.html") && !window.tree.has("/home/me/site/index.html")
    });
    window.drag("here deep.txt", "one up here", cx);
    window.until("the move here", cx, |_| {
        here.join("deep.txt").exists() && !here.join("folder/deep.txt").exists()
    });
    // What is there already stays.
    fs::write(here.join("folder/deep.txt"), "another").unwrap();
    window.keys("f5", cx);
    window.until_seen("here deep.txt", cx);
    window.drag("here deep.txt", "one up here", cx);
    window.until_seen("complaint here", cx);
    assert_eq!(fs::read(here.join("deep.txt")).unwrap(), b"deep");
    // What comes in meanwhile does not take the reason away.
    window.drag("file about.txt", "here deep.txt", cx);
    window.until_seen("here about.txt", cx);
    assert!(window.sees("complaint here", cx));
    // And from one side to the other.
    window.drag("here deep.txt", "one up", cx);
    window.until("the upload", cx, |_| window.tree.has("/home/me/deep.txt"));
    window.in_window(cx, |window, cx| window.double_click("one up here", cx));
    window.until_seen("here mine.txt", cx);
}

#[gpui_kit::test]
async fn it_says_that_the_server_works_until_all_is_done(cx: &mut TestAppContext) {
    let window = Both::open(cx).await;
    window.tree.file("/home/me/other.txt", "other");
    window.click("refresh files", cx);
    window.until_seen("file other.txt", cx);
    window
        .tree
        .quirk(|quirks| quirks.works_for = Duration::from_secs(2));
    window.right_click("file theirs.txt", cx);
    window.click_label("Make a Copy", cx);
    window.until_seen("changing files", cx);
    // This one is done at once.
    window.drag("file other.txt", "file site", cx);
    window.until("the move", cx, |cx| !window.sees("file other.txt", cx));
    assert!(window.sees("changing files", cx), "it still copies");
    window.until("the end", cx, |cx| !window.sees("changing files", cx));
}

#[gpui_kit::test]
async fn sparks_fly_when_a_file_is_there_and_not_before(cx: &mut TestAppContext) {
    let window = Both::open(cx).await;
    let lights = |cx: &mut TestAppContext| {
        let effects = window.view.read_with(cx, |view, _| view.effects().clone());
        effects.read_with(cx, |effects, _| effects.count())
    };
    let wait = |cx: &mut TestAppContext| cx.executor().advance_clock(Duration::from_millis(20));
    cx.update(|cx| settings::change(cx, |choices| choices.animations = Motion::Vivid));
    window.until("dark", cx, |cx| lights(cx) == 0);
    window.tree.file("/home/me/big.bin", "x".repeat(600_000));
    window.click("refresh files", cx);
    window.until_seen("file big.bin", cx);
    window
        .tree
        .quirk(|quirks| quirks.pause = Duration::from_millis(60));
    window.click("file big.bin", cx);
    window.click("fetch", cx);
    window.until("a file on its way", cx, |cx| {
        wait(cx);
        assert_eq!(lights(cx), 0, "it is not there yet");
        window.sees("coming here", cx)
    });
    window.tree.quirk(|quirks| quirks.pause = Duration::ZERO);
    window.until("sparks", cx, |cx| {
        wait(cx);
        lights(cx) > 0
    });
    assert!(window.here.path().join("big.bin").exists());
    window.until_seen("here big.bin", cx);
    window.until("a quiet list", cx, |cx| !window.sees("coming here", cx));
    window.until("dark again", cx, |cx| lights(cx) == 0);
}

#[gpui_kit::test]
async fn it_comes_back_after_a_restart(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = known(&before, "files", |host| host.what = What::Sftp);
    let window = before.open(cx).await;
    window.meet();
    window.click(("host", host.id), cx);
    window.until("a sign-in", cx, |_| window.server.sign_ins() == 1);
    window.let_time_pass(cx);
    window.let_time_pass(cx);
    let again = before.open(cx).await;
    again.until_seen("files here", cx);
    assert!(again.sees("not connected", cx));
}

/// Their text has no label that a test could find.
fn notices(window: &Fixture, cx: &mut TestAppContext) -> usize {
    window.in_window(cx, |window, cx| window.notifications(cx).len())
}

// How tabs look.

#[gpui_kit::test]
async fn a_tab_shows_its_colour_and_note_and_keeps_its_title(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut host = known(&before, "web-01", |host| {
        host.options.bookmark.color = Some(Color::Rose);
        host.options.bookmark.note = "careful".to_owned();
    });
    let window = before.open(cx).await;
    window.meet();
    window.click(("host", host.id), cx);
    window.prompt(cx);
    assert!(window.sees(("tab colour", 0_usize), cx));
    let hint = |cx: &mut TestAppContext| {
        window
            .view
            .read_with(cx, |view, cx| view.hint(0, cx).to_string())
    };
    let terminal = window.terminal(cx);
    // The server sends back what is typed.
    let title = b"\x1b]0;evil\x07".to_vec();
    terminal.update(cx, |terminal, cx| terminal.send(title, cx));
    window.until("the title", cx, |cx| hint(cx) == "evil\ncareful");
    host.options.bookmark.locks_title = true;
    window.change(Change::Put(host.clone()), cx);
    assert_eq!(hint(cx), format!("{}\ncareful", host.address));
}

#[gpui_kit::test]
async fn a_loss_is_told_once_and_only_on_wish(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = known(&before, "web-01", |host| {
        host.options.bookmark.tells_of_loss = true;
    });
    let window = before.open(cx).await;
    window.meet();
    window.in_window(cx, |window, _| window.activate_window());
    window.click(("host", host.id), cx);
    window.prompt(cx);
    // In sight the tab says it itself.
    window.server.hang_up();
    window.until_seen("connection lost", cx);
    assert_eq!(notices(&window, cx), 0);
    window.click("again", cx);
    window.prompt(cx);
    window.keys("ctrl-shift-n", cx);
    window.server.hang_up();
    window.until("the news", cx, |cx| notices(&window, cx) == 1);
    window.let_time_pass(cx);
    assert_eq!(notices(&window, cx), 1);
}

// Shortcuts.

#[gpui_kit::test]
async fn a_shortcut_is_made(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = before.host("web: 01", None);
    let window = before.open(cx).await;
    let desktop = before.files().join("../desktop");
    window.right_click(("host", host.id), cx);
    window.click_label("Create Desktop Shortcut", cx);
    // There is no such folder yet, and it says so.
    window.let_time_pass(cx);
    assert!(!desktop.exists());
    fs::create_dir_all(window.folder.path().join("desktop")).unwrap();
    window.right_click(("host", host.id), cx);
    window.click_label("Create Desktop Shortcut", cx);
    let link = window.folder.path().join("desktop/web_ 01.lnk");
    window.until("the shortcut", cx, |_| link.exists());
}

#[gpui_kit::test]
async fn a_shortcut_opens_its_server(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = known(&before, "web-01", |_| {});
    let window = before.open(cx).await;
    window.meet();
    let visit = |id: u64, cx: &mut TestAppContext| {
        window.in_window(cx, |inner, cx| {
            window.view.update(cx, |view, cx| view.visit(id, inner, cx));
        });
    };
    visit(host.id + 1, cx);
    assert_eq!(window.count(cx), 0);
    assert_eq!(notices(&window, cx), 1);
    visit(host.id, cx);
    window.prompt(cx);
}

#[gpui_kit::test]
async fn what_root_drags_out_comes_as_root(cx: &mut TestAppContext) {
    let with_sudo = |rules: &mut server::Rules| rules.sudo = Some(server::Sudo::default());
    let window = Both::open_by(with_sudo, cx).await;
    window.click("root rights", cx);
    window.until_seen("become root", cx);
    window.click("become root", cx);
    window.until_seen("as root", cx);
    window.until_seen("file theirs.txt", cx);
    window.tree.lock_away("/home/me/theirs.txt");
    window.let_time_pass(cx);
    window.drag("file theirs.txt", "here mine.txt", cx);
    window.until_seen("here theirs.txt", cx);
}
