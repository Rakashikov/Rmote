//! Looks at files of a server that runs inside the test, and moves them.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod server;

use std::time::{Duration, Instant};

use async_channel::Receiver;
use futures_lite::future::block_on;
use rmote_core::{
    Address, Agent, FileError, Files, Inside, Item, Kind, KnownHosts, RemotePath, Said, Secret,
    Session, Settings, Status, Times, Vault, Way,
};
use server::{Rules, Server, sftp::Tree};

const PATIENCE: Duration = Duration::from_secs(15);

fn ms(times: u64) -> Duration {
    Duration::from_millis(times)
}

fn until(what: &str, is_it: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_it() {
        assert!(start.elapsed() < PATIENCE, "{what} did not come");
        std::thread::sleep(ms(5));
    }
}

/// Somebody who has signed in.
struct Guest {
    server: Server,
    session: Session,
    status: Receiver<Status>,
    _folder: tempfile::TempDir,
}

impl Guest {
    fn of(rules: Rules) -> Self {
        let server = Server::start(rules);
        let folder = tempfile::tempdir().unwrap();
        let known_hosts = KnownHosts::new(folder.path().join("known_hosts"));
        known_hosts
            .remember("127.0.0.1", server.port, &server.key())
            .unwrap();
        let address = Address {
            user: Some("me".to_owned()),
            host: "127.0.0.1".to_owned(),
            port: server.port,
        };
        let settings = Settings {
            known_hosts,
            keys: Vec::new(),
            agent: Agent::None,
            times: Times {
                connect: Duration::from_secs(5),
                alive: ms(100),
                again: vec![ms(100)],
            },
            vault: Vault::in_memory(),
            way: Way::Any,
            first: Some((Secret::from("right".to_owned()), false)),
        };
        let (session, status) = Session::connect(address, settings);
        let guest = Self {
            server,
            session,
            status,
            _folder: folder,
        };
        guest.works();
        guest
    }

    fn with(tree: &Tree) -> Self {
        Self::of(Rules {
            files: Some(tree.clone()),
            ..Rules::default()
        })
    }

    fn works(&self) {
        until("work", || {
            matches!(self.status.try_recv(), Ok(Status::Works { .. }))
        });
    }

    fn files(&self) -> Files {
        block_on(self.session.files()).unwrap()
    }
}

// Getting there.

#[test]
fn files_need_no_second_sign_in() {
    let tree = Tree::default();
    let guest = Guest::with(&tree);
    let _files = guest.files();
    assert_eq!(tree.sessions(), 1);
    assert_eq!(guest.server.sign_ins(), 1);
    assert_eq!(guest.server.connections(), 1);
}

#[test]
fn a_server_without_files_still_has_a_terminal() {
    let guest = Guest::of(Rules::default());
    let refused = block_on(guest.session.files()).err();
    assert_eq!(refused, Some(FileError::Unsupported));
    let (_shell, said) = block_on(guest.session.shell(80, 24)).unwrap();
    assert!(matches!(block_on(said.recv()), Ok(Said::Bytes(_))));
}

#[test]
fn without_a_connection_there_are_no_files() {
    let guest = Guest::with(&Tree::default());
    guest.session.close();
    let lost = block_on(guest.session.files()).err();
    assert_eq!(lost, Some(FileError::Lost));
}

#[test]
fn a_silent_server_does_not_hold_the_files_forever() {
    let guest = Guest::of(Rules {
        files: Some(Tree::default()),
        holds_files: true,
        ..Rules::default()
    });
    let start = Instant::now();
    assert!(block_on(guest.session.files()).is_err());
    assert!(start.elapsed() < Duration::from_secs(8));
}

#[test]
fn the_end_of_the_session_ends_the_files() {
    let tree = Tree::default();
    let guest = Guest::with(&tree);
    let _files = guest.files();
    drop(guest.session);
    until("the end", || tree.sessions() == 0);
}

