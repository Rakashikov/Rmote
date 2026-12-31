//! Signs in to servers of FTP that run inside the test, and works with their files.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod server;

use std::{
    fs,
    io::Write as _,
    net::TcpListener,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use futures_lite::future::block_on;
use rmote_core::{
    Address, Agent, Answer, Certificates, Clash, Credential, Encryption, Entry, FileError, Files,
    FtpSettings, Kind, KnownHosts, Outcome, Progress, Question, RemotePath, Route, SeenCertificate,
    Session, Settings, State, Status, Times, Transfer, Vault, Way, With, download, upload,
};
use server::{
    ftp::{Certificate, End, FtpServer, Rules, Safety, Speech},
    sftp::Tree,
};

const PATIENCE: Duration = Duration::from_secs(15);

fn ms(times: u64) -> Duration {
    Duration::from_millis(times)
}

fn path(path: impl AsRef<[u8]>) -> RemotePath {
    RemotePath::new(path.as_ref())
}

fn content(size: usize) -> Vec<u8> {
    (0..size).map(|ix| (ix * 7 + ix / 251) as u8).collect()
}

struct Client {
    _folder: Arc<tempfile::TempDir>,
    settings: Settings,
    address: Address,
}

struct Talk {
    session: Session,
    status: Receiver<Status>,
    seen: Vec<Status>,
    here: Arc<tempfile::TempDir>,
}

impl Client {
    fn of(server: &FtpServer, encryption: Encryption) -> Self {
        let folder = Arc::new(tempfile::tempdir().unwrap());
        let certificates = folder.path().join("certificates.json");
        Self {
            settings: Settings {
                known_hosts: KnownHosts::new(folder.path().join("known_hosts")),
                keys: Vec::new(),
                agent: Agent::None,
                times: Times {
                    connect: Duration::from_secs(5),
                    alive: ms(100),
                    files: Duration::from_secs(5),
                    again: vec![ms(100), ms(200), ms(400)],
                },
                vault: Vault::in_memory(),
                way: Way::Any,
                credential: None,
                route: Route::default(),
                compression: false,
                ftp: Some(FtpSettings {
                    encryption,
                    certificates: Certificates::new(certificates),
                }),
            },
            _folder: folder,
            address: Address {
                user: Some("me".to_owned()),
                host: "127.0.0.1".to_owned(),
                port: server.port,
            },
        }
    }

    fn connect(&self) -> Talk {
        let (session, status) = Session::connect(self.address.clone(), self.settings.clone());
        Talk {
            session,
            status,
            seen: Vec::new(),
            here: Arc::new(tempfile::tempdir().unwrap()),
        }
    }
}

impl Talk {
    fn next(&mut self) -> Status {
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            if let Ok(status) = self.status.try_recv() {
                self.seen.push(status.clone());
                return status;
            }
            std::thread::sleep(ms(2));
        }
        panic!("nothing more after {:#?}", self.seen)
    }

    fn until(&mut self, what: &str, is_it: impl Fn(&Status) -> bool) -> Status {
        loop {
            let status = self.next();
            if is_it(&status) {
                return status;
            }
            let is_end = matches!(status, Status::Refused { .. } | Status::Asks { .. });
            assert!(!is_end, "{what} did not come: {:#?}", self.seen);
        }
    }

    fn question(&mut self) -> Question {
        match self.until("a question", |status| matches!(status, Status::Asks { .. })) {
            Status::Asks { question, .. } => question,
            _ => unreachable!(),
        }
    }

    fn works(&mut self) {
        self.until("work", |status| matches!(status, Status::Works { .. }));
    }

    fn refused(&mut self) -> String {
        match self.until("no", |status| matches!(status, Status::Refused { .. })) {
            Status::Refused { reason } => reason,
            _ => unreachable!(),
        }
    }

    fn says(&self, text: &str) {
        self.session.answer(Answer::Secret(text.to_owned().into()));
    }

    fn certificate(&mut self) -> SeenCertificate {
        match self.question() {
            Question::NewCertificate(seen) => seen,
            question => panic!("{question:?}"),
        }
    }

    fn password(&mut self) {
        let question = self.question();
        assert_eq!(question, password(false));
        self.says("right");
    }

    /// With everything that is asked on the way.
    fn enter(&mut self) {
        loop {
            match self.next() {
                Status::Works { .. } => return,
                Status::Asks { question, .. } => match question {
                    Question::Password { .. } => self.says("right"),
                    _ => self.session.answer(Answer::Trust),
                },
                Status::Refused { reason } => panic!("{reason}"),
                _ => {}
            }
        }
    }

    fn files(&self) -> Files {
        block_on(self.session.files()).unwrap()
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.here.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn up(&self, name: &str, to: &str, clash: Clash) -> Result<Outcome, FileError> {
        let told = Arc::new(Progress::default());
        let from = self.here.path().join(name);
        block_on(upload(&self.files(), &from, &path(to), clash, &told))
    }

    fn down(&self, from: &str, clash: Clash) -> Result<Outcome, FileError> {
        let told = Arc::new(Progress::default());
        let folder = self.here.path();
        block_on(download(&self.files(), &path(from), folder, clash, &told))
    }

    fn here(&self) -> Vec<String> {
        let found = fs::read_dir(self.here.path()).unwrap();
        let names = found.map(|file| file.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    fn queue(&self, what: &str, is_it: impl Fn(&[Transfer]) -> bool) -> Vec<Transfer> {
        let changes = self.session.transfers().changes();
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

    fn done(&self) {
        let queue = self.queue("the end", |queue| {
            !queue.is_empty() && queue.iter().all(|one| one.state.is_over())
        });
        for one in queue {
            assert!(matches!(one.state, State::Done { .. }), "{one:#?}");
        }
    }
}

fn password(is_again: bool) -> Question {
    Question::Password {
        user: "me".to_owned(),
        is_again,
        was_kept: false,
        is_free: false,
        said: is_again.then(|| "Login incorrect.".to_owned()),
    }
}

/// Somebody who is in.
fn inside(rules: Rules) -> (FtpServer, Talk) {
    let encryption = match rules.safety {
        Safety::Implicit => Encryption::Implicit,
        Safety::Explicit => Encryption::Possible,
        Safety::None => Encryption::None,
    };
    let server = FtpServer::start(rules);
    let mut talk = Client::of(&server, encryption).connect();
    talk.enter();
    (server, talk)
}

fn every_way() -> impl Iterator<Item = Rules> {
    let safeties = [Safety::None, Safety::Explicit, Safety::Implicit];
    let speeches = [Speech::Facts, Speech::Unix, Speech::Dos];
    let both = safeties
        .into_iter()
        .flat_map(move |safety| speeches.map(|speech| (safety, speech)));
    both.map(|(safety, speech)| Rules {
        safety,
        speech,
        knows_epsv: speech != Speech::Dos,
        ..Rules::default()
    })
}

// The way in.

#[test]
fn a_new_certificate_is_shown_before_anything_is_sent() {
    let server = FtpServer::start(Rules::default());
    let client = Client::of(&server, Encryption::Possible);
    let mut talk = client.connect();
    let seen = talk.certificate();
    assert_eq!(seen.to, "ftp.example.com");
    assert!(seen.is_own);
    assert_eq!(server.said(), ["AUTH TLS"]);
    // Nobody waits there while people compare.
    let start = Instant::now();
    while server.now() > 0 {
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(ms(5));
    }
    talk.session.answer(Answer::Trust);
    talk.password();
    talk.works();
    assert_eq!(server.has_heard("PROT P"), 1);
    // And it is known from now on.
    let mut talk = client.connect();
    assert_eq!(talk.question(), password(false));
}

#[test]
fn whoever_does_not_trust_goes_away() {
    let server = FtpServer::start(Rules::default());
    let client = Client::of(&server, Encryption::Possible);
    let mut talk = client.connect();
    talk.certificate();
    talk.session.answer(Answer::Cancel);
    assert_eq!(talk.next(), Status::Closed);
    client.connect().certificate();
    assert_eq!(server.has_heard("USER"), 0);
}

#[test]
fn a_changed_certificate_is_told_apart() {
    let server = FtpServer::start(Rules::default());
    let client = Client::of(&server, Encryption::Possible);
    let mut talk = client.connect();
    let first = talk.certificate();
    talk.session.answer(Answer::Trust);
    talk.question();
    server.change(|rules| rules.certificate = Certificate::Two);
    let mut talk = client.connect();
    let Question::ChangedCertificate { before, now } = talk.question() else {
        panic!("{:#?}", talk.seen)
    };
    assert_ne!(now.fingerprint, first.fingerprint);
    assert_eq!(before, Some(first.fingerprint));
    assert_eq!(server.has_heard("PASS"), 0);
}

#[test]
fn without_encryption_somebody_has_to_agree() {
    let rules = Rules {
        safety: Safety::None,
        ..Rules::default()
    };
    let server = FtpServer::start(rules);
    let client = Client::of(&server, Encryption::Possible);
    let mut talk = client.connect();
    let open = Question::Unencrypted { did_encrypt: false };
    assert_eq!(talk.question(), open);
    assert_eq!(server.said(), ["AUTH TLS"]);
    talk.session.answer(Answer::Trust);
    talk.password();
    talk.works();
    // Not a second time while it lives.
    server.go_down(true);
    talk.until("a loss", |status| matches!(status, Status::Lost { .. }));
    server.go_down(false);
    talk.works();
    // But for the next one.
    assert_eq!(client.connect().question(), open);
}

#[test]
fn encryption_that_is_gone_is_told() {
    let server = FtpServer::start(Rules::default());
    let client = Client::of(&server, Encryption::Possible);
    client.connect().enter();
    server.change(|rules| rules.safety = Safety::None);
    let gone = Question::Unencrypted { did_encrypt: true };
    assert_eq!(client.connect().question(), gone);
}

#[test]
fn whoever_wants_none_is_not_asked() {
    let rules = Rules {
        safety: Safety::None,
        ..Rules::default()
    };
    let server = FtpServer::start(rules);
    let mut talk = Client::of(&server, Encryption::None).connect();
    talk.password();
    talk.works();
    assert_eq!(server.has_heard("AUTH"), 0);
}

#[test]
fn nothing_slips_in_before_the_encryption() {
    let server = FtpServer::start(Rules {
        slips_in: "\r\n230 You are in",
        ..Rules::default()
    });
    let reason = Client::of(&server, Encryption::Possible)
        .connect()
        .refused();
    assert!(reason.contains("does not speak FTP"), "{reason}");
}

#[test]
fn something_else_is_no_server_of_ftp() {
    let server = FtpServer::start(Rules {
        hello: "SSH-2.0-OpenSSH_9.6",
        ..Rules::default()
    });
    let reason = Client::of(&server, Encryption::Possible)
        .connect()
        .refused();
    assert!(reason.contains("does not speak FTP"), "{reason}");
}

#[test]
fn endless_words_are_not_listened_to() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            while stream.write_all(&[b'a'; 4096]).is_ok() {}
        }
    });
    let server = FtpServer::start(Rules::default());
    let mut client = Client::of(&server, Encryption::Possible);
    client.address.port = port;
    let reason = client.connect().refused();
    assert!(reason.contains("does not speak FTP"), "{reason}");
}

