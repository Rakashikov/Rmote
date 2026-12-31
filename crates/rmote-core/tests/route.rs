//! Servers behind other servers and behind proxies.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod server;

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use async_channel::{Receiver, TryRecvError};
use futures_lite::future::block_on;
use rmote_core::{
    Address, Agent, Answer, Certificates, Encryption, Entry, FtpSettings, Hop, KnownHosts, Offer,
    Proxy, ProxyKind, Question, RemotePath, Route, Said, Session, Settings, Start, Status, Times,
    Vault, Way,
};
use server::{
    Rules, Server,
    ftp::{self, FtpServer},
    sftp::Tree,
};

const PATIENCE: Duration = Duration::from_secs(15);

fn ms(times: u64) -> Duration {
    Duration::from_millis(times)
}

/// Whoever goes on from another server uses names that only that one knows.
fn at(name: &str, server: &Server) -> Address {
    format!("me@{name}:{}", server.port).parse().unwrap()
}

fn hop(name: &str, server: &Server) -> Hop {
    Hop {
        name: name.to_owned(),
        address: at("127.0.0.1", server),
        way: Way::Password,
        credential: None,
    }
}

struct Client {
    settings: Settings,
    folder: Arc<tempfile::TempDir>,
}

struct Talk {
    session: Session,
    status: Receiver<Status>,
    seen: Vec<Status>,
    /// The files of the client live as long as somebody talks.
    _folder: Arc<tempfile::TempDir>,
}

impl Client {
    fn new() -> Self {
        let folder = Arc::new(tempfile::tempdir().unwrap());
        Self {
            settings: Settings {
                known_hosts: KnownHosts::new(folder.path().join("known_hosts")),
                keys: Vec::new(),
                agent: Agent::None,
                times: Times {
                    connect: Duration::from_secs(5),
                    alive: ms(100),
                    files: Duration::from_secs(30),
                    again: vec![ms(100), ms(200), ms(400)],
                },
                vault: Vault::in_memory(),
                way: Way::Password,
                credential: None,
                route: Route::default(),
                compression: false,
                ftp: None,
            },
            folder,
        }
    }

    fn meets(&self, name: &str, server: &Server) {
        let known = &self.settings.known_hosts;
        known.remember(name, server.port, &server.key()).unwrap();
    }

    fn keeps(&self, address: &Address, secret: &str) {
        let vault = &self.settings.vault;
        let secret = secret.to_owned().into();
        vault.put(&Entry::password(address), &secret).unwrap();
    }

    /// Through one server, without a question.
    fn through(near: &Server, far: &Server) -> Self {
        let mut client = Self::new();
        client.meets("127.0.0.1", near);
        client.meets("far", far);
        client.keeps(&at("127.0.0.1", near), "right");
        client.keeps(&at("far", far), "right");
        client.settings.route.hops = vec![hop("near", near)];
        client
    }

    fn connect(&self, address: Address) -> Talk {
        let (session, status) = Session::connect(address, self.settings.clone());
        Talk {
            session,
            status,
            seen: Vec::new(),
            _folder: self.folder.clone(),
        }
    }
}

impl Talk {
    fn next(&mut self) -> Status {
        let start = Instant::now();
        loop {
            match self.status.try_recv() {
                Ok(status) => {
                    self.seen.push(status.clone());
                    return status;
                }
                Err(TryRecvError::Empty) if start.elapsed() < PATIENCE => {
                    std::thread::sleep(ms(2));
                }
                Err(_) => panic!("nothing more after {:#?}", self.seen),
            }
        }
    }

    /// The first one that is neither on the way nor just another sign of life.
    fn comes_to(&mut self) -> Status {
        loop {
            let status = self.next();
            if !matches!(status, Status::Connecting | Status::SigningIn) {
                return status;
            }
        }
    }

    fn works(&mut self) {
        let status = self.comes_to();
        assert!(matches!(status, Status::Works { .. }), "{:#?}", self.seen);
    }

    fn asks(&mut self) -> (Question, Option<String>) {
        match self.comes_to() {
            Status::Asks { question, by } => (question, by),
            _ => panic!("no question: {:#?}", self.seen),
        }
    }

    fn refused(&mut self) -> String {
        match self.comes_to() {
            Status::Refused { reason } => reason,
            _ => panic!("no refusal: {:#?}", self.seen),
        }
    }

    fn lost(&mut self) -> String {
        loop {
            if let Status::Lost { reason, .. } = self.next() {
                return reason;
            }
        }
    }

