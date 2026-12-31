//! Looks at files of a server that runs inside the test, and moves them.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::print_stdout,
    reason = "a failed setup must fail the test, and measurements are read"
)]

mod server;

#[path = "files/raised.rs"]
mod raised;

use std::{
    fs,
    os::windows::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use futures_lite::future::block_on;
use rmote_core::{
    Address, Agent, Clash, Clashing, Editing, FileError, Files, Inside, Item, Kind, KnownHosts,
    Outcome, Progress, Reach, RemotePath, Rights, Route, Said, Saved, Session, Settings, Side,
    Start, Status, Times, Vault, Way, download, upload,
};
use rmote_core::{State, Transfer};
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
        let times = Times {
            connect: Duration::from_secs(5),
            alive: ms(100),
            files: Duration::from_secs(30),
            again: vec![ms(100)],
        };
        Self::timed(rules, times)
    }

    fn timed(rules: Rules, times: Times) -> Self {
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
            times,
            vault: Vault::in_memory(),
            way: Way::Any,
            credential: None,
            route: Route::default(),
            compression: false,
            ftp: None,
        };
        let (session, status) = Session::connect(address, settings);
        let guest = Self {
            server,
            session,
            status,
            _folder: folder,
        };
        guest.signs_in_again();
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

    /// As soon as the loss shows.
    fn signs_in_again(&self) {
        until("a question", || {
            matches!(self.status.try_recv(), Ok(Status::Asks { .. }))
        });
        self.session
            .answer(rmote_core::Answer::Secret("right".to_owned().into()));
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
    let (_shell, said) = block_on(guest.session.shell(Start::new(80, 24))).unwrap();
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
        mode: Some(0o644),
        owner: None,
        group: None,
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

/// Changes the rights of `names` in the home folder. Tells what failed, and how many were tried.
fn give(files: &Files, names: &[&str], rights: Rights, reach: Reach) -> (Vec<String>, usize) {
    let all = block_on(files.list(&path("/home/me"))).unwrap();
    let chosen = all
        .into_iter()
        .filter(|item| names.contains(&&*String::from_utf8_lossy(&item.name)));
    let chosen = chosen.map(|item| (path("/home/me").join(&item.name), item));
    let done = Arc::default();
    let change = files.set_rights(chosen.collect(), rights, reach, Arc::clone(&done));
    let failed = block_on(change).unwrap();
    let failed = failed.iter().map(|(path, _)| path.to_string()).collect();
    (failed, done.load(std::sync::atomic::Ordering::Relaxed))
}

#[test]
fn rights_of_several_change_only_where_they_were_touched() {
    let tree = Tree::default();
    for (name, mode) in [("a", 0o644), ("b", 0o755), ("locked", 0o600)] {
        tree.file(format!("/home/me/{name}"), "1");
        tree.set_mode(format!("/home/me/{name}"), mode);
    }
    tree.link("/home/me/link", "/home/me/a");
    tree.lock_away("/home/me/locked");
    let guest = Guest::with(&tree);
    let rights = Rights {
        set: 0o020,
        clear: 0o004,
    };
    let names = ["a", "b", "link", "locked"];
    let (failed, done) = give(&guest.files(), &names, rights, Reach::default());
    assert_eq!(failed, ["/home/me/locked"]);
    assert_eq!(done, 3, "the link has none");
    assert_eq!(tree.mode("/home/me/a"), 0o660);
    assert_eq!(tree.mode("/home/me/b"), 0o771);
}

#[test]
fn rights_reach_into_folders_by_kind() {
    let tree = Tree::default();
    tree.file("/home/me/site/run.sh", "1");
    tree.set_mode("/home/me/site/run.sh", 0o700);
    tree.file("/home/me/site/deep/page", "1");
    tree.set_mode("/home/me/site/deep/page", 0o600);
    tree.file("/etc/outside", "1");
    tree.set_mode("/etc/outside", 0o600);
    tree.link("/home/me/site/out", "/etc");
    // Nobody can look into it before it has its new rights.
    tree.set_mode("/home/me/site", 0o300);
    let guest = Guest::with(&tree);
    let files = guest.files();
    let both = Reach {
        files: true,
        folders: true,
    };
    let (failed, done) = give(&files, &["site"], Rights::exactly(0o755), both);
    assert_eq!((failed.len(), done), (0, 4));
    assert_eq!(tree.mode("/home/me/site"), 0o755);
    assert_eq!(tree.mode("/home/me/site/deep"), 0o755);
    assert_eq!(tree.mode("/home/me/site/run.sh"), 0o755);
    // It was no program, and does not become one.
    assert_eq!(tree.mode("/home/me/site/deep/page"), 0o644);
    assert_eq!(tree.mode("/etc/outside"), 0o600);
    // Closed for its owner as well: only after everything in it.
    let only_files = Reach {
        files: true,
        folders: false,
    };
    let (failed, _) = give(&files, &["site"], Rights::exactly(0), only_files);
    assert_eq!(failed.len(), 0);
    assert_eq!(tree.mode("/home/me/site"), 0);
    assert_eq!(tree.mode("/home/me/site/deep"), 0o755);
    assert_eq!(tree.mode("/home/me/site/deep/page"), 0);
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

// One file on its way.

/// Not the same anywhere, so a lost or doubled piece is noticed.
fn content(size: usize) -> Vec<u8> {
    let numbers = (0_u32..).flat_map(|number| number.wrapping_mul(2_654_435_761).to_le_bytes());
    numbers.take(size).collect()
}

struct Mover {
    tree: Tree,
    guest: Guest,
    files: Files,
    here: tempfile::TempDir,
}

impl Mover {
    fn with(tree: &Tree) -> Self {
        Self::of(Guest::with(tree), tree)
    }

    /// With a server that has a second for every answer.
    fn hasty(tree: &Tree) -> Self {
        let rules = Rules {
            files: Some(tree.clone()),
            ..Rules::default()
        };
        let times = Times {
            connect: Duration::from_secs(5),
            alive: ms(500),
            files: Duration::from_secs(1),
            again: vec![ms(100)],
        };
        Self::of(Guest::timed(rules, times), tree)
    }

    fn of(guest: Guest, tree: &Tree) -> Self {
        Self {
            tree: tree.clone(),
            files: guest.files(),
            guest,
            here: tempfile::tempdir().unwrap(),
        }
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.here.path().join(name);
        fs::write(&path, content).unwrap();
        path
    }

    fn up(&self, from: &Path, to: &str, clash: Clash) -> Result<Outcome, FileError> {
        let told = Arc::new(Progress::default());
        block_on(upload(&self.files, from, &path(to), clash, &told))
    }

    fn down(&self, from: impl AsRef<[u8]>, clash: Clash) -> Result<Outcome, FileError> {
        let told = Arc::new(Progress::default());
        let folder = self.here.path();
        block_on(download(&self.files, &path(from), folder, clash, &told))
    }

    fn here(&self) -> Vec<String> {
        let found = fs::read_dir(self.here.path()).unwrap();
        let names = found.map(|file| file.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.here.path().join(name)).unwrap()
    }
}

#[test]
fn every_byte_arrives() {
    let mover = Mover::with(&Tree::default());
    for size in [0, 1, 40_000_000] {
        let bytes = content(size);
        let from = mover.write("one", &bytes);
        let to = format!("/home/me/{size}");
        assert_eq!(mover.up(&from, &to, Clash::Ask), Ok(Outcome::Done));
        assert!(mover.tree.read(&to) == Some(bytes.clone()), "{size} up");
        assert_eq!(mover.down(&to, Clash::Ask), Ok(Outcome::Done));
        let back = fs::read(mover.here.path().join(size.to_string())).unwrap();
        assert!(back == bytes, "{size} down");
    }
    assert_eq!(mover.tree.paths("/home/me").len(), 3);
    assert_eq!(mover.here(), ["0", "1", "40000000", "one"]);
}

#[test]
fn it_is_told_how_far_it_is() {
    let tree = Tree::default();
    tree.file("/srv/big", content(1_000_000));
    let mover = Mover::with(&tree);
    let told = Arc::new(Progress::default());
    let (from, folder) = (path("/srv/big"), mover.here.path());
    block_on(download(&mover.files, &from, folder, Clash::Ask, &told)).unwrap();
    assert_eq!((told.done(), told.total()), (1_000_000, 1_000_000));
}

#[test]
fn nothing_is_replaced_without_asking() {
    let tree = Tree::default();
    tree.file("/home/me/a", "old one");
    let mover = Mover::with(&tree);
    let from = mover.write("a", "new");
    let old = Side {
        size: 7,
        modified: Some(server::sftp::LONG_AGO),
    };
    let Ok(Outcome::Clashes(Clashing { old: there, new })) =
        mover.up(&from, "/home/me/a", Clash::Ask)
    else {
        panic!("it does not clash")
    };
    assert_eq!((there, new.size), (old, 3));
    assert!(new.modified > Some(server::sftp::LONG_AGO));
    let Ok(Outcome::Clashes(clashing)) = mover.down("/home/me/a", Clash::Ask) else {
        panic!("it does not clash")
    };
    assert_eq!((clashing.old, clashing.new), (new, old));
    for skipped in [
        mover.up(&from, "/home/me/a", Clash::Skip),
        mover.down("/home/me/a", Clash::Skip),
    ] {
        assert_eq!(skipped, Ok(Outcome::Skipped));
    }
    assert_eq!(tree.read("/home/me/a"), Some(b"old one".to_vec()));
    assert_eq!(tree.written(), 0);
    assert_eq!(mover.read("a"), "new");
}

#[test]
fn a_replaced_file_keeps_its_permissions() {
    for no_posix_rename in [false, true] {
        let tree = Tree::default();
        tree.quirk(|quirks| quirks.no_posix_rename = no_posix_rename);
        tree.file("/home/me/run.sh", "old");
        tree.set_mode("/home/me/run.sh", 0o755);
        let mover = Mover::with(&tree);
        let from = mover.write("run.sh", "new");
        let done = mover.up(&from, "/home/me/run.sh", Clash::Replace);
        assert_eq!(done, Ok(Outcome::Done));
        assert_eq!(tree.read("/home/me/run.sh"), Some(b"new".to_vec()));
        assert_eq!(tree.mode("/home/me/run.sh"), 0o755);
        assert_eq!(tree.paths("/home/me"), ["/home/me/run.sh"]);
    }
}

#[test]
fn a_replaced_link_stays_a_link() {
    let tree = Tree::default();
    tree.file("/etc/real.conf", "old");
    tree.link("/home/me/conf", "/etc/real.conf");
    let mover = Mover::with(&tree);
    let from = mover.write("conf", "new");
    let done = mover.up(&from, "/home/me/conf", Clash::Replace);
    assert_eq!(done, Ok(Outcome::Done));
    assert!(tree.is_link("/home/me/conf"));
    assert_eq!(tree.read("/etc/real.conf"), Some(b"new".to_vec()));
    assert_eq!(tree.paths("/etc"), ["/etc/real.conf"]);
}

#[test]
fn both_are_kept_with_a_number() {
    let tree = Tree::default();
    tree.file("/home/me/a.txt", "there");
    tree.file("/home/me/.env", "there");
    let mover = Mover::with(&tree);
    let from = mover.write("a.txt", "here");
    for _ in 0..2 {
        let done = mover.up(&from, "/home/me/a.txt", Clash::KeepBoth);
        assert_eq!(done, Ok(Outcome::Done));
        let done = mover.down("/home/me/a.txt", Clash::KeepBoth);
        assert_eq!(done, Ok(Outcome::Done));
    }
    mover.up(&from, "/home/me/.env", Clash::KeepBoth).unwrap();
    assert_eq!(mover.here(), ["a (2).txt", "a (3).txt", "a.txt"]);
    let there = [
        "/home/me/.env",
        "/home/me/.env (2)",
        "/home/me/a (2).txt",
        "/home/me/a (3).txt",
        "/home/me/a.txt",
    ];
    assert_eq!(tree.paths("/home/me"), there);
    assert_eq!(mover.read("a (3).txt"), "there");
}

#[test]
fn the_old_file_comes_back_when_the_new_one_gets_no_place() {
    let tree = Tree::default();
    tree.quirk(|quirks| quirks.no_posix_rename = true);
    tree.file("/home/me/a", "old");
    let mover = Mover::with(&tree);
    let from = mover.write("a", "new");
    // Only the old one may have the name again.
    tree.quirk(|quirks| quirks.refuses_new = Some(b"/home/me/a".to_vec()));
    let refused = mover.up(&from, "/home/me/a", Clash::Replace);
    assert!(matches!(refused, Err(FileError::Refused(_))), "{refused:?}");
    assert_eq!(tree.read("/home/me/a"), Some(b"old".to_vec()));
    assert_eq!(tree.paths("/home/me"), ["/home/me/a"]);
}

#[test]
fn a_full_disk_harms_nothing() {
    let tree = Tree::default();
    tree.file("/home/me/a", "old");
    tree.quirk(|quirks| quirks.room = Some(1_000_000));
    let mover = Mover::with(&tree);
    let from = mover.write("a", content(5_000_000));
    let refused = mover.up(&from, "/home/me/a", Clash::Replace);
    assert!(matches!(refused, Err(FileError::Refused(_))), "{refused:?}");
    assert_eq!(tree.read("/home/me/a"), Some(b"old".to_vec()));
    assert_eq!(tree.paths("/home/me"), ["/home/me/a"]);
}

#[test]
fn a_file_that_cannot_be_read_says_why() {
    let tree = Tree::default();
    tree.file("/home/me/secret", "1");
    tree.set_mode("/home/me/secret", 0);
    tree.folder("/home/me/closed");
    tree.set_mode("/home/me/closed", 0o500);
    let mover = Mover::with(&tree);
    let io = |text: &str| Err(FileError::Io(text.to_owned()));
    let up = |from: &Path| mover.up(from, "/home/me/a", Clash::Ask);
    let gone = mover.here.path().join("gone");
    assert_eq!(up(&gone), io("The file is not there any more"));
    let used = mover.write("used", "1");
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&used);
    assert_eq!(up(&used), io("Another program uses the file"));
    drop(lock);
    let denied = Err(FileError::Denied);
    assert_eq!(mover.down("/home/me/secret", Clash::Ask), denied);
    assert_eq!(mover.up(&used, "/home/me/closed/a", Clash::Ask), denied);
    assert_eq!(tree.paths("/home/me").len(), 2);
    assert_eq!(mover.here(), ["used"]);
}

#[test]
fn a_file_does_not_replace_a_folder() {
    let tree = Tree::default();
    tree.file("/home/me/a/inside", "1");
    tree.file("/home/me/b", "1");
    let mover = Mover::with(&tree);
    let from = mover.write("a", "1");
    fs::create_dir(mover.here.path().join("b")).unwrap();
    for refused in [
        mover.up(&from, "/home/me/a", Clash::Replace),
        mover.down("/home/me/b", Clash::Replace),
    ] {
        let text = "There is a folder with this name".to_owned();
        assert_eq!(refused, Err(FileError::Io(text)));
    }
    assert!(tree.has("/home/me/a/inside"));
}

#[test]
fn a_bad_name_stays_in_the_folder() {
    let tree = Tree::default();
    let names = [
        (r"..\..\x", ".._.._x"),
        ("C:x", "C_x"),
        ("CON", "_CON"),
        ("a:b", "a_b"),
    ];
    for (name, _) in names {
        tree.file(format!("/odd/{name}"), name);
    }
    let mover = Mover::with(&tree);
    for (name, safe) in names {
        let done = mover.down(format!("/odd/{name}"), Clash::Ask);
        assert_eq!(done, Ok(Outcome::Done), "{name}");
        assert_eq!(mover.read(safe), name);
    }
    assert_eq!(mover.here(), [".._.._x", "C_x", "_CON", "a_b"]);
}

#[test]
fn half_a_file_is_none() {
    let tree = Tree::default();
    tree.file("/home/me/a", content(3_000_000));
    tree.quirk(|quirks| quirks.ends_at = Some(1_000_000));
    let mover = Mover::with(&tree);
    mover.write("a", "old");
    let ended = mover.down("/home/me/a", Clash::Replace);
    let text = "The file ended too early".to_owned();
    assert_eq!(ended, Err(FileError::Io(text)));
    assert_eq!(mover.here(), ["a"]);
    assert_eq!(mover.read("a"), "old");
}

#[test]
fn a_download_replaces_the_old_file() {
    let tree = Tree::default();
    tree.file("/home/me/a", "new");
    let mover = Mover::with(&tree);
    let old = mover.write("a", "a longer old one");
    assert_eq!(mover.down("/home/me/a", Clash::Replace), Ok(Outcome::Done));
    assert_eq!(mover.read("a"), "new");
    // Somebody has it open.
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&old);
    tree.file("/home/me/a", "newer");
    let used = mover.down("/home/me/a", Clash::Replace);
    assert!(matches!(used, Err(FileError::Io(_))), "{used:?}");
    drop(lock);
    assert_eq!(mover.read("a"), "new");
    assert_eq!(mover.here(), ["a"]);
}