#[test]
fn a_wrong_password_is_asked_again_and_a_full_server_is_not() {
    let server = FtpServer::start(Rules::default());
    let client = Client::of(&server, Encryption::Possible);
    let mut talk = client.connect();
    talk.certificate();
    talk.session.answer(Answer::Trust);
    assert_eq!(talk.question(), password(false));
    talk.says("wrong");
    assert_eq!(talk.question(), password(true));
    talk.says("right");
    talk.works();
    server.change(|rules| rules.full = Some("530 Sorry, too many users"));
    let mut talk = client.connect();
    talk.password();
    let reason = talk.refused();
    assert!(reason.contains("too many users"), "{reason}");
    assert_eq!(server.has_heard("PASS"), 3);
}

#[test]
fn an_answer_that_comes_late_is_used_once_more() {
    let server = FtpServer::start(Rules {
        hurries: Some(ms(200)),
        ..Rules::default()
    });
    let mut talk = Client::of(&server, Encryption::Possible).connect();
    talk.certificate();
    talk.session.answer(Answer::Trust);
    assert_eq!(talk.question(), password(false));
    std::thread::sleep(ms(500));
    talk.says("right");
    talk.works();
}

#[test]
fn guests_have_no_password() {
    let server = FtpServer::start(Rules::default());
    let mut client = Client::of(&server, Encryption::Possible);
    client.address.user = Some("anonymous".to_owned());
    let mut talk = client.connect();
    talk.certificate();
    talk.session.answer(Answer::Trust);
    talk.works();
}