    fn says(&self, text: &str) {
        self.session.answer(Answer::Secret(text.to_owned().into()));
    }

    fn echoes(&self) {
        let (shell, said) = block_on(self.session.shell(Start::new(80, 24))).unwrap();
        shell.write(b"echo here\r".to_vec()).unwrap();
        let mut all = String::new();
        while !all.contains("\r\nhere\r\n") {
            match block_on(said.recv()).unwrap() {
                Said::Bytes(bytes) => all.push_str(&String::from_utf8_lossy(&bytes)),
                other => panic!("{other:?} after {all}"),
            }
        }
    }
}

fn wants_password(user: &str, is_again: bool) -> Question {
    Question::Password {
        user: user.to_owned(),
        is_again,
        was_kept: false,
        is_free: false,
        said: None,
    }
}

// Servers in between.

#[test]
fn each_server_is_known_by_its_own_name_and_password() {
    let near = Server::start(Rules::default());
    let far = Server::start(Rules {
        password: Some("other".to_owned()),
        ..Rules::default()
    });
    let mut client = Client::new();
    client.settings.route.hops = vec![hop("near", &near)];
    let mut talk = client.connect(at("far", &far));
    let offers: Receiver<Offer> = talk.session.offers();
    let by_near = Some("near".to_owned());
    let (question, by) = talk.asks();
    assert!(
        matches!(question, Question::NewKey { fingerprint, .. } if fingerprint == near.fingerprint())
    );
    assert_eq!(by, by_near);
    talk.session.answer(Answer::Trust);
    assert_eq!(talk.asks(), (wants_password("me", false), by_near));
    talk.says("right");
    let (question, by) = talk.asks();
    assert!(
        matches!(question, Question::NewKey { fingerprint, .. } if fingerprint == far.fingerprint())
    );
    assert_eq!(by, None);
    talk.session.answer(Answer::Trust);
    // The one in between is there still, and is not asked again.
    assert_eq!(talk.asks(), (wants_password("me", false), None));
    talk.says("other");
    talk.works();
    talk.echoes();
    assert_eq!((near.sign_ins(), far.sign_ins()), (1, 1));
    assert_eq!(near.ways(), vec![format!("far:{}", far.port); 2]);
    let known = &client.settings.known_hosts;
    let is_known = |name, server: &Server| known.check(name, server.port, &server.key()).unwrap();
    assert_eq!(is_known("far", &far), rmote_core::Known::Yes);
    assert_eq!(is_known("127.0.0.1", &near), rmote_core::Known::Yes);
    let offered = [
        offers.try_recv().unwrap().entry,
        offers.try_recv().unwrap().entry,
    ];
    let wanted = [at("127.0.0.1", &near), at("far", &far)].map(|one| Entry::password(&one));
    assert_eq!(offered, wanted);
}

#[test]
fn the_files_go_the_same_way() {
    let near = Server::start(Rules::default());
    let tree = Tree::default();
    tree.file("/a.txt", "text");
    let far = Server::start(Rules {
        files: Some(tree),
        ..Rules::default()
    });
    let client = Client::through(&near, &far);
    let mut talk = client.connect(at("far", &far));
    talk.works();
    let files = block_on(talk.session.files()).unwrap();
    let inside = block_on(files.list(&RemotePath::new("/"))).unwrap();
    assert!(inside.iter().any(|item| item.name == b"a.txt"));
}

#[test]
fn the_one_that_is_gone_is_named_and_both_come_back() {
    let near = Server::start(Rules::default());
    let far = Server::start(Rules::default());
    let mut talk = Client::through(&near, &far).connect(at("far", &far));
    talk.works();
    near.hang_up();
    assert_eq!(talk.lost(), "127.0.0.1 closed the connection");
    talk.works();
    talk.echoes();
    assert_eq!((near.sign_ins(), far.sign_ins()), (2, 2));
    // Without the last one the one in between has done nothing wrong.
    far.hang_up();
    assert_eq!(talk.lost(), "far closed the connection");
    talk.works();
    assert_eq!((near.sign_ins(), far.sign_ins()), (2, 3));
}

#[test]
fn it_goes_through_two_of_them() {
    let [near, middle, far] = [(); 3].map(|()| Server::start(Rules::default()));
    let mut client = Client::through(&near, &far);
    client.meets("middle", &middle);
    client.keeps(&at("middle", &middle), "right");
    client.settings.route.hops.push(Hop {
        address: at("middle", &middle),
        ..hop("middle", &middle)
    });
    let mut talk = client.connect(at("far", &far));
    talk.works();
    talk.echoes();
    assert_eq!(near.ways(), [format!("middle:{}", middle.port)]);
    assert_eq!(middle.ways(), [format!("far:{}", far.port)]);
}