#[test]
fn without_a_folder_here_nothing_begins() {
    let tree = Tree::default();
    tree.file("/home/me/a", "1");
    let mover = Mover::with(&tree);
    let (from, gone) = (path("/home/me/a"), mover.here.path().join("gone"));
    let told = Arc::new(Progress::default());
    let failed = block_on(download(&mover.files, &from, &gone, Clash::Ask, &told));
    assert!(matches!(failed, Err(FileError::Io(_))), "{failed:?}");
    assert_eq!(mover.here(), [""; 0]);
}

#[test]
fn a_transfer_that_nobody_wants_cleans_up() {
    let tree = Tree::default();
    tree.quirk(|quirks| quirks.pause = ms(20));
    tree.file("/home/me/a", content(20_000_000));
    let mover = Mover::with(&tree);
    let from = mover.write("b", content(20_000_000));
    let told = Arc::new(Progress::default());
    let there = path("/home/me/b");
    let up = upload(&mover.files, &from, &there, Clash::Ask, &told);
    let down = path("/home/me/a");
    let down = download(&mover.files, &down, mover.here.path(), Clash::Ask, &told);
    let enough = async {
        while tree.paths("/home/me").len() < 2 || mover.here().len() < 2 {
            futures_lite::future::yield_now().await;
        }
    };
    let both = futures_lite::future::zip(up, down);
    block_on(futures_lite::future::or(
        async {
            drop(both.await);
            panic!("it was not stopped")
        },
        enough,
    ));
    until("the end", || {
        tree.paths("/home/me") == ["/home/me/a"] && mover.here() == ["b"]
    });
    assert_eq!(mover.guest.server.sign_ins(), 1);
}