#[test]
fn a_lost_connection_comes_back() {
    let (server, mut talk) = inside(Rules::default());
    server.go_down(true);
    talk.until("a loss", |status| matches!(status, Status::Lost { .. }));
    std::thread::sleep(ms(150));
    server.go_down(false);
    talk.works();
    assert_eq!(block_on(talk.files().home()), Ok(path("/home/me")));
}

/// Servers send away whoever is quiet, and nobody has to notice.
#[test]
fn a_closed_line_is_opened_again() {
    let (server, mut talk) = inside(Rules::default());
    let signed_in = server.has_heard("PASS");
    server.cut();
    let start = Instant::now();
    while server.has_heard("PASS") == signed_in {
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(ms(5));
    }
    for _ in 0..2 {
        let status = talk.next();
        assert!(matches!(status, Status::Works { .. }), "{status:?}");
    }
    assert!(block_on(talk.files().list(&path("/"))).is_ok());
}

// Files.

#[test]
fn a_folder_is_listed_in_every_way() {
    for rules in every_way() {
        let (tree, what) = (rules.tree.clone(), (rules.safety, rules.speech));
        tree.file("/srv/b & c.txt", "hello");
        tree.folder("/srv/a folder");
        tree.file("/srv/Отчёт", "1");
        if what.1 != Speech::Dos {
            tree.link("/srv/link", "/srv/a folder");
            tree.link("/srv/nowhere", "/gone");
        }
        let (_server, talk) = inside(rules);
        let items = block_on(talk.files().list(&path("/srv"))).unwrap();
        let seen = |name: &str| {
            let item = items.iter().find(|item| item.name == name.as_bytes());
            item.unwrap_or_else(|| panic!("{what:?}: no {name} in {items:#?}"))
        };
        assert_eq!(seen("a folder").kind, Kind::Folder, "{what:?}");
        let file = seen("b & c.txt");
        assert_eq!((file.kind, file.size), (Kind::File, 5), "{what:?}");
        assert!(file.modified.is_some(), "{what:?}");
        assert_eq!(seen("Отчёт").size, 1);
        if what.1 != Speech::Dos {
            let link = seen("link");
            assert_eq!((link.kind, link.leads_to_folder), (Kind::Link, true));
            assert!(!seen("nowhere").leads_to_folder);
        }
        let count = if what.1 == Speech::Dos { 3 } else { 5 };
        assert_eq!(items.len(), count, "{what:?}");
        assert_eq!(
            block_on(talk.files().list(&path("/srv/a folder"))),
            Ok(vec![])
        );
        let gone = block_on(talk.files().list(&path("/gone")));
        assert!(gone.is_err(), "{what:?}: {gone:?}");
    }
}