#[test]
fn a_server_that_leads_nowhere_says_so() {
    let near = Server::start(Rules {
        leads_on: false,
        ..Rules::default()
    });
    let far = Server::start(Rules::default());
    let mut talk = Client::through(&near, &far).connect(at("far", &far));
    assert_eq!(talk.refused(), "near does not reach far");
    assert_eq!(far.connections(), 0);
}

#[test]
fn no_way_is_not_tried() {
    let far = Server::start(Rules::default());
    let mut client = Client::new();
    client.settings.route.problem = Some("This way leads back to web-01".to_owned());
    let mut talk = client.connect(at("127.0.0.1", &far));
    assert_eq!(talk.refused(), "This way leads back to web-01");
    assert_eq!(far.connections(), 0);
}

#[test]
fn another_way_counts_from_the_next_time() {
    let near = Server::start(Rules::default());
    let far = Server::start(Rules::default());
    let client = Client::through(&near, &far);
    client.meets("127.0.0.1", &far);
    let mut settings = client.settings.clone();
    settings.route.hops.clear();
    let address = at("127.0.0.1", &far);
    client.keeps(&address, "right");
    let (session, status) = Session::connect(address, settings);
    let mut talk = Talk {
        session,
        status,
        seen: Vec::new(),
        _folder: client.folder.clone(),
    };
    talk.works();
    assert_eq!(near.sign_ins(), 0);
    talk.session.settle(client.settings.clone());
    far.hang_up();
    talk.lost();
    talk.works();
    assert_eq!(near.sign_ins(), 1);
}

// Proxies.

struct Middleman {
    port: u16,
    heard: Arc<Mutex<Vec<String>>>,
    is_gone: Arc<AtomicBool>,
}

#[derive(Clone)]
enum Manner {
    Open,
    /// With this name and password.
    Guarded(&'static str, &'static str),
    /// The same, but the server is not there.
    Stuck(&'static str, &'static str),
    /// Only this answer, and nothing else.
    Says(&'static [u8]),
    /// Without an end.
    Talks,
}

fn line(stream: &mut TcpStream) -> String {
    let mut all = Vec::new();
    while !all.ends_with(b"\r\n\r\n") {
        let mut one = [0];
        stream.read_exact(&mut one).unwrap();
        all.push(one[0]);
    }
    String::from_utf8(all).unwrap()
}

fn some(stream: &mut TcpStream, count: usize) -> Vec<u8> {
    let mut bytes = vec![0; count];
    stream.read_exact(&mut bytes).unwrap();
    bytes
}

fn counted(stream: &mut TcpStream) -> String {
    let count = some(stream, 1)[0].into();
    String::from_utf8(some(stream, count)).unwrap()
}

/// `None` when it does not let the guest through.
fn socks(stream: &mut TcpStream, manner: &Manner) -> Option<(String, u16)> {
    let count = some(stream, 2)[1].into();
    let ways = some(stream, count);
    if let Manner::Guarded(user, password) | Manner::Stuck(user, password) = manner {
        if !ways.contains(&2) {
            stream.write_all(&[5, 0xff]).unwrap();
            return None;
        }
        stream.write_all(&[5, 2]).unwrap();
        some(stream, 1);
        let is_right = (counted(stream), counted(stream)) == ((*user).into(), (*password).into());
        stream.write_all(&[1, u8::from(!is_right)]).unwrap();
        if !is_right {
            return None;
        }
    } else {
        stream.write_all(&[5, 0]).unwrap();
    }
    let host = match some(stream, 4)[3] {
        3 => counted(stream),
        kind => format!("number of kind {kind}: {:?}", some(stream, 4)),
    };
    let port = some(stream, 2);
    if let Manner::Stuck(..) = manner {
        stream.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        return None;
    }
    if let Manner::Says(answer) = manner {
        stream.write_all(answer).unwrap();
        return None;
    }
    stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
    Some((host, u16::from_be_bytes([port[0], port[1]])))
}

fn http(stream: &mut TcpStream, manner: &Manner) -> Option<(String, u16)> {
    let wanted = line(stream);
    let place = wanted.split(' ').nth(1).unwrap().to_owned();
    match manner {
        Manner::Guarded("me", "secret") | Manner::Stuck("me", "secret")
            if !wanted.contains("Basic bWU6c2VjcmV0\r\n") =>
        {
            let _ = stream.write_all(b"HTTP/1.1 407 Who are you\r\n\r\n");
            return None;
        }
        Manner::Stuck(..) => {
            let _ = stream.write_all(b"HTTP/1.1 502 Nobody there\r\n\r\n");
            return None;
        }
        Manner::Says(answer) => {
            let _ = stream.write_all(answer);
            return None;
        }
        Manner::Talks => {
            while stream.write_all(&[b'x'; 1024]).is_ok() {}
            return None;
        }
        _ => stream
            .write_all(b"HTTP/1.1 200 Go on\r\nVia: me\r\n\r\n")
            .unwrap(),
    }
    let (host, port) = place.rsplit_once(':').unwrap();
    Some((host.to_owned(), port.parse().unwrap()))
}

impl Middleman {
    fn start(kind: ProxyKind, manner: Manner) -> Self {
        Self::start_at(0, kind, manner)
    }

