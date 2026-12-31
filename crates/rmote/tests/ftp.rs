//! Servers of FTP in the window: how one is set up, what it asks, and its files.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use gpui_kit::{
    TestAppContext,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use rmote::actions;
use rmote_core::{Change, Encryption, Host, What};
use server::{
    ftp::{Certificate, FtpServer, Rules, Safety},
    sftp::Tree,
};
use window::{Before, Fixture, prepare};

struct Site {
    window: Fixture,
    server: FtpServer,
    tree: Tree,
    before: Before,
}

impl std::ops::Deref for Site {
    type Target = Fixture;

    fn deref(&self) -> &Fixture {
        &self.window
    }
}

impl Site {
    async fn open(safety: Safety, cx: &mut TestAppContext) -> Self {
        prepare(cx);
        let tree = Tree::default();
        tree.file("/home/me/index.php", "1");
        tree.folder("/home/me/images");
        let server = FtpServer::start(Rules {
            tree: tree.clone(),
            safety,
            ..Rules::default()
        });
        let before = Before::new();
        let window = before.open(cx).await;
        Self {
            window,
            server,
            tree,
            before,
        }
    }

    fn goes_to(&self, place: &str, cx: &mut TestAppContext) {
        self.fill("address", &format!("{place}:{}", self.server.port), cx);
        self.keys("enter", cx);
    }

    fn signs_in(&self, cx: &mut TestAppContext) {
        self.until_seen("password", cx);
        self.types("right", cx);
        self.keys("enter", cx);
        self.until_seen("file index.php", cx);
    }

    fn enters(&self, cx: &mut TestAppContext) {
        self.goes_to("ftp://me@127.0.0.1", cx);
        self.until_seen("certificate", cx);
        self.click("ok", cx);
        self.signs_in(cx);
    }
}

#[gpui_kit::test]
async fn a_typed_link_opens_files_on_both_sides(cx: &mut TestAppContext) {
    let site = Site::open(Safety::Explicit, cx).await;
    site.goes_to("ftp://me@127.0.0.1", cx);
    site.until_seen("certificate", cx);
    assert!(site.sees("fingerprint", cx));
    assert_eq!(site.server.has_heard("USER"), 0);
    site.presses("enter", cx);
    site.signs_in(cx);
    assert!(site.sees("path here", cx));
    assert!(site.sees("encrypted", cx));
    assert!(!site.sees("terminal", cx));
    // Nobody there could tell how it works.
    assert!(!site.sees("statistics bar", cx));
    assert!(!site.sees("show tunnels", cx));
    assert!(site.sees("reconnect", cx));
    let reach = site.in_window(cx, |_, cx| site.view.read(cx).reach());
    assert!(reach.is_remote && !reach.speaks_ssh);
    assert_eq!(actions::menus(&reach).len(), 7);
    let hosts = site.hosts(cx);
    let what = What::Ftp(Encryption::Possible);
    assert_eq!(hosts.recent()[0].what, what);
}

#[gpui_kit::test]
async fn it_is_ftp_again_after_the_next_start(cx: &mut TestAppContext) {
    let site = Site::open(Safety::Explicit, cx).await;
    site.enters(cx);
    // Tabs are written down once a second.
    let session = site.before.files().join("session.json");
    site.until("the tab in the file", cx, |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(500));
        std::fs::read_to_string(&session).is_ok_and(|text| text.contains("ftp"))
    });
    let again = site.before.open(cx).await;
    again.click(("tab", 0_usize), cx);
    again.until_seen("path here", cx);
    assert!(!again.sees("terminal", cx));
    // And from the list of the last ones.
    again.keys("ctrl-shift-n", cx);
    again.until_seen("address", cx);
    again.click(("recent", 0_usize), cx);
    again.until_seen("password", cx);
    assert!(!again.sees("certificate", cx));
}

#[gpui_kit::test]
async fn without_encryption_enter_does_not_connect(cx: &mut TestAppContext) {
    let site = Site::open(Safety::None, cx).await;
    site.goes_to("ftp://me@127.0.0.1", cx);
    site.until_seen("go on", cx);
    site.presses("enter", cx);
    site.let_time_pass(cx);
    assert_eq!(site.server.has_heard("USER"), 0);
    assert!(!site.sees("password", cx));
    site.click("reconnect", cx);
    site.until_seen("go on", cx);
    site.click("go on", cx);
    site.signs_in(cx);
    assert!(site.sees("not encrypted", cx));
}

#[gpui_kit::test]
async fn another_certificate_needs_a_click(cx: &mut TestAppContext) {
    let site = Site::open(Safety::Explicit, cx).await;
    site.enters(cx);
    site.server
        .change(|rules| rules.certificate = Certificate::Two);
    site.click("reconnect", cx);
    site.until_seen("before", cx);
    assert!(site.sees("now", cx));
    site.presses("enter", cx);
    site.let_time_pass(cx);
    assert!(!site.sees("password", cx));
}

