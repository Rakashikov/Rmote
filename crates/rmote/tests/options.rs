//! What each server wants to have its own way.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::{fs, time::Duration};

use gpui_kit::{ClipboardItem, TestAppContext};
use rmote::terminal::State;
use rmote_core::{Change, Entry, Host, Program, Scheme, TerminalOptions, Through, What, Wsl};
use rmote_terminal::Size;
use server::{Rules, Server, sftp::Tree};
use window::{Before, Fixture, prepare};

/// Signs in without a question.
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

async fn open(before: &Before, host: &Host, cx: &mut TestAppContext) -> Fixture {
    prepare(cx);
    let window = before.open(cx).await;
    window.meet();
    window.click(("host", host.id), cx);
    window
}

fn size(window: &Fixture, cx: &mut TestAppContext) -> Size {
    let terminal = window.terminal(cx);
    window.in_window(cx, |_, _| {});
    terminal.read_with(cx, |terminal, _| terminal.size())
}

#[gpui_kit::test]
async fn a_server_starts_with_its_command_and_kind(cx: &mut TestAppContext) {
    let before = Before::new();
    let host = known(&before, "web-01", |host| {
        host.options.ssh.command = Some("top".to_owned());
        host.options.terminal.kind = "vt220".to_owned();
    });
    let window = open(&before, &host, cx).await;
    window.until_row("ran top", cx);
    assert_eq!(window.server.commands(), ["top"]);
    assert!(window.server.sizes()[0].starts_with("vt220 "));
    window.until("the end", cx, |cx| {
        window.state(cx) == State::Ended { code: Some(0) }
    });
}

#[gpui_kit::test]
async fn the_letters_change_only_their_own_tab(cx: &mut TestAppContext) {
    let before = Before::new();
    let mut host = known(&before, "web-01", |_| {});
    let window = open(&before, &host, cx).await;
    window.prompt(cx);
    let usual = size(&window, cx);
    host.options.terminal = TerminalOptions {
        size: Some(26),
        colors: Some(Scheme::Light),
        ..TerminalOptions::default()
    };
    window.change(Change::Put(host), cx);
    let large = size(&window, cx);
    assert!(large.columns < usual.columns * 2 / 3, "{large:?} {usual:?}");
    assert!(large.lines < usual.lines * 2 / 3, "{large:?} {usual:?}");
    let view = window.view.clone();
    window.in_window(cx, |window, cx| {
        view.update(cx, |view, cx| view.open(Program::powershell(), window, cx));
    });
    assert!(size(&window, cx).columns >= usual.columns);
}

#[gpui_kit::test]
async fn the_files_follow_the_terminal_only_on_wish(cx: &mut TestAppContext) {
    let before = Before::new();
    let tree = Tree::default();
    for folder in ["/var/log", "/var/www", "/tmp"] {
        tree.folder(folder);
    }
    before.server.rule(|rules| rules.files = Some(tree));
    let mut host = known(&before, "web-01", |_| {});
    let window = open(&before, &host, cx).await;
    window.prompt(cx);
    let path = |cx: &mut TestAppContext| {
        let panel = window
            .view
            .read_with(cx, |view, cx| view.file_panel(cx).cloned());
        panel.unwrap().read_with(cx, |panel, _| {
            panel.path().map(ToString::to_string).unwrap_or_default()
        })
    };
    window.until("the first folder", cx, |cx| !path(cx).is_empty());
    let home = path(cx);
    window.command("cd web/var/log", cx);
    window.command("echo one", cx);
    window.until_row("one", cx);
    window.let_time_pass(cx);
    assert_eq!(path(cx), home);
    host.options.ssh.follows_folder = true;
    window.change(Change::Put(host), cx);
    window.command("cd web/var/www", cx);
    window.until("the folder", cx, |cx| path(cx) == "/var/www");
    // Another computer behind this one has other folders.
    window.command("cd other/tmp", cx);
    window.command("echo two", cx);
    window.until_row("two", cx);
    window.let_time_pass(cx);
    assert_eq!(path(cx), "/var/www");
    // The keys stay where they were.
    window.command("echo three", cx);
    window.until_row("three", cx);
}

#[gpui_kit::test]
async fn a_server_without_files_shows_none(cx: &mut TestAppContext) {
    let before = Before::new();
    before
        .server
        .rule(|rules| rules.files = Some(Tree::default()));
    let mut host = known(&before, "web-01", |host| {
        host.options.ssh.shows_files = false;
    });
    let window = open(&before, &host, cx).await;
    window.prompt(cx);
    window.let_time_pass(cx);
    assert!(!window.sees("files", cx));
    host.options.ssh.shows_files = true;
    window.change(Change::Put(host), cx);
    window.until_seen("files", cx);
    window.until("the folder", cx, |cx| {
        let panel = window
            .view
            .read_with(cx, |view, cx| view.file_panel(cx).cloned());
        panel
            .unwrap()
            .read_with(cx, |panel, _| panel.path().is_some())
    });
}