// Many of them.

impl Mover {
    /// Until the queue looks like this.
    fn queue(&self, what: &str, is_it: impl Fn(&[Transfer]) -> bool) -> Vec<Transfer> {
        let changes = self.guest.session.transfers().changes();
        let (start, mut last) = (Instant::now(), Vec::new());
        while start.elapsed() < PATIENCE {
            if let Ok(now) = changes.try_recv() {
                if is_it(&now) {
                    return now;
                }
                last = now;
            }
            std::thread::sleep(ms(5));
        }
        panic!("{what} did not come: {last:#?}")
    }

    fn done(&self) -> Vec<u32> {
        let is_over = |one: &Transfer| one.state.is_over();
        let queue = self.queue("the end", |queue| {
            !queue.is_empty() && queue.iter().all(is_over)
        });
        let skipped = queue.iter().map(|one| match one.state {
            State::Done { skipped } => skipped,
            _ => panic!("{one:#?}"),
        });
        skipped.collect()
    }

    fn put(&self, names: &[&str], folder: &str) {
        let from = names.iter().map(|name| self.here.path().join(name));
        let transfers = self.guest.session.transfers();
        transfers.upload(from.collect(), &path(folder), None);
    }

    fn get(&self, from: &[&str]) {
        let from = from.iter().map(path).collect();
        let transfers = self.guest.session.transfers();
        transfers.download(from, self.here.path(), None);
    }