#[test]
fn every_byte_arrives_in_every_way() {
    for rules in every_way() {
        let (tree, what) = (rules.tree.clone(), (rules.safety, rules.speech));
        let (_server, talk) = inside(rules);
        for size in [0, 1, 3_000_000] {
            let bytes = content(size);
            talk.write("one", &bytes);
            let to = format!("/home/me/{size}");
            assert_eq!(
                talk.up("one", &to, Clash::Ask),
                Ok(Outcome::Done),
                "{what:?}"
            );
            assert!(tree.read(&to) == Some(bytes.clone()), "{what:?} {size} up");
            assert_eq!(talk.down(&to, Clash::Ask), Ok(Outcome::Done), "{what:?}");
            let back = fs::read(talk.here.path().join(size.to_string())).unwrap();
            assert!(back == bytes, "{what:?} {size} down");
        }
        assert_eq!(tree.paths("/home/me").len(), 3, "{what:?}");
        assert_eq!(talk.here(), ["0", "1", "3000000", "one"]);
    }
}

#[test]
fn a_file_is_replaced_only_when_asked() {
    for rules in every_way() {
        let (tree, what) = (rules.tree.clone(), (rules.safety, rules.speech));
        tree.file("/home/me/a", "old one");
        let (_server, talk) = inside(rules);
        talk.write("a", "new");
        let asked = talk.up("a", "/home/me/a", Clash::Ask);
        let Ok(Outcome::Clashes(clashing)) = asked else {
            panic!("{what:?}: {asked:?}")
        };
        assert_eq!((clashing.old.size, clashing.new.size), (7, 3), "{what:?}");
        assert_eq!(tree.read("/home/me/a"), Some(b"old one".to_vec()));
        let done = talk.up("a", "/home/me/a", Clash::Replace);
        assert_eq!(done, Ok(Outcome::Done), "{what:?}");
        assert_eq!(tree.read("/home/me/a"), Some(b"new".to_vec()));
        assert_eq!(tree.paths("/home/me"), ["/home/me/a"], "{what:?}");
    }
}

#[test]
fn files_are_made_renamed_and_removed() {
    for rules in every_way() {
        let (tree, what) = (rules.tree.clone(), (rules.safety, rules.speech));
        let (_server, talk) = inside(rules);
        let files = talk.files();
        let (a, b, c) = (path("/home/me/a"), path("/home/me/b"), path("/home/me/a/c"));
        assert_eq!(block_on(files.make_folder(&a)), Ok(()), "{what:?}");
        let twice = block_on(files.make_folder(&a));
        assert_eq!(twice, Err(FileError::Exists), "{what:?}");
        assert_eq!(block_on(files.make_file(&c)), Ok(()), "{what:?}");
        assert_eq!(tree.read("/home/me/a/c"), Some(vec![]));
        assert_eq!(block_on(files.rename(&a, &b)), Ok(()), "{what:?}");
        tree.file("/home/me/a", "x");
        let taken = block_on(files.rename(&a, &b));
        assert_eq!(taken, Err(FileError::Exists), "{what:?}");
        assert_eq!(block_on(files.set_mode(&a, 0o600)), Ok(()), "{what:?}");
        assert_eq!(tree.mode("/home/me/a"), 0o600);
        assert_eq!(block_on(files.delete(vec![a, b])), Ok(()), "{what:?}");
        assert_eq!(tree.paths("/home/me"), [""; 0], "{what:?}");
    }
}

/// A server that shows a link as the folder behind it must not make us empty that folder.
#[test]
fn what_a_link_leads_to_stays() {
    for speech in [Speech::Facts, Speech::Unix] {
        let tree = Tree::default();
        tree.file("/data/precious", "1");
        tree.file("/home/me/old/file", "1");
        tree.link("/home/me/old/link", "/data");
        tree.link("/home/me/link", "/data");
        let (_server, talk) = inside(Rules {
            tree: tree.clone(),
            speech,
            hides_links: true,
            ..Rules::default()
        });
        let both = vec![path("/home/me/old"), path("/home/me/link")];
        assert_eq!(block_on(talk.files().delete(both)), Ok(()));
        assert!(tree.has("/data/precious"), "{speech:?}");
        assert_eq!(tree.paths("/home/me"), [""; 0], "{speech:?}");
    }
}

#[test]
fn a_circle_of_links_ends() {
    let tree = Tree::default();
    tree.file("/home/me/a/file", "1");
    tree.link("/home/me/a/again", "/home/me/a");
    let (_server, talk) = inside(Rules {
        tree,
        hides_links: true,
        ..Rules::default()
    });
    let from = vec![path("/home/me/a")];
    talk.session
        .transfers()
        .download(from, talk.here.path(), None);
    talk.queue("the end", |queue| {
        !queue.is_empty() && queue.iter().all(|one| one.state.is_over())
    });
}

