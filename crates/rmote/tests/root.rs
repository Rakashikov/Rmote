//! The files of a server with the rights of root.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use gpui_kit::TestAppContext;
use rmote_core::{Change, Entry, Host};
use server::{Sudo, sftp::Tree};
use window::{Before, Fixture, prepare};

const MASTER: Sudo = Sudo {
    password: Some("master"),
    only_su: false,
    says: None,
    no_files: false,
};

fn tree() -> Tree {
    let tree = Tree::default();
    tree.file("/home/me/mine.txt", "mine");
    tree.file("/etc/app/secret.conf", "old");
    tree.set_owner("/etc/app/secret.conf", 0, 0);
    tree.lock_away("/etc/app");
    tree
}

async fn open(sudo: Sudo, cx: &mut TestAppContext) -> (Before, Host, Fixture) {
    prepare(cx);
    let before = Before::new();
    before.server.rule(|rules| {
        rules.files = Some(tree());
        rules.sudo = Some(sudo);
    });
    let host = before.host("web-01", None);
    before
        .vault
        .put(&Entry::password(&host.address), &"right".to_owned().into())
        .unwrap();
    let window = before.open(cx).await;
    window.meet();
    window.resize(1500., 900., cx);
    window.click(("host", host.id), cx);
    window.until_seen("file mine.txt", cx);
    (before, host, window)
}

impl Fixture {
    fn goes(&self, folder: &str, cx: &mut TestAppContext) {
        self.fill("path", folder, cx);
        self.keys("enter", cx);
    }

    fn raises(&self, password: &str, cx: &mut TestAppContext) {
        self.until_seen("sudo password", cx);
        self.fill("sudo password", password, cx);
        self.click("become root", cx);
    }
}

#[gpui_kit::test]
async fn the_files_become_those_of_root_and_back(cx: &mut TestAppContext) {
    let (before, host, window) = open(MASTER, cx).await;
    window.goes("/etc/app", cx);
    window.until_seen("files complaint", cx);
    window.until_seen("root offer", cx);
    window.click("raise rights", cx);
    window.raises("wrong", cx);
    window.until_seen("root refused", cx);
    assert!(!window.sees("as root", cx));
    window.raises("master", cx);
    window.until_seen("as root", cx);
    assert!(!window.sees("root offer", cx));
    window.goes("/etc/app", cx);
    window.until_seen("file secret.conf", cx);
    // It is saved, and nobody asks again for this server.
    let entry = Entry::root_of("me", &host.address);
    window.until("the password", cx, |_| {
        before.vault.get(&entry).unwrap().is_some()
    });
    window.until("the answer", cx, |_| {
        let hosts = before.hosts().read().unwrap();
        !hosts.host(host.id).unwrap().options.ssh.offers_root
    });
    // Back: the folder of root is out of reach again.
    window.click("root rights", cx);
    window.until_seen("file mine.txt", cx);
    assert!(!window.sees("as root", cx));
    // From now on one click is enough.
    window.click("root rights", cx);
    window.until_seen("as root", cx);
    assert!(!window.sees("sudo password", cx));
}

#[gpui_kit::test]
async fn an_empty_field_is_the_password_that_signs_in(cx: &mut TestAppContext) {
    let sudo = Sudo {
        password: Some("right"),
        ..MASTER
    };
    let (_before, _, window) = open(sudo, cx).await;
    window.click("root rights", cx);
    window.raises("", cx);
    window.until_seen("as root", cx);
}

#[gpui_kit::test]
async fn root_comes_back_after_a_loss(cx: &mut TestAppContext) {
    let (before, _, window) = open(MASTER, cx).await;
    window.click("root rights", cx);
    window.raises("master", cx);
    window.until_seen("as root", cx);
    window.goes("/etc/app", cx);
    window.until_seen("file secret.conf", cx);
    let tries = before.server.sudo_tries();
    before.server.hang_up();
    window.until("root again", cx, |_| before.server.sudo_tries() > tries);
    window.until_seen("file secret.conf", cx);
    // `sudo` may say no meanwhile. Then these are the files of the user, and the panel says so.
    before.server.rule(|rules| rules.sudo = None);
    before.server.hang_up();
    window.until("the user again", cx, |cx| !window.sees("as root", cx));
    window.until_seen("files complaint", cx);
    window.until_seen("file mine.txt", cx);
}

#[gpui_kit::test]
async fn nobody_is_asked_who_does_not_want_to(cx: &mut TestAppContext) {
    let (before, host, window) = open(MASTER, cx).await;
    window.until_seen("root offer", cx);
    window.click("never root", cx);
    window.until("the end", cx, |cx| !window.sees("root offer", cx));
    let hosts = before.hosts().read().unwrap();
    assert!(!hosts.host(host.id).unwrap().options.ssh.offers_root);
    // The button is still there.
    assert!(window.sees("root rights", cx));
    // Another server is asked about on its own, and only until the next start of RMote.
    let mut host = host;
    host.options.ssh.offers_root = true;
    before
        .hosts()
        .change(|hosts| hosts.apply(Change::Put(host)))
        .unwrap();
}