    fn below(&self) -> Vec<String> {
        let (mut found, mut folders) = (Vec::new(), vec![self.here.path().to_owned()]);
        while let Some(folder) = folders.pop() {
            for item in fs::read_dir(folder).unwrap() {
                let path = item.unwrap().path();
                let name = path.strip_prefix(self.here.path()).unwrap();
                found.push(name.to_str().unwrap().replace('\\', "/"));
                if path.is_dir() {
                    folders.push(path);
                }
            }
        }
        found.sort();
        found
    }
}

fn asks(one: &Transfer) -> bool {
    matches!(one.state, State::Asks { .. })
}

fn runs(one: &Transfer) -> bool {
    matches!(one.state, State::Runs { .. })
}

#[test]
fn two_run_and_the_others_wait() {
    let tree = Tree::default();
    tree.quirk(|quirks| quirks.pause = ms(3));
    let mover = Mover::with(&tree);
    let names = ["a", "b", "c", "d", "e"];
    for name in names {
        mover.write(name, content(3_000_000));
    }
    mover.put(&names, "/home/me");
    let most = std::cell::Cell::new(0);
    mover.queue("the end", |queue| {
        most.set(most.get().max(queue.iter().filter(|one| runs(one)).count()));
        queue.iter().all(|one| one.state.is_over())
    });
    assert_eq!(most.get(), 2);
    assert_eq!(tree.paths("/home/me").len(), 5);
    // One sign-in, one channel to look, and one for all transfers.
    assert_eq!(mover.guest.server.sign_ins(), 1);
}

#[test]
fn a_question_does_not_hold_the_others() {
    let tree = Tree::default();
    for name in ["a", "b", "c"] {
        tree.file(format!("/home/me/{name}"), "old");
    }
    let mover = Mover::with(&tree);
    for name in ["a", "b", "c", "d"] {
        mover.write(name, "new");
    }
    mover.put(&["a", "b", "c", "d"], "/home/me");
    let queue = mover.queue("three questions", |queue| {
        queue.iter().filter(|one| asks(one)).count() == 3 && queue[3].state.is_over()
    });
    let transfers = mover.guest.session.transfers();
    transfers.answer(queue[0].id, Clash::Skip, false);
    mover.queue("one answer", |queue| queue[0].state.is_over());
    assert_eq!(tree.read("/home/me/b"), Some(b"old".to_vec()));
    transfers.answer(queue[1].id, Clash::Replace, true);
    assert_eq!(mover.done(), [1, 0, 0, 0]);
    let read = |name| tree.read(format!("/home/me/{name}")).unwrap();
    assert_eq!(
        ["a", "b", "c", "d"].map(read),
        [&b"old"[..], b"new", b"new", b"new"]
    );
}

#[test]
fn a_folder_goes_there_completely() {
    let tree = Tree::default();
    tree.file("/home/me/site/old", "stays");
    let mover = Mover::with(&tree);
    fs::create_dir_all(mover.here.path().join("site/deep/empty")).unwrap();
    mover.write("site/index.html", "1");
    mover.write("site/deep/Отчёт 1.txt", "2");
    mover.put(&["site"], "/home/me");
    assert_eq!(mover.done(), [0]);
    let all = [
        "/home/me/site",
        "/home/me/site/deep",
        "/home/me/site/deep/empty",
        "/home/me/site/deep/Отчёт 1.txt",
        "/home/me/site/index.html",
        "/home/me/site/old",
    ];
    assert_eq!(tree.paths("/home/me"), all);
}