#[test]
fn an_early_end_is_never_a_whole_file() {
    for how in [End::Told, End::Untold, End::All] {
        for safety in [Safety::None, Safety::Explicit] {
            let tree = Tree::default();
            tree.file("/home/me/a", content(1_000_000));
            tree.file("/home/me/b", "old");
            let (server, talk) = inside(Rules {
                tree: tree.clone(),
                safety,
                ..Rules::default()
            });
            talk.write("a", "old");
            talk.write("b", content(1_000_000));
            server.change(|rules| rules.ends = Some((300_000, how)));
            let down = talk.down("/home/me/a", Clash::Replace);
            assert!(down.is_err(), "{how:?} {safety:?}: {down:?}");
            assert_eq!(fs::read(talk.here.path().join("a")).unwrap(), b"old");
            let up = talk.up("b", "/home/me/b", Clash::Replace);
            assert!(up.is_err(), "{how:?} {safety:?}: {up:?}");
            assert_eq!(tree.read("/home/me/b"), Some(b"old".to_vec()), "{how:?}");
        }
    }
}

#[test]
fn a_server_with_one_connection_is_enough() {
    let tree = Tree::default();
    for name in ["x", "y", "z"] {
        tree.file(format!("/srv/{name}"), content(300_000));
    }
    let (server, talk) = inside(Rules {
        tree: tree.clone(),
        most: 1,
        ..Rules::default()
    });
    for name in ["a", "b", "c"] {
        talk.write(name, content(300_000));
    }
    let transfers = talk.session.transfers();
    let from = ["a", "b", "c"].map(|name| talk.here.path().join(name));
    transfers.upload(from.to_vec(), &path("/home/me"), None);
    transfers.download(vec![path("/srv")], talk.here.path(), None);
    assert!(block_on(talk.files().list(&path("/srv"))).is_ok());
    talk.done();
    assert_eq!(tree.paths("/home/me").len(), 3);
    assert!(talk.here().contains(&"srv".to_owned()));
    assert_eq!(server.most(), 1);
}

#[test]
fn looking_around_does_not_wait_for_a_file() {
    let tree = Tree::default();
    tree.file("/srv/big", content(20_000_000));
    let (server, talk) = inside(Rules {
        tree,
        pause: ms(10),
        ..Rules::default()
    });
    let from = vec![path("/srv/big")];
    talk.session
        .transfers()
        .download(from, talk.here.path(), None);
    talk.queue(
        "a start",
        |queue| matches!(queue, [one] if matches!(one.state, State::Runs { done: 1.., .. })),
    );
    assert!(block_on(talk.files().list(&path("/srv"))).is_ok());
    let changes = talk.session.transfers().changes();
    let last = changes.recv_blocking().unwrap();
    assert!(!last[0].state.is_over(), "{last:#?}");
    assert!(server.most() >= 2);
}

#[test]
fn a_file_goes_on_after_a_loss() {
    let tree = Tree::default();
    tree.file("/srv/big", content(8_000_000));
    let (server, talk) = inside(Rules {
        tree: tree.clone(),
        pause: ms(5),
        ..Rules::default()
    });
    let from = vec![path("/srv/big")];
    talk.session
        .transfers()
        .download(from, talk.here.path(), None);
    talk.queue(
        "a start",
        |queue| matches!(queue, [one] if matches!(one.state, State::Runs { done: 1.., .. })),
    );
    server.cut();
    talk.done();
    let back = fs::read(talk.here.path().join("big")).unwrap();
    assert!(back == content(8_000_000));
    assert_eq!(talk.here(), ["big"]);
}

#[test]
fn files_come_only_from_the_same_server() {
    // The address that it tells leads elsewhere, and nobody goes there.
    let (_server, talk) = inside(Rules {
        knows_epsv: false,
        place: "10,255,255,1",
        ..Rules::default()
    });
    assert!(block_on(talk.files().list(&path("/"))).is_ok());
    let (server, talk) = inside(Rules::default());
    server.change(|rules| rules.other_for_files = true);
    let seen = block_on(talk.files().list(&path("/")));
    assert!(seen.is_err(), "{seen:?}");
}

#[test]
fn a_name_is_never_a_second_command() {
    let (server, talk) = inside(Rules::default());
    let bad = path("/home/me/a\r\nDELE /home/me/b");
    let made = block_on(talk.files().make_folder(&bad));
    assert!(matches!(made, Err(FileError::Refused(_))), "{made:?}");
    assert_eq!(server.has_heard("DELE"), 0);
    // It is no reason to begin anew.
    assert_eq!(server.has_heard("PASS"), 1);
}

#[test]
fn whoever_cancels_leaves_nothing() {
    let tree = Tree::default();
    let (_server, talk) = inside(Rules {
        tree: tree.clone(),
        pause: ms(20),
        ..Rules::default()
    });
    let from = vec![talk.write("a", content(20_000_000))];
    let transfers = talk.session.transfers();
    transfers.upload(from, &path("/home/me"), None);
    let queue = talk.queue(
        "a start",
        |queue| matches!(queue, [one] if matches!(one.state, State::Runs { done: 1.., .. })),
    );
    transfers.cancel(queue[0].id);
    let start = Instant::now();
    while !tree.paths("/home/me").is_empty() {
        assert!(start.elapsed() < PATIENCE, "{:?}", tree.paths("/home/me"));
        std::thread::sleep(ms(10));
    }
}