    fn start_at(port: u16, kind: ProxyKind, manner: Manner) -> Self {
        // The one before may need a moment to go.
        let start = Instant::now();
        let listener = loop {
            match TcpListener::bind(("127.0.0.1", port)) {
                Ok(listener) => break listener,
                Err(error) => assert!(start.elapsed() < PATIENCE, "{error}"),
            }
            std::thread::sleep(ms(5));
        };
        let port = listener.local_addr().unwrap().port();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let notes = heard.clone();
        let is_gone = Arc::new(AtomicBool::new(false));
        let gone = is_gone.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if gone.load(Ordering::SeqCst) {
                    return;
                }
                let (mut stream, manner, notes) = (stream.unwrap(), manner.clone(), notes.clone());
                std::thread::spawn(move || {
                    let passed = match kind {
                        ProxyKind::Socks5 => socks(&mut stream, &manner),
                        ProxyKind::Http => http(&mut stream, &manner),
                    };
                    let Some((host, port)) = passed else { return };
                    notes.lock().unwrap().push(host);
                    let there = TcpStream::connect(("127.0.0.1", port)).unwrap();
                    let (mut from, mut to) =
                        (stream.try_clone().unwrap(), there.try_clone().unwrap());
                    std::thread::spawn(move || std::io::copy(&mut from, &mut to));
                    let _ = std::io::copy(&mut { there }, &mut stream);
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                });
            }
        });
        Self {
            port,
            heard,
            is_gone,
        }
    }

    /// Nobody answers at its door any more.
    fn go(&self) {
        self.is_gone.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }

    fn as_proxy(&self, kind: ProxyKind, user: Option<&str>) -> Option<Proxy> {
        Some(Proxy {
            kind,
            address: Address {
                user: user.map(str::to_owned),
                host: "localhost".to_owned(),
                port: self.port,
            },
        })
    }
}

/// Knows the server and its password already.
fn behind(proxy: Option<Proxy>, far: &Server) -> Client {
    let mut client = Client::new();
    client.meets("far", far);
    client.keeps(&at("far", far), "right");
    client.settings.route.proxy = proxy;
    client
}

const KINDS: [ProxyKind; 2] = [ProxyKind::Socks5, ProxyKind::Http];

#[test]
fn files_of_ftp_go_through_a_proxy_too() {
    for kind in KINDS {
        let far = FtpServer::start(ftp::Rules {
            safety: ftp::Safety::None,
            ..ftp::Rules::default()
        });
        let man = Middleman::start(kind, Manner::Open);
        let mut client = Client::new();
        client.settings.route.proxy = man.as_proxy(kind, None);
        client.settings.ftp = Some(FtpSettings {
            encryption: Encryption::None,
            certificates: Certificates::new(client.folder.path().join("certificates.json")),
        });
        let address: Address = format!("me@far:{}", far.port).parse().unwrap();
        client.keeps(&address, "right");
        let mut talk = client.connect(address);
        talk.works();
        let files = block_on(talk.session.files()).unwrap();
        block_on(files.list(&RemotePath::new(b"/"))).unwrap();
        let heard = man.heard.lock().unwrap().clone();
        // The line for commands and that for the list.
        assert!(
            heard.len() >= 2 && heard.iter().all(|one| one == "far"),
            "{heard:?}"
        );
    }
}