#[test]
fn a_folder_comes_back_completely() {
    let tree = Tree::default();
    tree.file("/srv/site/index.html", "1");
    tree.file("/srv/site/README", "big");
    tree.file("/srv/site/readme", "small");
    tree.folder("/srv/site/deep/empty");
    tree.file("/data/file", "linked");
    // Around in a circle.
    tree.link("/srv/site/deep/up", "/srv");
    tree.link("/srv/site/file", "/data/file");
    tree.link("/srv/site/gone", "/nowhere");
    let mover = Mover::with(&tree);
    mover.get(&["/srv/site"]);
    assert_eq!(mover.done(), [2]);
    let all = [
        "site",
        "site/README",
        "site/deep",
        "site/deep/empty",
        "site/file",
        "site/index.html",
        "site/readme (2)",
    ];
    assert_eq!(mover.below(), all);
    let both = [mover.read("site/README"), mover.read("site/readme (2)")];
    assert_eq!(both, ["big", "small"]);
}

#[test]
fn one_answer_is_enough_for_a_folder() {
    let tree = Tree::default();
    for name in ["a", "b", "c"] {
        tree.file(format!("/srv/site/{name}"), "new");
    }
    let mover = Mover::with(&tree);
    fs::create_dir(mover.here.path().join("site")).unwrap();
    for name in ["a", "b", "c"] {
        mover.write(&format!("site/{name}"), "old");
    }
    mover.get(&["/srv/site"]);
    let transfers = mover.guest.session.transfers();
    let first = mover.queue("a question", |queue| queue.iter().any(asks));
    transfers.answer(first[0].id, Clash::Skip, false);
    let State::Asks { name, .. } = &first[0].state else {
        unreachable!()
    };
    let is_next =
        |one: &Transfer| matches!(&one.state, State::Asks { name: now, .. } if now != name);
    let next = mover.queue("the next question", |queue| queue.iter().any(is_next));
    transfers.answer(next[0].id, Clash::Replace, true);
    assert_eq!(mover.done(), [1]);
    let read = |name: &str| mover.read(&format!("site/{name}"));
    let now = ["a", "b", "c"].map(read);
    assert_eq!(now.iter().filter(|text| *text == "new").count(), 2);
}

#[test]
fn a_slow_line_is_no_failure() {
    let tree = Tree::default();
    let bytes = content(5_000_000);
    tree.file("/srv/down", bytes.clone());
    // Every single piece is in time, but not all that were asked for together.
    tree.quirk(|quirks| quirks.pause = ms(120));
    let mover = Mover::hasty(&tree);
    mover.get(&["/srv/down"]);
    assert_eq!(mover.done(), [0]);
    assert!(fs::read(mover.here.path().join("down")).unwrap() == bytes);
}

#[test]
fn a_connection_that_falls_silent_only_delays() {
    let tree = Tree::default();
    tree.quirk(|quirks| quirks.pause = ms(20));
    let bytes = content(8_000_000);
    tree.file("/srv/down", bytes.clone());
    let mover = Mover::hasty(&tree);
    mover.get(&["/srv/down"]);
    mover.queue(
        "the middle",
        |queue| matches!(queue[0].state, State::Runs { done, .. } if done > 1_000_000),
    );
    mover.guest.server.fall_silent();
    mover.guest.signs_in_again();
    assert_eq!(mover.done(), [0]);
    assert!(fs::read(mover.here.path().join("down")).unwrap() == bytes);
}

#[test]
fn an_answer_outlives_a_loss() {
    let tree = Tree::default();
    tree.quirk(|quirks| quirks.pause = ms(20));
    let bytes = content(8_000_000);
    tree.file("/srv/down", bytes.clone());
    let mover = Mover::with(&tree);
    mover.write("down", "old");
    mover.get(&["/srv/down"]);
    let queue = mover.queue("a question", |queue| queue.iter().any(asks));
    let transfers = mover.guest.session.transfers();
    transfers.answer(queue[0].id, Clash::Replace, false);
    mover.queue(
        "the middle",
        |queue| matches!(queue[0].state, State::Runs { done, .. } if done > 1_000_000),
    );
    mover.guest.server.hang_up();
    mover.guest.signs_in_again();
    let end = mover.queue("the end or a question", |queue| {
        queue[0].state.is_over() || asks(&queue[0])
    });
    assert_eq!(end[0].state, State::Done { skipped: 0 });
    assert!(fs::read(mover.here.path().join("down")).unwrap() == bytes);
}

#[test]
fn a_question_says_in_which_folder() {
    let tree = Tree::default();
    tree.file("/srv/site/css/index.html", "new");
    let mover = Mover::with(&tree);
    fs::create_dir_all(mover.here.path().join("site/css")).unwrap();
    mover.write("site/css/index.html", "old");
    mover.get(&["/srv/site"]);
    let named = |queue: &[Transfer]| matches!(&queue[0].state, State::Asks { name, .. } if name == "site/css/index.html");
    mover.queue("the whole name", named);
    mover.guest.session.transfers().clear_ended();
    tree.file("/home/me/site/css/index.html", "old");
    mover.put(&["site"], "/home/me");
    mover.queue("the whole name", |queue| named(&queue[1..]));
}

#[test]
fn a_lost_connection_only_delays() {
    let tree = Tree::default();
    tree.quirk(|quirks| quirks.pause = ms(5));
    let bytes = content(12_000_000);
    tree.file("/srv/down", bytes.clone());
    let mover = Mover::with(&tree);
    mover.write("up", &bytes);
    mover.put(&["up"], "/home/me");
    mover.get(&["/srv/down"]);
    let is_half =
        |one: &Transfer| matches!(one.state, State::Runs { done, .. } if done > 1_000_000);
    mover.queue("the middle", |queue| {
        queue.len() == 2 && queue.iter().all(is_half)
    });
    mover.guest.server.hang_up();
    let waits = |one: &Transfer| one.state == State::Waits;
    mover.queue("the wait", |queue| queue.iter().all(waits));
    mover.guest.signs_in_again();
    assert_eq!(mover.done(), [0, 0]);
    assert!(tree.read("/home/me/up") == Some(bytes.clone()));
    assert!(fs::read(mover.here.path().join("down")).unwrap() == bytes);
    until("order", || {
        tree.paths("/home/me") == ["/home/me/up"] && mover.here() == ["down", "up"]
    });
}