/// Knows its certificate and has something saved for it.
fn keeps(server: &FtpServer, text: &str) -> Client {
    let client = Client::of(server, Encryption::Possible);
    client.connect().enter();
    let entry = Entry::password(&client.address);
    client
        .settings
        .vault
        .put(&entry, &text.to_owned().into())
        .unwrap();
    client
}

#[test]
fn a_saved_password_signs_in_and_a_wrong_one_is_asked_for() {
    let server = FtpServer::start(Rules::default());
    keeps(&server, "right").connect().works();
    let mut talk = keeps(&server, "old").connect();
    assert!(matches!(
        talk.question(),
        Question::Password { was_kept: true, .. }
    ));
    talk.says("right");
    talk.works();
}

#[test]
fn a_credential_signs_in_unless_it_has_a_key() {
    let server = FtpServer::start(Rules::default());
    let mut client = keeps(&server, "nothing");
    client.address.user = None;
    let vault = client.settings.vault.clone();
    let mut with = |with, text: &str| {
        let one = Credential::new("Work".to_owned(), "me".to_owned(), with);
        vault
            .change(|rules| rules.put_credential(one.clone()))
            .unwrap();
        vault
            .put(&Entry::Credential(one.id), &text.to_owned().into())
            .unwrap();
        client.settings.credential = Some(one.id);
        client.connect()
    };
    with(With::Password, "right").works();
    let before = server.has_heard("PASS");
    let reason = with(With::Key("key".into()), "right").refused();
    assert!(reason.contains("no password"), "{reason}");
    // The passphrase of a key is nobody's business.
    assert_eq!(server.has_heard("PASS"), before);
}

/// Deleting such a link is not allowed, and what it leads to is not ours to empty.
#[test]
fn a_link_that_cannot_be_deleted_keeps_what_it_leads_to() {
    for speech in [Speech::Facts, Speech::Unix] {
        for hides_links in [false, true] {
            let tree = Tree::default();
            tree.file("/data/precious", "1");
            tree.link("/home/me/link", "/data");
            tree.link("/home/me/old/link", "/data");
            let (server, talk) = inside(Rules {
                tree: tree.clone(),
                speech,
                hides_links,
                guards: "/home/me/link",
                ..Rules::default()
            });
            let delete = |what: &str| block_on(talk.files().delete(vec![path(what)]));
            assert!(delete("/home/me/link").is_err());
            server.change(|rules| rules.guards = "/home/me/old/link");
            assert!(delete("/home/me/old").is_err());
            assert!(tree.has("/data/precious"), "{speech:?} {hides_links}");
            assert!(tree.is_link("/home/me/link"));
            // Folders are still emptied.
            tree.file("/home/me/real/inside/file", "1");
            assert_eq!(delete("/home/me/real"), Ok(()), "{speech:?}");
            assert!(!tree.has("/home/me/real"));
        }
    }
}

#[test]
fn an_answer_to_a_failed_file_is_not_taken_for_another() {
    let tree = Tree::default();
    let (server, talk) = inside(Rules {
        tree: tree.clone(),
        ..Rules::default()
    });
    server.change(|rules| rules.other_for_files = true);
    let files = talk.files();
    assert!(block_on(files.list(&path("/"))).is_err());
    let new = path("/home/me/new");
    assert_eq!(block_on(files.make_folder(&new)), Ok(()));
    assert_eq!(block_on(files.make_folder(&new)), Err(FileError::Exists));
    server.change(|rules| rules.other_for_files = false);
    assert_eq!(block_on(files.list(&path("/home/me"))).unwrap().len(), 1);
}

#[test]
fn a_replaced_file_keeps_its_rights_and_a_link_its_place() {
    for speech in [Speech::Facts, Speech::Unix] {
        let tree = Tree::default();
        tree.file("/home/me/run.cgi", "old");
        tree.set_mode("/home/me/run.cgi", 0o755);
        tree.file("/home/me/shared/config", "old");
        tree.set_mode("/home/me/shared/config", 0o600);
        tree.folder("/home/me/site");
        tree.link("/home/me/site/config", "../shared/config");
        let (_server, talk) = inside(Rules {
            tree: tree.clone(),
            speech,
            ..Rules::default()
        });
        talk.write("a", "new");
        for to in ["/home/me/run.cgi", "/home/me/site/config"] {
            let done = talk.up("a", to, Clash::Replace);
            assert_eq!(done, Ok(Outcome::Done), "{speech:?} {to}");
        }
        assert_eq!(tree.mode("/home/me/run.cgi"), 0o755, "{speech:?}");
        assert!(tree.is_link("/home/me/site/config"), "{speech:?}");
        let shared = "/home/me/shared/config";
        assert_eq!(tree.read(shared), Some(b"new".to_vec()), "{speech:?}");
        assert_eq!(tree.mode(shared), 0o600, "{speech:?}");
    }
}

