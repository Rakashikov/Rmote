//! What the windows tell at a glance.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::{rc::Rc, time::Duration};

use gpui_kit::{TestAppContext, test::TestWindowExt as _};
use rmote_core::{Change, Through};
use server::sftp::Tree;
use window::{Before, Fixture, prepare};

fn visit(window: &Fixture, id: u64, cx: &mut TestAppContext) {
    window.click(("host", id), cx);
    window.prompt(cx);
}

#[gpui_kit::test]
async fn a_card_says_that_it_works(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = before.host("web", None);
    let window = before.open(cx).await;
    window.befriend();
    visit(&window, host.id, cx);
    window.keys("ctrl-shift-n", cx);
    window.until_seen("address", cx);
    assert!(window.sees(("works", 0_usize), cx));
    window.server.stay_away(true);
    window.server.hang_up();
    window.until("the loss", cx, |cx| window.sees(("visited", 0_usize), cx));
}

#[gpui_kit::test]
async fn the_start_page_opens_passwords(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.click("quick passwords", cx);
    assert!(
        window
            .view
            .read_with(cx, |view, _| view.passwords().is_some())
    );
}

#[gpui_kit::test]
async fn the_start_page_counts(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    before.host("web", Some("Work"));
    before.host("db", Some("Work"));
    before.host("nas", None);
    let window = before.open(cx).await;
    let facts = window.view.read_with(cx, |view, cx| view.facts(cx));
    assert!(facts.starts_with("3 servers, 1 folder"), "{facts}");
}