#[test]
fn whoever_needs_no_files_leaves_nothing_open() {
    let tree = Tree::default();
    let guest = Guest::with(&tree);
    drop(guest.files());
    until("the end", || tree.sessions() == 0);
}

// Folders.

fn path(text: impl AsRef<[u8]>) -> RemotePath {
    RemotePath::new(text.as_ref())
}

fn names(items: &[Item]) -> Vec<String> {
    let names = items.iter().map(|item| String::from_utf8_lossy(&item.name));
    names.map(|name| name.into_owned()).collect()
}

fn listed(files: &Files, folder: &str) -> Vec<String> {
    names(&block_on(files.list(&path(folder))).unwrap())
}

#[test]
fn a_folder_is_listed_as_people_expect() {
    let tree = Tree::default();
    for name in ["file10", "file2", ".env", "Notes.txt", "alpha", "file2b"] {
        tree.file(format!("/srv/{name}"), "12345");
    }
    tree.folder("/srv/www");
    tree.folder("/srv/Backup");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let items = block_on(files.list(&path("/srv"))).unwrap();
    assert_eq!(
        names(&items),
        [
            "Backup",
            "www",
            ".env",
            "alpha",
            "file2",
            "file2b",
            "file10",
            "Notes.txt"
        ]
    );
    assert_eq!(items[0].kind, Kind::Folder);
    let env = Item {
        name: b".env".to_vec(),
        kind: Kind::File,
        size: 5,
        modified: Some(server::sftp::LONG_AGO),
        leads_to_folder: false,
    };
    assert_eq!(items[2], env);
}

#[test]
fn it_starts_at_home() {
    let guest = Guest::with(&Tree::default());
    let files = guest.files();
    assert_eq!(block_on(files.home()), Ok(path(server::sftp::HOME)));
    let found = block_on(files.find(&path("/home/me/../me/./")));
    assert_eq!(found, Ok(path("/home/me")));
}

#[test]
fn a_link_to_a_folder_opens_like_one() {
    let tree = Tree::default();
    tree.file("/data/one", "1");
    tree.link("/home/me/data", "/data");
    tree.link("/home/me/note", "/data/one");
    tree.link("/home/me/gone", "/nowhere");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let items = block_on(files.list(&path("/home/me"))).unwrap();
    assert_eq!(names(&items), ["data", "gone", "note"]);
    assert!(items.iter().all(|item| item.kind == Kind::Link));
    let leads: Vec<_> = items.iter().map(|item| item.leads_to_folder).collect();
    assert_eq!(leads, [true, false, false]);
    assert_eq!(listed(&files, "/home/me/data"), ["one"]);
}

#[test]
fn a_huge_folder_is_listed_completely() {
    let tree = Tree::default();
    for number in 0..50_000 {
        tree.file(format!("/many/{number}"), "");
    }
    let guest = Guest::with(&tree);
    let items = block_on(guest.files().list(&path("/many"))).unwrap();
    assert_eq!(items.len(), 50_000);
    assert_eq!(items[49_999].name, b"49999");
}

#[test]
fn odd_names_are_listed_and_deleted() {
    let tree = Tree::default();
    tree.file(b"/odd/caf\xe9", "1");
    tree.file("/odd/two\nlines", "2");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let items = block_on(files.list(&path("/odd"))).unwrap();
    assert_eq!(items[0].name, b"caf\xe9");
    let paths = items.iter().map(|item| path("/odd").join(&item.name));
    block_on(files.delete(paths.collect())).unwrap();
    assert_eq!(tree.paths("/odd"), [""; 0]);
}

#[test]
fn names_that_lead_elsewhere_are_passed_over() {
    let tree = Tree::default();
    tree.file("/safe", "1");
    tree.file("/bad/good", "2");
    tree.quirk(|quirks| quirks.adds_name = Some(b"../safe".to_vec()));
    let guest = Guest::with(&tree);
    let files = guest.files();
    assert_eq!(listed(&files, "/bad"), ["good"]);
    let _ = block_on(files.delete(vec![path("/bad")]));
    assert!(tree.has("/safe"));
}

