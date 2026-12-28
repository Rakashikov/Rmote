//! Drives the real window with a list of servers.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::fs;

use gpui_kit::TestAppContext;
use rmote_core::{Change, Host, Way};
use window::{Before, Fixture, prepare};

// The list and the tabs.

impl Fixture {
    fn open_host(&self, host: &Host, cx: &mut TestAppContext) {
        let (view, id) = (self.view.clone(), host.id);
        self.in_window(cx, |window, cx| {
            view.update(cx, |view, cx| view.open_host(id, window, cx));
        });
    }

    fn change(&self, change: Change, cx: &mut TestAppContext) {
        let library = self.view.read_with(cx, |view, _| view.library().clone());
        library.update(cx, |library, cx| library.change(change, cx));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
async fn a_server_has_one_tab(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", Some("Production"));
    let window = before.open(cx).await;
    window.befriend();
    window.open_host(&web, cx);
    window.prompt(cx);
    window.keys("ctrl-shift-n", cx);
    window.open_host(&web, cx);
    assert_eq!(window.count(cx), 1);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn only_a_server_that_let_the_user_in_is_recent(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.meet();
    window.open_host(&web, cx);
    window.until_seen("password", cx);
    assert_eq!(before.hosts().read().unwrap().recent(), []);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.until("the file", cx, |_| {
        !before.hosts().read().unwrap().recent().is_empty()
    });
    let hosts = before.hosts().read().unwrap();
    assert_eq!(hosts.recent()[0].host, Some(web.id));
}

#[gpui_kit::test]
async fn a_typed_address_goes_the_way_of_the_list(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    web.way = Way::Key(r"C:\nowhere\id".into());
    let put = Change::Put(web.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    let window = before.open(cx).await;
    window.meet();
    window.connect(cx);
    window.until_seen("not connected", cx);
    assert_eq!(window.server.offers(), [""; 0]);
}

#[gpui_kit::test]
async fn a_damaged_list_is_left_alone(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let file = before.files().join("hosts.json");
    fs::write(&file, "{ \"version\": 1, \"hosts\": [").unwrap();
    let window = before.open(cx).await;
    let library = window.view.read_with(cx, |view, _| view.library().clone());
    let problem = library.read_with(cx, |library, _| library.problem().cloned());
    let wanted =
        "The list of servers cannot be read: it is damaged. RMote leaves the file as it is.";
    assert_eq!(problem.unwrap(), wanted);
    window.change(Change::Put(web), cx);
    // Connecting does not need it.
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "{ \"version\": 1, \"hosts\": ["
    );
}

#[gpui_kit::test]
async fn a_change_is_seen_at_once_and_written(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    window.open_host(&web, cx);
    window.prompt(cx);
    // Another window adds one meanwhile.
    let other = before.host("web-02", None);
    web.name = "web-one".to_owned();
    window.change(Change::Put(web.clone()), cx);
    let library = window.view.read_with(cx, |view, _| view.library().clone());
    window.until("both", cx, |cx| {
        library.read_with(cx, |library, _| library.hosts().host(other.id).is_some())
    });
    let hosts = before.hosts().read().unwrap();
    assert_eq!(hosts.host(web.id).unwrap().name, "web-one");
    assert_eq!(hosts.hosts().len(), 2);
}