#[gpui_kit::test]
async fn a_folder_and_a_hint_know_the_servers(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut host = before.host("web", Some("Work"));
    before.host("db", Some("Work"));
    host.options.bookmark.note = "Do not restart".to_owned();
    let put = Change::Put(host.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    let window = before.open(cx).await;
    window.befriend();
    let told = |cx: &mut TestAppContext| {
        window.view.read_with(cx, |view, cx| {
            view.sidebar().read(cx).told_of(host.id, cx).unwrap()
        })
    };
    let (hint, works) = told(cx);
    assert_eq!(works, 0);
    assert!(
        hint.contains("Do not restart") && !hint.contains("Last visit"),
        "{hint}"
    );
    visit(&window, host.id, cx);
    let (hint, works) = told(cx);
    assert_eq!(works, 1);
    assert!(hint.contains("Last visit"), "{hint}");
}

#[gpui_kit::test]
async fn a_tab_and_the_status_follow_the_files(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let tree = Tree::default();
    tree.file("/home/me/big", vec![7_u8; 12 << 20]);
    tree.quirk(|quirks| quirks.pause = Duration::from_millis(60));
    before.server.rule(|rules| rules.files = Some(tree));
    let window = before.open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    let progress =
        |cx: &mut TestAppContext| window.view.read_with(cx, |view, cx| view.progress(0, cx));
    assert_eq!(progress(cx), None);
    window.click("file big".to_owned(), cx);
    window.click("download", cx);
    window.until("the question", cx, |cx| cx.did_prompt_for_paths());
    let folder = window.folder.path().to_owned();
    cx.simulate_path_prompt_response(|_| Some(vec![folder]));
    window.until("some of it", cx, |cx| {
        progress(cx).is_some_and(|part| part > 0.)
    });
    assert!(window.sees(("tab progress", 0_usize), cx));
    window.until("a speed", cx, |cx| {
        window
            .view
            .read_with(cx, |view, cx| view.summary(cx).contains("/s"))
    });
    window.until("the end", cx, |cx| progress(cx).is_none());
    assert!(!window.sees(("tab progress", 0_usize), cx));
}

#[gpui_kit::test]
async fn the_line_says_through_whom(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut host = before.host("web", None);
    host.options.network.through = Some(Through::Address("me@bastion".parse().unwrap()));
    let put = Change::Put(host.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    let window = before.open(cx).await;
    window.click(("host", host.id), cx);
    window.view.read_with(cx, |view, cx| {
        let connection = view.connection(cx).unwrap().read(cx);
        assert_eq!(view.between(connection, cx).unwrap(), "me@bastion");
        assert_eq!(connection.since(), None);
    });
}

#[gpui_kit::test]
async fn the_way_is_drawn_as_it_is_typed(cx: &mut TestAppContext) {
    prepare(cx);
    let window = Before::new().open(cx).await;
    window.click("new connection", cx);
    window.until_seen("host", cx);
    window.fill("host", "db", cx);
    assert!(window.sees("way db", cx) && !window.sees("mark Network", cx));
    window.click("part Network", cx);
    window.fill("through", "me@jump", cx);
    assert!(window.sees("way me@jump", cx));
    assert!(window.sees("mark Network", cx));
    assert!(!window.sees("mark Terminal", cx));
    window.click("part Terminal", cx);
    window.click("Own", cx);
    window.click("Light", cx);
    assert!(window.sees("mark Terminal", cx));
}

#[gpui_kit::test]
async fn the_foot_tells_what_is_picked(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let tree = Tree::default();
    tree.file("/home/me/notes.txt", "12345");
    tree.file("/home/me/site/index.html", "1");
    before.server.rule(|rules| rules.files = Some(tree));
    let window = before.open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.until_seen("files foot", cx);
    let foot = |cx: &mut TestAppContext| {
        window
            .view
            .read_with(cx, |view, cx| view.file_panel(cx).unwrap().read(cx).foot())
    };
    assert_eq!(foot(cx), "1 folder, 1 file, 5 B");
    window.click("file notes.txt".to_owned(), cx);
    assert_eq!(foot(cx), "1 file, 5 B picked");
}

#[gpui_kit::test]
async fn a_hint_never_lies_over_a_menu(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = before.host("web", None);
    let window = before.open(cx).await;
    window.in_window(cx, |window, cx| window.hover(("host", host.id), cx));
    window.let_time_pass(cx);
    assert!(window.sees("hint", cx));
    window.click("address", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("hint", cx));
    // Quicker than the hint.
    window.in_window(cx, |window, cx| window.hover(("host", host.id), cx));
    window.right_click(("host", host.id), cx);
    assert!(!window.sees("hint", cx));
}

#[gpui_kit::test]
async fn a_card_knows_a_server_that_is_not_in_the_list(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.keys("ctrl-shift-n", cx);
    window.until_seen("address", cx);
    assert!(window.sees(("works", 0_usize), cx));
}

#[gpui_kit::test]
async fn a_folder_counts_what_was_found(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web", Some("Work"));
    let db = before.host("db", Some("Work"));
    let window = before.open(cx).await;
    window.befriend();
    visit(&window, web.id, cx);
    visit(&window, db.id, cx);
    let tally = |cx: &mut TestAppContext| {
        window.view.read_with(cx, |view, cx| {
            view.sidebar().read(cx).tally("Work", cx).unwrap()
        })
    };
    assert_eq!(tally(cx), "2 of 2");
    window.fill("find host", "web", cx);
    assert_eq!(tally(cx), "1 of 1");
}

#[gpui_kit::test]
async fn the_start_page_tells_how_a_server_was(cx: &mut TestAppContext) {
    prepare(cx);
    let mut before = Before::new();
    before.server = Rc::new(server::Server::start(server::Rules {
        health: Some(
            "@system\nDebian 13\n@memory\nMemTotal: 100 kB\nMemAvailable: 60 kB\n@disks\n/dev/sda1 100 97 3 97% /\n",
        ),
        ..server::Rules::default()
    }));
    let host = before.host("web", None);
    let window = before.open(cx).await;
    window.befriend();
    visit(&window, host.id, cx);
    window.keys("ctrl-shift-n", cx);
    window.until_seen("needy", cx);
    let recent = before.hosts().read().unwrap().recent()[0].clone();
    let seen = recent.seen.unwrap();
    assert_eq!((seen.memory, seen.disk), (Some(40), Some(97)));
    let facts = window.view.read_with(cx, |view, cx| view.facts(cx));
    assert_eq!(facts, "1 server, 1 connected");
}