#[test]
fn a_cancelled_one_leaves_nothing_and_can_begin_again() {
    let tree = Tree::default();
    tree.quirk(|quirks| quirks.pause = ms(5));
    let mover = Mover::with(&tree);
    mover.write("a", content(8_000_000));
    mover.put(&["a"], "/home/me");
    let queue = mover.queue("the start", |queue| {
        queue.iter().any(runs) && !tree.paths("/home/me").is_empty()
    });
    let transfers = mover.guest.session.transfers();
    transfers.cancel(queue[0].id);
    mover.queue("the end", |queue| queue[0].state == State::Cancelled);
    until("order", || tree.paths("/home/me").is_empty());
    transfers.again(queue[0].id);
    assert_eq!(mover.done(), [0]);
    transfers.clear_ended();
    mover.queue("nothing", |queue| queue.is_empty());
}

#[test]
fn a_failure_concerns_nobody_else() {
    let tree = Tree::default();
    tree.file("/srv/site/open", "1");
    tree.file("/srv/site/secret", "2");
    tree.set_mode("/srv/site/secret", 0);
    tree.file("/srv/other", "3");
    let mover = Mover::with(&tree);
    mover.get(&["/srv/site", "/srv/other"]);
    let queue = mover.queue("both", |queue| {
        queue.len() == 2 && queue.iter().all(|one| one.state.is_over())
    });
    let reason = "site/secret: The server does not permit it".to_owned();
    assert_eq!(queue[0].state, State::Failed(reason));
    assert_eq!(queue[1].state, State::Done { skipped: 0 });
    // Goes on where it was, and does not ask about its own files.
    tree.set_mode("/srv/site/secret", 0o644);
    mover.guest.session.transfers().again(queue[0].id);
    assert_eq!(mover.done(), [0, 0]);
    assert_eq!(mover.read("site/secret"), "2");
}

#[test]
fn a_file_is_no_folder() {
    let tree = Tree::default();
    tree.file("/home/me/site", "a file");
    let mover = Mover::with(&tree);
    fs::create_dir(mover.here.path().join("site")).unwrap();
    mover.write("site/a", "1");
    mover.put(&["site"], "/home/me");
    let queue = mover.queue("the end", |queue| {
        queue.iter().any(|one| one.state.is_over())
    });
    let reason = "site: There is a file with the name of a folder".to_owned();
    assert_eq!(queue[0].state, State::Failed(reason));
}

#[test]
fn the_end_of_the_session_leaves_nothing_half_finished() {
    for is_asked in [true, false] {
        let tree = Tree::default();
        tree.quirk(|quirks| quirks.pause = ms(5));
        tree.file("/srv/b", content(8_000_000));
        let mover = Mover::with(&tree);
        mover.write("a", content(8_000_000));
        mover.put(&["a"], "/home/me");
        mover.get(&["/srv/b"]);
        mover.queue("the start", |queue| {
            queue.iter().filter(|one| runs(one)).count() == 2
                && !tree.paths("/home/me").is_empty()
                && mover.here().len() == 2
        });
        if is_asked {
            block_on(mover.guest.session.transfers().stop());
            assert_eq!(tree.paths("/home/me"), [""; 0]);
            assert_eq!(mover.here(), ["a"]);
            continue;
        }
        let Mover { guest, here, .. } = mover;
        drop(guest.session);
        until("order", || {
            tree.paths("/home/me").is_empty() && fs::read_dir(here.path()).unwrap().count() == 1
        });
    }
}

#[test]
fn the_terminal_stays_quick_meanwhile() {
    let tree = Tree::default();
    tree.file("/srv/big", vec![7; 200_000_000]);
    let mover = Mover::with(&tree);
    let (shell, said) = block_on(mover.guest.session.shell(Start::new(80, 24))).unwrap();
    mover.get(&["/srv/big"]);
    mover.queue("the start", |queue| queue.iter().any(runs));
    while said.try_recv().is_ok() {}
    let mut times = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        shell.write(b"x".to_vec()).unwrap();
        block_on(said.recv()).unwrap();
        times.push(start.elapsed());
    }
    let queue = mover.queue("a look", |_| true);
    assert!(queue.iter().any(runs), "it was over too early");
    times.sort();
    assert!(times[7] < ms(100), "{times:?}");
}

// Speed. `just measure-files`

#[test]
#[ignore = "a measurement, for a release build"]
fn measure() {
    const SIZE: usize = 512 << 20;
    let tree = Tree::default();
    let guest = Guest::with(&tree);
    let files = guest.files();
    let folder = tempfile::tempdir().unwrap();
    let (here, back) = (folder.path().join("big"), folder.path().join("back"));
    fs::create_dir(&back).unwrap();
    fs::write(&here, vec![7; SIZE]).unwrap();
    let there = RemotePath::new("/home/me/big");
    let progress = Arc::new(Progress::default());
    let told = |what: &str, time: Duration| {
        #[allow(clippy::cast_precision_loss, reason = "a rough number")]
        let speed = SIZE as f64 / 1e6 / time.as_secs_f64();
        println!("{what}: {speed:.0} MB/s");
    };
    for _ in 0..3 {
        let start = Instant::now();
        let up = upload(&files, &here, &there, Clash::Replace, &progress);
        assert_eq!(block_on(up).unwrap(), Outcome::Done);
        told("up", start.elapsed());
        let start = Instant::now();
        let down = download(&files, &there, &back, Clash::Replace, &progress);
        assert_eq!(block_on(down).unwrap(), Outcome::Done);
        told("down", start.elapsed());
    }
}