#[gpui_kit::test]
async fn the_menu_has_only_what_ftp_can(cx: &mut TestAppContext) {
    let site = Site::open(Safety::Explicit, cx).await;
    site.enters(cx);
    site.right_click("file index.php", cx);
    let sees = |label: &str, cx: &mut TestAppContext| {
        site.in_window(cx, |window, _| !window.find_all_by_label(label).is_empty())
    };
    for label in ["Download", "Cut", "Move To…", "Rename…", "Delete…"] {
        assert!(sees(label, cx), "{label}");
    }
    for label in [
        "Copy",
        "Make a Copy",
        "Pack Into an Archive",
        "Open This Folder in a New Terminal",
    ] {
        assert!(!sees(label, cx), "{label}");
    }
    site.keys("escape", cx);
    // What is cut goes into another folder.
    site.click("file index.php", cx);
    site.keys("ctrl-c", cx);
    site.keys("ctrl-x", cx);
    site.in_window(cx, |window, cx| window.double_click("file images", cx));
    site.until_seen("empty folder", cx);
    site.keys("ctrl-v", cx);
    site.until_seen("file index.php", cx);
    assert!(site.tree.has("/home/me/images/index.php"));
}

#[gpui_kit::test]
async fn one_is_set_up_in_the_dialog(cx: &mut TestAppContext) {
    let site = Site::open(Safety::Explicit, cx).await;
    site.click("new connection", cx);
    site.until_seen("host", cx);
    site.types("web", cx);
    site.click("FTP", cx);
    site.until_seen("When possible", cx);
    // Keys and a way through other servers are of SSH.
    assert!(!site.sees("way Password", cx));
    site.click("part Network", cx);
    assert!(!site.sees("through", cx) && site.sees("SOCKS5", cx));
    site.click("part Connection", cx);
    site.click("None", cx);
    assert!(site.sees("open to everybody", cx));
    site.click("From the start", cx);
    assert!(!site.sees("open to everybody", cx));
    site.click("go", cx);
    site.let_time_pass(cx);
    let host = site.hosts(cx).hosts()[0].clone();
    assert_eq!(host.place(), "ftps://web");
    assert_eq!(host.address.port, 990);
    // And back again.
    site.right_click(("host", host.id), cx);
    site.click_label("Edit…", cx);
    site.until_seen("When possible", cx);
    site.click("When possible", cx);
    site.click("save", cx);
    site.let_time_pass(cx);
    let host = site.hosts(cx).hosts()[0].clone();
    assert_eq!(host.place(), "ftp://web");
}

#[gpui_kit::test]
async fn a_link_in_the_dialog_is_taken_apart(cx: &mut TestAppContext) {
    let site = Site::open(Safety::Explicit, cx).await;
    site.click("new connection", cx);
    site.until_seen("host", cx);
    site.types("ftps://shop@web/public", cx);
    site.click("go", cx);
    site.let_time_pass(cx);
    let host = site.hosts(cx).hosts()[0].clone();
    assert_eq!(host.place(), "ftps://shop@web");
    assert_eq!(host.what, What::Ftp(Encryption::Implicit));
}

/// The terminal of a tab cannot turn into files.
#[gpui_kit::test]
async fn a_server_that_becomes_ftp_leaves_its_old_tab(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = before.host("web", None);
    let window = before.open(cx).await;
    window.meet();
    window.click(("host", host.id), cx);
    window.until_seen("password", cx);
    window.keys("escape", cx);
    let changed = Host {
        what: What::Ftp(Encryption::Possible),
        ..host.clone()
    };
    window.change(Change::Put(changed), cx);
    window.let_time_pass(cx);
    let count = window.count(cx);
    window.click(("host", host.id), cx);
    window.let_time_pass(cx);
    assert_eq!(window.count(cx), count + 1);
}

#[gpui_kit::test]
async fn root_comes_over_ssh(cx: &mut TestAppContext) {
    let site = Site::open(Safety::Explicit, cx).await;
    site.before.server.rule(|rules| {
        rules.files = Some(site.tree.clone());
        rules.sudo = Some(server::Sudo {
            password: Some("right"),
            ..server::Sudo::default()
        });
    });
    site.enters(cx);
    site.click("root rights", cx);
    site.until_seen("root over ssh", cx);
    site.fill("ssh port", "0", cx);
    site.click("connect as root", cx);
    assert!(site.sees("wrong ssh", cx));
    let port = site.before.server.port.to_string();
    site.fill("ssh port", &port, cx);
    site.click("connect as root", cx);
    // The usual questions of a new server, in a tab of its own.
    site.until_seen("fingerprint", cx);
    site.click("ok", cx);
    site.until_seen("password", cx);
    site.types("right", cx);
    site.keys("enter", cx);
    // The password that has just signed in is tried once, when the user says so.
    site.until_seen("become root", cx);
    site.click("become root", cx);
    site.until_seen("as root", cx);
    site.until_seen("file index.php", cx);
}