#[test]
fn a_proxy_hears_the_name_of_the_server() {
    for kind in KINDS {
        let far = Server::start(Rules::default());
        let man = Middleman::start(kind, Manner::Open);
        let mut talk = behind(man.as_proxy(kind, None), &far).connect(at("far", &far));
        talk.works();
        talk.echoes();
        assert_eq!(*man.heard.lock().unwrap(), ["far"]);
    }
}

#[test]
fn a_proxy_may_want_a_password() {
    for kind in KINDS {
        let far = Server::start(Rules::default());
        let man = Middleman::start(kind, Manner::Guarded("me", "secret"));
        let proxy = man.as_proxy(kind, Some("me"));
        let client = behind(proxy.clone(), &far);
        let mut talk = client.connect(at("far", &far));
        let offers = talk.session.offers();
        let by = Some("localhost".to_owned());
        assert_eq!(talk.asks(), (wants_password("me", false), by.clone()));
        talk.says("wrong");
        assert_eq!(talk.asks(), (wants_password("me", true), by));
        talk.says("secret");
        talk.works();
        // It can be saved like every other one.
        let offer = offers.try_recv().unwrap();
        assert_eq!(offer.entry, Entry::password(&proxy.unwrap().address));
        offer.answer(rmote_core::Keep::Yes).unwrap();
        far.hang_up();
        talk.lost();
        talk.works();
        // Without a name it does not get far.
        let nobody = behind(man.as_proxy(kind, None), &far);
        let reason = nobody.connect(at("far", &far)).refused();
        assert_eq!(
            reason,
            "The proxy localhost wants a user name and a password"
        );
    }
}

/// It was right all the time: somebody else was not there.
#[test]
fn a_failure_behind_or_before_the_proxy_says_nothing_about_its_password() {
    for kind in KINDS {
        for is_gone in [false, true] {
            let far = Server::start(Rules::default());
            let man = Middleman::start(kind, Manner::Guarded("me", "secret"));
            let proxy = man.as_proxy(kind, Some("me"));
            let mut client = behind(proxy.clone(), &far);
            client.keeps(&proxy.unwrap().address, "secret");
            client.settings.times.connect = ms(300);
            let mut talk = client.connect(at("far", &far));
            talk.works();
            man.go();
            let other = Manner::Stuck("me", "secret");
            let between = (!is_gone).then(|| Middleman::start_at(man.port, kind, other));
            far.hang_up();
            for _ in 0..4 {
                talk.lost();
            }
            if let Some(between) = between {
                between.go();
            }
            let _man = Middleman::start_at(man.port, kind, Manner::Guarded("me", "secret"));
            talk.works();
            let is_question = |status: &Status| matches!(status, Status::Asks { .. });
            assert!(!talk.seen.iter().any(is_question), "{:#?}", talk.seen);
        }
    }
}

#[test]
fn a_proxy_says_why_not() {
    let far = Server::start(Rules::default());
    let cases = [
        (
            ProxyKind::Socks5,
            Manner::Says(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]),
            "the server does not accept",
        ),
        (
            ProxyKind::Http,
            Manner::Says(b"HTTP/1.1 403 Not\x1b[2J you\r\n\r\n"),
            "it says 403 Not[2J you",
        ),
        (
            ProxyKind::Http,
            Manner::Says(b"SSH-2.0-other\r\n\r\n"),
            "it does not speak HTTP",
        ),
        (ProxyKind::Http, Manner::Talks, "its answer has no end"),
    ];
    for (kind, manner, wanted) in cases {
        let man = Middleman::start(kind, manner);
        let client = behind(man.as_proxy(kind, None), &far);
        let reason = client.connect(at("far", &far)).refused();
        assert!(reason.contains(wanted), "{reason}");
        assert!(reason.starts_with("The proxy localhost"), "{reason}");
    }
    assert_eq!(far.connections(), 0);
}

#[test]
fn a_proxy_stands_before_the_server_in_between() {
    let near = Server::start(Rules::default());
    let far = Server::start(Rules::default());
    let man = Middleman::start(ProxyKind::Socks5, Manner::Open);
    let mut client = Client::through(&near, &far);
    client.settings.route.proxy = man.as_proxy(ProxyKind::Socks5, None);
    let mut talk = client.connect(at("far", &far));
    talk.works();
    let heard = man.heard.lock().unwrap().clone();
    assert_eq!(heard, ["number of kind 1: [127, 0, 0, 1]"]);
    assert_eq!(near.ways(), [format!("far:{}", far.port)]);
}