#[gpui_kit::test]
async fn what_programs_say_is_written_down(cx: &mut TestAppContext) {
    let before = Before::new();
    let log = before.folder.path().join("web.log");
    let host = known(&before, "web-01", |host| {
        host.options.terminal.log = Some(log.clone());
    });
    let window = open(&before, &host, cx).await;
    window.prompt(cx);
    window.command("echo here", cx);
    window.until("the file", cx, |_| {
        fs::read_to_string(&log).is_ok_and(|text| text.contains("$ echo here\nhere\n$ "))
    });
}

#[gpui_kit::test]
async fn a_slow_paste_goes_line_by_line_and_can_be_stopped(cx: &mut TestAppContext) {
    let before = Before::new();
    let host = known(&before, "web-01", |host| {
        host.options.terminal.paste_delay = Some(500);
    });
    let window = open(&before, &host, cx).await;
    window.prompt(cx);
    let paste = |cx: &mut TestAppContext| {
        cx.write_to_clipboard(ClipboardItem::new_string(
            "echo one\necho two\necho three\n".to_owned(),
        ));
        window.keys("ctrl-shift-v", cx);
        window.click_label("Paste", cx);
    };
    paste(cx);
    window.until_row("one", cx);
    let has = |text: &str, cx: &mut TestAppContext| {
        window.rows(cx).iter().any(|row| row.trim_end() == text)
    };
    assert!(!has("two", cx));
    cx.executor().advance_clock(Duration::from_millis(500));
    window.until_row("two", cx);
    assert!(!has("three", cx));
    window.keys("ctrl-c", cx);
    window.let_time_pass(cx);
    window.let_time_pass(cx);
    assert!(!has("three", cx));
}

#[gpui_kit::test]
async fn another_server_can_stand_in_between(cx: &mut TestAppContext) {
    let before = Before::new();
    let far = Server::start(Rules::default());
    let near = known(&before, "near", |_| {});
    let host = known(&before, "far", |host| {
        host.address = format!("me@127.0.0.1:{}", far.port).parse().unwrap();
        host.options.network.through = Some(Through::Host(near.id));
    });
    let window = open(&before, &host, cx).await;
    // It says who is asking.
    window.until_seen("fingerprint", cx);
    window.let_time_pass(cx);
    window.presses("enter", cx);
    window.prompt(cx);
    assert_eq!(window.server.ways().len(), 2);
    assert_eq!(far.sign_ins(), 1);
}

#[gpui_kit::test]
async fn an_offer_names_the_server_in_between(cx: &mut TestAppContext) {
    let before = Before::new();
    let far = Server::start(Rules::default());
    let near = known(&before, "near", |_| {});
    before
        .vault
        .forget(&Entry::password(&near.address))
        .unwrap();
    let host = known(&before, "far", |host| {
        host.address = format!("me@127.0.0.1:{}", far.port).parse().unwrap();
        host.options.network.through = Some(Through::Host(near.id));
    });
    let window = open(&before, &host, cx).await;
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.until_seen("fingerprint", cx);
    window.let_time_pass(cx);
    window.presses("enter", cx);
    window.prompt(cx);
    let said = window.view.read_with(cx, |view, cx| view.offer_text(cx));
    let place = format!("127.0.0.1:{}", near.address.port);
    assert_eq!(
        said.unwrap(),
        format!("Save the password for me on {place}?")
    );
}

#[gpui_kit::test]
async fn a_system_on_this_computer_is_a_server_of_the_list(cx: &mut TestAppContext) {
    let before = Before::new();
    let mut host = Host::new("Linux".to_owned(), "Ubuntu".parse().unwrap());
    host.what = What::Wsl(Wsl {
        system: Some("no such system".to_owned()),
        ..Wsl::default()
    });
    let put = Change::Put(host.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    let window = open(&before, &host, cx).await;
    assert_eq!(window.count(cx), 1);
    window.terminal(cx).read_with(cx, |terminal, _| {
        assert!(matches!(
            terminal.source(),
            rmote::terminal::Source::Program(_)
        ));
    });
    // It goes back to its tab, and comes back after a restart.
    window.click(("host", host.id), cx);
    assert_eq!(window.count(cx), 1);
    cx.executor().advance_clock(Duration::from_secs(2));
    window.until("the place", cx, |_| {
        fs::read_to_string(before.files().join("session.json"))
            .is_ok_and(|text| text.contains(&host.id.to_string()))
    });
}

#[test]
fn every_part_of_a_system_is_an_argument_of_its_own() {
    let wsl = Wsl {
        system: Some("Ubuntu".to_owned()),
        user: Some("me".to_owned()),
        folder: Some("/srv/my files".to_owned()),
        command: Some("echo \"a  b\" && top".to_owned()),
    };
    let program = Program::wsl(&wsl);
    let wanted = [
        "-d",
        "Ubuntu",
        "-u",
        "me",
        "--cd",
        "/srv/my files",
        "-e",
        "sh",
        "-lc",
        "echo \"a  b\" && top",
    ];
    assert_eq!(program.args, wanted);
    assert_eq!(Program::wsl(&Wsl::default()).args, ["--cd", "~"]);
}