#[test]
fn a_file_goes_on_after_silence() {
    let tree = Tree::default();
    tree.file("/srv/big", content(3_000_000));
    let server = FtpServer::start(Rules {
        tree,
        ..Rules::default()
    });
    let mut client = keeps(&server, "right");
    client.settings.times.files = ms(400);
    let mut talk = client.connect();
    talk.works();
    server.change(|rules| rules.ends = Some((1_000_000, End::Silent)));
    let from = vec![path("/srv/big")];
    talk.session
        .transfers()
        .download(from, talk.here.path(), None);
    talk.queue(
        "a start",
        |queue| matches!(queue, [one] if matches!(one.state, State::Runs { done: 1.., .. })),
    );
    server.change(|rules| rules.ends = None);
    talk.done();
    let back = fs::read(talk.here.path().join("big")).unwrap();
    assert!(back == content(3_000_000));
}

#[test]
fn a_full_server_is_tried_again_after_a_loss() {
    let server = FtpServer::start(Rules::default());
    let client = keeps(&server, "right");
    let mut talk = client.connect();
    talk.works();
    let before = server.has_heard("PASS");
    server.change(|rules| rules.full = Some("530 Sorry, too many users"));
    server.go_down(true);
    talk.until("a loss", |status| matches!(status, Status::Lost { .. }));
    server.go_down(false);
    let start = Instant::now();
    while server.has_heard("PASS") == before {
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(ms(5));
    }
    server.change(|rules| rules.full = None);
    talk.works();
}

#[test]
fn a_server_that_ends_the_talk_does_not_hear_the_password_twice() {
    let server = FtpServer::start(Rules {
        full: Some("421 Too many wrong passwords, goodbye"),
        ..Rules::default()
    });
    let mut talk = Client::of(&server, Encryption::Possible).connect();
    talk.certificate();
    talk.session.answer(Answer::Trust);
    talk.question();
    talk.says("wrong");
    let reason = talk.refused();
    assert!(reason.contains("goodbye"), "{reason}");
    assert_eq!(server.has_heard("PASS"), 1);
}

#[test]
fn somebody_called_ftp_is_no_guest() {
    let server = FtpServer::start(Rules::default());
    let mut client = Client::of(&server, Encryption::Possible);
    client.address.user = Some("ftp".to_owned());
    let mut talk = client.connect();
    talk.certificate();
    talk.session.answer(Answer::Trust);
    talk.question();
    talk.says("right");
    talk.works();
    assert_eq!(server.has_heard("PASS"), 1);
}

#[test]
fn a_certificate_that_was_good_before_is_told_apart() {
    let server = FtpServer::start(Rules::default());
    let client = Client::of(&server, Encryption::Possible);
    client.connect().enter();
    // As if nobody had needed to allow it.
    let list = client._folder.path().join("certificates.json");
    let text = fs::read_to_string(&list).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let servers = value["servers"].as_object_mut().unwrap();
    for (_, agreed) in servers {
        agreed.as_object_mut().unwrap().remove("fingerprint");
    }
    fs::write(&list, value.to_string()).unwrap();
    let mut talk = client.connect();
    let question = talk.question();
    let is_grave = matches!(question, Question::ChangedCertificate { before: None, .. });
    assert!(is_grave, "{question:#?}");
}

#[test]
fn a_greeting_has_to_come_to_an_end() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            while stream.write_all(b"120 Ready in a minute\r\n").is_ok() {
                std::thread::sleep(ms(20));
            }
        }
    });
    let server = FtpServer::start(Rules::default());
    let mut client = Client::of(&server, Encryption::Possible);
    client.address.port = port;
    client.settings.times.connect = ms(300);
    let reason = client.connect().refused();
    assert!(reason.contains("did not answer in time"), "{reason}");
}

#[test]
fn an_empty_answer_is_looked_at_twice() {
    let tree = Tree::default();
    tree.file("/home/me/a", "1");
    let (_server, talk) = inside(Rules {
        tree,
        speech: Speech::Unix,
        knows_no_dash: true,
        ..Rules::default()
    });
    let items = block_on(talk.files().list(&path("/home/me"))).unwrap();
    assert_eq!(items.len(), 1);
}

#[test]
fn what_cannot_be_read_is_not_kept_quiet() {
    let tree = Tree::default();
    tree.file("/home/me/site/a", "1");
    let (_server, talk) = inside(Rules {
        tree,
        speech: Speech::Unix,
        murmurs: "?? something / odd\r\n",
        ..Rules::default()
    });
    let files = talk.files();
    let items = block_on(files.list(&path("/home/me/site"))).unwrap();
    let odd = items.iter().find(|item| item.kind == Kind::Other).unwrap();
    assert_eq!(odd.name, b"?? something ? odd");
    assert_eq!(items.len(), 2);
    // And it is in nobody's way.
    block_on(files.delete(vec![path("/home/me/site")])).unwrap();
}