/// Against a server that is there already, for a check by hand. `RMOTE_SFTP` has its port, and
/// `RMOTE_SFTP_HOME` a folder with `id_ed25519` and `known_hosts`.
#[test]
#[ignore = "needs a server"]
fn a_real_server() {
    let port = std::env::var("RMOTE_SFTP").unwrap().parse().unwrap();
    let home = PathBuf::from(std::env::var("RMOTE_SFTP_HOME").unwrap());
    let address = Address {
        user: Some(std::env::var("USERNAME").unwrap()),
        host: "127.0.0.1".to_owned(),
        port,
    };
    let settings = Settings {
        known_hosts: KnownHosts::new(home.join("known_hosts")),
        keys: vec![home.join("id_ed25519")],
        agent: Agent::None,
        times: Times {
            connect: Duration::from_secs(5),
            alive: Duration::from_secs(5),
            files: Duration::from_secs(30),
            again: Vec::new(),
        },
        vault: Vault::in_memory(),
        way: Way::Any,
        credential: None,
        route: Route::default(),
        compression: false,
        ftp: None,
    };
    let (session, status) = Session::connect(address, settings);
    until("work", || {
        matches!(status.try_recv(), Ok(Status::Works { .. }))
    });
    let files = block_on(session.files()).unwrap();
    let there = block_on(files.home()).unwrap().join("проба".as_bytes());
    block_on(files.make_folder(&there)).unwrap();

    let folder = tempfile::tempdir().unwrap();
    let here = folder.path().join("from");
    fs::create_dir_all(here.join("папка/внутри")).unwrap();
    fs::write(here.join("папка/внутри/файл.txt"), "привет").unwrap();
    let big: Vec<u8> = (0..200_000_000_u32).map(|ix| (ix / 7) as u8).collect();
    fs::write(here.join("big"), &big).unwrap();
    let transfers = session.transfers();
    let changes = transfers.changes();
    let done = |what: &str, count: usize| {
        let start = Instant::now();
        loop {
            let now = changes.recv_blocking().unwrap();
            let failed = now.iter().find(|one| matches!(one.state, State::Failed(_)));
            assert!(failed.is_none(), "{failed:?}");
            let is_done = |one: &Transfer| matches!(one.state, State::Done { .. });
            if now.len() == count && now.iter().all(is_done) {
                println!("{what}: {:?}", start.elapsed());
                return;
            }
        }
    };
    transfers.upload(vec![here.join("папка"), here.join("big")], &there, None);
    done("up", 2);
    let back = folder.path().join("back");
    fs::create_dir(&back).unwrap();
    transfers.download(
        vec![there.join("папка".as_bytes()), there.join(b"big")],
        &back,
        None,
    );
    done("down", 4);
    assert_eq!(
        fs::read_to_string(back.join("папка/внутри/файл.txt")).unwrap(),
        "привет"
    );
    assert!(fs::read(back.join("big")).unwrap() == big);

    // Another one for the same name keeps the rights.
    let script = block_on(files.home()).unwrap().join(b"run.sh");
    fs::write(here.join("run.sh"), "#!/bin/sh\necho new\n").unwrap();
    let told = Arc::new(Progress::default());
    let replaced = upload(&files, &here.join("run.sh"), &script, Clash::Replace, &told);
    assert_eq!(block_on(replaced).unwrap(), Outcome::Done);
    let renamed = there.join("имя".as_bytes());
    block_on(files.rename(&there.join(b"big"), &renamed)).unwrap();
    block_on(files.delete(vec![there.clone()])).unwrap();
    let left = block_on(files.list(&there.parent().unwrap())).unwrap();
    assert!(left.iter().all(|item| item.name != "проба".as_bytes()));
}

// What the server does by itself.

#[test]
fn owners_have_names() {
    let tree = Tree::default();
    tree.file(
        "/etc/passwd",
        "root:x:0:0::/root:/bin/sh\nme:x:1000:1000::/home/me:\n",
    );
    tree.file("/etc/group", "root:x:0:\nwww-data:x:33:me\n");
    tree.file("/srv/a", "1");
    tree.file("/srv/b", "1");
    tree.file("/srv/c", "1");
    tree.set_owner("/srv/a", 1000, 33);
    tree.set_owner("/srv/b", 4242, 0);
    tree.set_mode("/srv/a", 0o4750);
    let guest = Guest::with(&tree);
    let items = block_on(guest.files().list(&path("/srv"))).unwrap();
    let who = |ix: usize| (items[ix].owner.as_deref(), items[ix].group.as_deref());
    assert_eq!(who(0), (Some("me"), Some("www-data")));
    assert_eq!(items[0].mode, Some(0o4750));
    assert_eq!(who(1), (Some("4242"), Some("root")));
    assert_eq!(who(2), (None, None), "nothing is invented");
}

#[test]
fn people_of_a_company_have_names() {
    let tree = Tree::default();
    tree.file("/etc/passwd", "root:x:0:0::/root:/bin/sh\n");
    tree.know(
        "passwd",
        "ann.lee:*:1204614808:1204600513:Ann Lee:/home/ann.lee:/bin/bash",
    );
    tree.know("group", "domain users:*:1204600513:ann.lee,bob");
    for (name, user) in [("/srv/a", 1_204_614_808), ("/srv/b", 77), ("/srv/c", 0)] {
        tree.file(name, "1");
        tree.set_owner(name, user, 1_204_600_513);
    }
    let guest = Guest::with(&tree);
    let files = guest.files();
    let items = block_on(files.list(&path("/srv"))).unwrap();
    let who = |ix: usize| (items[ix].owner.as_deref(), items[ix].group.as_deref());
    assert_eq!(who(0), (Some("ann.lee"), Some("domain users")));
    assert_eq!(who(1).0, Some("77"), "nobody knows this one");
    assert_eq!(who(2).0, Some("root"));
    // Whoever is known, or known by nobody, is not asked about again.
    let asked = guest.server.commands().len();
    block_on(files.list(&path("/srv"))).unwrap();
    assert_eq!(guest.server.commands().len(), asked);
}

#[test]
fn a_new_file_never_replaces() {
    let tree = Tree::default();
    tree.file("/home/me/old", "1");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let make = |name| block_on(files.make_file(&path(name)));
    assert_eq!(make("/home/me/new"), Ok(()));
    assert_eq!(tree.read("/home/me/new"), Some(Vec::new()));
    assert_eq!(make("/home/me/old"), Err(FileError::Exists));
    assert_eq!(tree.read("/home/me/old"), Some(b"1".to_vec()));
}