#[test]
fn a_closed_or_missing_folder_says_so() {
    let tree = Tree::default();
    tree.folder("/root");
    tree.set_mode("/root", 0);
    let guest = Guest::with(&tree);
    let files = guest.files();
    let list = |folder| block_on(files.list(&path(folder)));
    assert_eq!(list("/root"), Err(FileError::Denied));
    assert_eq!(list("/nowhere"), Err(FileError::NotFound));
}

#[test]
fn a_new_folder_does_not_replace_anything() {
    let tree = Tree::default();
    tree.file("/home/me/old", "1");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let make = |name| block_on(files.make_folder(&path(name)));
    assert_eq!(make("/home/me/new"), Ok(()));
    assert_eq!(listed(&files, "/home/me"), ["new", "old"]);
    assert_eq!(make("/home/me/old"), Err(FileError::Exists));
    tree.set_mode("/home/me", 0o500);
    assert_eq!(make("/home/me/more"), Err(FileError::Denied));
}

#[test]
fn a_new_name_does_not_replace_anything() {
    let tree = Tree::default();
    tree.file("/home/me/a", "a");
    tree.file("/home/me/b", "b");
    // Leads nowhere, but it is there.
    tree.link("/home/me/c", "/nowhere");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let rename =
        |to: &str| block_on(files.rename(&path("/home/me/a"), &path("/home/me").join(to.as_ref())));
    assert_eq!(rename("b"), Err(FileError::Exists));
    assert_eq!(rename("c"), Err(FileError::Exists));
    assert_eq!(tree.read("/home/me/b"), Some(b"b".to_vec()));
    assert_eq!(rename("d"), Ok(()));
    assert_eq!(listed(&files, "/home/me"), ["b", "c", "d"]);
    assert_eq!(rename("e"), Err(FileError::NotFound));
}

#[test]
fn a_deleted_link_leaves_what_it_leads_to() {
    let tree = Tree::default();
    tree.file("/data/one", "1");
    tree.file("/home/me/old/deep/er/file", "2");
    tree.link("/home/me/old/data", "/data");
    tree.link("/home/me/data", "/data");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let both = vec![path("/home/me/old"), path("/home/me/data")];
    block_on(files.delete(both)).unwrap();
    assert_eq!(tree.paths("/home/me"), [""; 0]);
    assert!(tree.has("/data/one"));
}

#[test]
fn what_would_vanish_is_counted() {
    let tree = Tree::default();
    tree.file("/home/me/old/a", "12345");
    tree.file("/home/me/old/deep/b", "123");
    tree.link("/home/me/old/root", "/");
    tree.file("/home/me/c", "1");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let count = |paths| block_on(files.count(paths)).unwrap();
    let inside = Inside {
        files: 4,
        folders: 2,
        bytes: 9,
        is_all: true,
    };
    let both = vec![path("/home/me/old"), path("/home/me/c")];
    assert_eq!(count(both), inside);
}

#[test]
fn counting_ends_some_time() {
    let tree = Tree::default();
    for number in 0..100_100 {
        tree.file(format!("/many/{number}"), "1");
    }
    let guest = Guest::with(&tree);
    let inside = block_on(guest.files().count(vec![path("/many")])).unwrap();
    assert!(!inside.is_all);
    assert_eq!(inside.files + inside.folders, 100_000);
}

#[test]
fn the_end_of_the_connection_ends_the_wait() {
    let tree = Tree::default();
    let guest = Guest::with(&tree);
    let files = guest.files();
    guest.server.hang_up();
    let list = || block_on(files.list(&path("/")));
    until("the end", || list().is_err());
    assert_eq!(list(), Err(FileError::Lost));
}