#[test]
fn a_name_that_is_not_let_in_is_no_wrong_password() {
    let server = FtpServer::start(Rules {
        safety: Safety::None,
        not_you: Some("530 Non-anonymous sessions must use encryption."),
        ..Rules::default()
    });
    let mut talk = Client::of(&server, Encryption::None).connect();
    talk.password();
    let reason = talk.refused();
    assert!(reason.contains("must use encryption"), "{reason}");
}

#[test]
fn a_password_that_is_wrong_now_is_sent_once() {
    let tree = Tree::default();
    tree.file("/srv/big", content(20_000_000));
    let server = FtpServer::start(Rules {
        tree,
        pause: ms(10),
        ..Rules::default()
    });
    let client = keeps(&server, "right");
    let mut talk = client.connect();
    talk.works();
    let files = talk.files();
    server.change(|rules| rules.password = "new");
    let before = server.has_heard("PASS");
    let from = vec![path("/srv/big")];
    talk.session
        .transfers()
        .download(from, talk.here.path(), None);
    talk.queue(
        "a start",
        |queue| matches!(queue, [one] if matches!(one.state, State::Runs { done: 1.., .. })),
    );
    for _ in 0..3 {
        assert!(block_on(files.list(&path("/srv"))).is_err());
    }
    assert_eq!(server.has_heard("PASS"), before + 1);
    // What runs goes on.
    let changes = talk.session.transfers().changes();
    assert!(!changes.recv_blocking().unwrap()[0].state.is_over());
}

#[test]
fn links_are_followed_when_the_server_tells_of_them() {
    let tree = Tree::default();
    tree.file("/srv/file", "old");
    tree.file("/srv/folder/inside", "1");
    tree.link("/home/me/file", "/srv/file");
    tree.link("/home/me/folder", "/srv/folder");
    tree.link("/home/me/nowhere", "/srv/nothing");
    let (_server, talk) = inside(Rules {
        tree: tree.clone(),
        tells_links: true,
        ..Rules::default()
    });
    let files = talk.files();
    let items = block_on(files.list(&path("/home/me"))).unwrap();
    let leads: Vec<_> = items.iter().filter(|item| item.leads_to_folder).collect();
    assert_eq!(leads.len(), 1, "{items:#?}");
    assert_eq!(talk.down("/home/me/file", Clash::Ask), Ok(Outcome::Done));
    talk.write("file", "new");
    let done = talk.up("file", "/home/me/file", Clash::Replace);
    assert_eq!(done, Ok(Outcome::Done));
    assert_eq!(tree.read("/srv/file"), Some(b"new".to_vec()));
    // One that leads nowhere has its name still.
    let taken = block_on(files.make_folder(&path("/home/me/nowhere")));
    assert_eq!(taken, Err(FileError::Exists));
    let taken = block_on(files.rename(&path("/srv/file"), &path("/home/me/nowhere")));
    assert_eq!(taken, Err(FileError::Exists));
}

#[test]
fn a_server_without_sizes_takes_and_gives_files() {
    let tree = Tree::default();
    tree.file("/srv/a", "1");
    let (_server, talk) = inside(Rules {
        tree: tree.clone(),
        knows_sizes: false,
        ..Rules::default()
    });
    talk.write("b", "2");
    assert_eq!(talk.down("/srv/a", Clash::Ask), Ok(Outcome::Done));
    let done = talk.up("b", "/home/me/b", Clash::Ask);
    assert_eq!(done, Ok(Outcome::Done));
    assert_eq!(tree.read("/home/me/b"), Some(b"2".to_vec()));
}

#[test]
fn a_server_that_cannot_tell_now_does_not_say_that_nothing_is_there() {
    let tree = Tree::default();
    tree.file("/home/me/a", "1");
    tree.file("/home/me/b", "2");
    for speech in [Speech::Facts, Speech::Unix] {
        let (server, talk) = inside(Rules {
            tree: tree.clone(),
            speech,
            ..Rules::default()
        });
        server.change(|rules| rules.is_moody = true);
        let renamed = block_on(
            talk.files()
                .rename(&path("/home/me/a"), &path("/home/me/b")),
        );
        assert!(renamed.is_err(), "{speech:?}");
        assert_eq!(tree.read("/home/me/b"), Some(b"2".to_vec()), "{speech:?}");
    }
}

/// How often the old password comes while the server is there but does not let anybody in.
fn hears_the_old_one(change: impl FnOnce(&mut Rules)) {
    let server = FtpServer::start(Rules::default());
    let client = keeps(&server, "right");
    let mut talk = client.connect();
    talk.works();
    let before = server.has_heard("PASS");
    server.change(change);
    server.go_down(true);
    talk.until("a loss", |status| matches!(status, Status::Lost { .. }));
    server.go_down(false);
    talk.question();
    let sent = server.has_heard("PASS") - before;
    assert!((1..=2).contains(&sent), "{sent} times");
}

#[test]
fn a_server_that_hangs_up_on_a_saved_password_does_not_hear_it_forever() {
    hears_the_old_one(|rules| rules.hangs_up_on_passwords = true);
}

#[test]
fn a_goodbye_because_of_the_password_counts_as_a_no() {
    hears_the_old_one(|rules| rules.full = Some("421 Login incorrect, goodbye"));
}