#[test]
fn a_copy_has_everything_inside() {
    let tree = Tree::default();
    tree.file("/home/me/it's; a $site\n/index.html", "1");
    tree.file("/home/me/a.txt", "a");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let odd = path("/home/me/it's; a $site\n");
    block_on(files.copy(vec![odd, path("/home/me/a.txt")], &path("/home/me"))).unwrap();
    assert!(tree.has("/home/me/it's; a $site\n (2)/index.html"));
    assert_eq!(tree.read("/home/me/a (2).txt"), Some(b"a".to_vec()));
}

#[test]
fn a_folder_is_not_copied_into_itself() {
    let tree = Tree::default();
    tree.file("/home/me/site/sub/x", "1");
    tree.file("/home/me/site2/y", "1");
    tree.link("/home/me/round", "/home/me/site/sub");
    let guest = Guest::with(&tree);
    let files = guest.files();
    for to in ["/home/me/site", "/home/me/site/sub", "/home/me/round"] {
        let from = vec![path("/home/me/site")];
        let copied = block_on(files.copy(from.clone(), &path(to)));
        assert!(matches!(copied, Err(FileError::Io(_))), "{to}");
        assert!(block_on(files.move_to(from, &path(to))).is_err(), "{to}");
    }
    // The name only begins in the same way.
    block_on(files.copy(vec![path("/home/me/site")], &path("/home/me/site2"))).unwrap();
    assert!(tree.has("/home/me/site2/site/sub/x"));
}

#[test]
fn moving_replaces_nothing_and_reaches_other_disks() {
    let tree = Tree::default();
    tree.file("/home/me/a", "a");
    tree.file("/home/me/b", "b");
    tree.file("/data/b", "old");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let go = |name| block_on(files.move_to(vec![path(name)], &path("/data")));
    assert_eq!(go("/home/me/b"), Err(FileError::Exists));
    assert_eq!(tree.read("/data/b"), Some(b"old".to_vec()));
    tree.quirk(|quirks| quirks.other_disk = Some(b"/data".to_vec()));
    assert_eq!(go("/home/me/a"), Ok(()));
    assert_eq!(tree.read("/data/a"), Some(b"a".to_vec()));
    assert!(!tree.has("/home/me/a"));
}

#[test]
fn an_archive_has_a_name_of_its_own() {
    let tree = Tree::default();
    tree.file("/home/me/-rf", "1");
    tree.file("/home/me/b", "1");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let pack = |names: &[&str]| {
        let names = names.iter().map(|name| name.as_bytes().to_vec());
        block_on(files.pack(&path("/home/me"), names.collect()))
    };
    assert_eq!(pack(&["-rf"]), Ok(b"-rf.tar.gz".to_vec()));
    assert_eq!(pack(&["-rf", "b"]), Ok(b"me.tar.gz".to_vec()));
    assert_eq!(pack(&["b", "-rf"]), Ok(b"me.tar (2).gz".to_vec()));
    let refused = pack(&["gone"]);
    assert_eq!(
        refused,
        Err(FileError::Refused("tar: no such luck".to_owned()))
    );
    assert!(!tree.has("/home/me/gone.tar.gz"), "half an archive goes");
}

#[test]
fn rights_are_changed() {
    let tree = Tree::default();
    tree.file("/home/me/run.sh", "1");
    let guest = Guest::with(&tree);
    let files = guest.files();
    block_on(files.set_mode(&path("/home/me/run.sh"), 0o755)).unwrap();
    assert_eq!(tree.mode("/home/me/run.sh"), 0o755);
    assert_eq!(tree.read("/home/me/run.sh"), Some(b"1".to_vec()));
}

// Edited here.

#[test]
fn a_saved_file_goes_back() {
    let tree = Tree::default();
    tree.file("/etc/app.conf", "one");
    tree.set_mode("/etc/app.conf", 0o600);
    let guest = Guest::with(&tree);
    let files = guest.files();
    let mut editing = block_on(Editing::begin(&files, &path("/etc/app.conf"))).unwrap();
    assert_eq!(fs::read(editing.file()).unwrap(), b"one");
    assert!(!block_on(editing.is_changed()));
    assert!(!block_on(editing.has_settled()));
    assert_eq!(block_on(editing.send(&files, false)), Ok(Saved::Same));
    fs::write(editing.file(), "two!").unwrap();
    assert!(block_on(editing.is_changed()));
    assert!(!block_on(editing.has_settled()), "it may be half a file");
    assert!(block_on(editing.has_settled()));
    assert_eq!(block_on(editing.send(&files, false)), Ok(Saved::Sent));
    assert_eq!(tree.read("/etc/app.conf"), Some(b"two!".to_vec()));
    assert_eq!(tree.mode("/etc/app.conf"), 0o600);
    // And once more, though the server has a new one now: it is ours.
    fs::write(editing.file(), "three").unwrap();
    assert_eq!(block_on(editing.send(&files, false)), Ok(Saved::Sent));
    let folder = editing.file().parent().unwrap().to_owned();
    drop(editing);
    until("the end of the copy", || !folder.exists());
}

#[test]
fn a_file_changed_there_is_not_overwritten() {
    let tree = Tree::default();
    tree.file("/etc/app.conf", "one");
    let guest = Guest::with(&tree);
    let files = guest.files();
    let mut editing = block_on(Editing::begin(&files, &path("/etc/app.conf"))).unwrap();
    fs::write(editing.file(), "mine").unwrap();
    tree.rewrite("/etc/app.conf", b"somebody else's");
    assert_eq!(
        block_on(editing.send(&files, false)),
        Ok(Saved::ChangedThere)
    );
    assert_eq!(
        tree.read("/etc/app.conf"),
        Some(b"somebody else's".to_vec())
    );
    assert!(block_on(editing.is_changed()), "it is still to be sent");
    assert_eq!(block_on(editing.send(&files, true)), Ok(Saved::Sent));
    assert_eq!(tree.read("/etc/app.conf"), Some(b"mine".to_vec()));
}
