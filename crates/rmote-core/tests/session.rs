//! Talks to a real server of SSH that runs inside the test.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod server;

use std::{
    fs,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use async_channel::{Receiver, TryRecvError};
use rmote_core::{
    Address, Agent, Answer, Asked, Credential, Entry, Helper, Keep, KnownHosts, Offer, Passwords,
    Policy, Question, Route, Said, Secret, Session, Settings, Shell, Start, Status, Times, Vault,
    Way, With,
    insight::{Ended, Force},
    pulse::{Looks, Moment, Pulse, Quiet},
};
use russh::keys::{
    Algorithm, PrivateKey, PublicKey,
    ssh_key::{EcdsaCurve, LineEnding},
};
use server::{Rules, Server, new_key};

const PATIENCE: Duration = Duration::from_secs(15);

fn ms(times: u64) -> Duration {
    Duration::from_millis(times)
}

struct Client {
    folder: Arc<tempfile::TempDir>,
    settings: Settings,
    address: Address,
}

struct Talk {
    session: Session,
    status: Receiver<Status>,
    seen: Vec<Status>,
    /// The files of the client live as long as somebody talks.
    _folder: Arc<tempfile::TempDir>,
}

impl Client {
    fn of(server: &Server) -> Self {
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
                way: Way::Any,
                credential: None,
                route: Route::default(),
                compression: false,
                ftp: None,
            },
            folder,
            address: Address {
                user: Some("me".to_owned()),
                host: "127.0.0.1".to_owned(),
                port: server.port,
            },
        }
    }

    /// One that has met the server already.
    fn friend_of(server: &Server) -> Self {
        let client = Self::of(server);
        client.meet(server);
        client
    }

    fn meet(&self, server: &Server) {
        let known = &self.settings.known_hosts;
        known
            .remember("127.0.0.1", server.port, &server.key())
            .unwrap();
    }

    fn known_hosts(&self) -> String {
        fs::read_to_string(self.folder.path().join("known_hosts")).unwrap_or_default()
    }

    /// Writes a key as `ssh-keygen` does, and tries it when signing in.
    fn add_key(&mut self, kind: Algorithm, passphrase: Option<&str>) -> PublicKey {
        let key = new_key(kind);
        let path = self
            .folder
            .path()
            .join(format!("id_{}", self.settings.keys.len()));
        let written = match passphrase {
            Some(passphrase) => key.encrypt(&mut rand::rng(), passphrase).unwrap(),
            None => key.clone(),
        };
        fs::write(
            &path,
            written.to_openssh(LineEnding::LF).unwrap().as_bytes(),
        )
        .unwrap();
        self.settings.keys.push(path);
        key.public_key().clone()
    }

    fn connect(&self) -> Talk {
        let (session, status) = Session::connect(self.address.clone(), self.settings.clone());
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
        self.within(PATIENCE)
            .unwrap_or_else(|| panic!("nothing more after {:#?}", self.seen))
    }

    fn within(&mut self, time: Duration) -> Option<Status> {
        let start = Instant::now();
        loop {
            match self.status.try_recv() {
                Ok(status) => {
                    self.seen.push(status.clone());
                    return Some(status);
                }
                Err(TryRecvError::Closed) => return None,
                Err(TryRecvError::Empty) if start.elapsed() > time => return None,
                Err(TryRecvError::Empty) => std::thread::sleep(ms(2)),
            }
        }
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
        match self.until("a refusal", |status| {
            matches!(status, Status::Refused { .. })
        }) {
            Status::Refused { reason } => reason,
            _ => unreachable!(),
        }
    }

    fn lost(&mut self) -> (String, Instant) {
        match self.until("a loss", |status| matches!(status, Status::Lost { .. })) {
            Status::Lost { reason, next } => (reason, next),
            _ => unreachable!(),
        }
    }

    fn says(&self, text: &str) {
        self.session.answer(Answer::Secret(text.to_owned().into()));
    }

    fn password(&mut self) {
        let question = self.question();
        assert!(
            matches!(question, Question::Password { .. }),
            "{question:?}"
        );
        self.says("right");
        self.works();
    }

    /// Nothing but signs of life for this long.
    fn stays(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while let Some(rest) = end.checked_duration_since(Instant::now()) {
            if let Some(status) = self.within(rest) {
                assert!(matches!(status, Status::Works { .. }), "{:#?}", self.seen);
            }
        }
    }
}

fn password(is_again: bool) -> Question {
    Question::Password {
        user: "me".to_owned(),
        is_again,
        was_kept: false,
        is_free: false,
        said: None,
    }
}

// The key of the server.

#[test]
fn an_unknown_server_is_asked_about_before_anything_is_sent() {
    let server = Server::start(Rules::default());
    let client = Client::of(&server);
    let mut talk = client.connect();
    let new = Question::NewKey {
        kind: "ED25519".to_owned(),
        fingerprint: server.fingerprint(),
    };
    assert_eq!(talk.question(), new);
    assert_eq!(server.offers(), [""; 0]);
    assert_eq!(client.known_hosts(), "");
}

#[test]
fn trust_is_remembered() {
    let server = Server::start(Rules::default());
    let client = Client::of(&server);
    let mut talk = client.connect();
    talk.question();
    talk.session.answer(Answer::Trust);
    assert_eq!(talk.question(), password(false));
    assert_eq!(client.connect().question(), password(false));
}

#[test]
fn a_changed_key_stops_the_connection() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    let (before, file) = (server.fingerprint(), client.known_hosts());
    server.change_key();
    let mut talk = client.connect();
    let changed = Question::ChangedKey {
        before: vec![before],
        now: server.fingerprint(),
    };
    assert_eq!(talk.question(), changed);
    talk.session.answer(Answer::Cancel);
    assert_eq!(talk.next(), Status::Closed);
    assert_eq!(server.offers(), [""; 0]);
    assert_eq!(client.known_hosts(), file);
}

#[test]
fn a_changed_key_is_replaced_on_demand() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    server.change_key();
    let mut talk = client.connect();
    talk.question();
    talk.session.answer(Answer::Trust);
    assert_eq!(talk.question(), password(false));
    assert_eq!(client.known_hosts().lines().count(), 1);
}

#[test]
fn another_key_after_the_trust_is_asked_about_again() {
    let server = Server::start(Rules::default());
    let mut talk = Client::of(&server).connect();
    talk.question();
    server.change_key();
    talk.session.answer(Answer::Trust);
    let question = talk.question();
    assert!(
        matches!(question, Question::ChangedKey { .. }),
        "{question:?}"
    );
    assert_eq!(server.offers(), [""; 0]);
}

#[test]
fn a_revoked_key_is_refused() {
    let server = Server::start(Rules::default());
    let client = Client::of(&server);
    let line = format!("@revoked * {}\n", server.key().to_openssh().unwrap());
    fs::write(client.folder.path().join("known_hosts"), line).unwrap();
    let reason = client.connect().refused();
    assert!(reason.contains("revoked"), "{reason}");
    assert_eq!(server.offers(), [""; 0]);
}

#[test]
fn known_hosts_that_cannot_be_read_stop_the_connection() {
    let server = Server::start(Rules::default());
    let client = Client::of(&server);
    fs::create_dir(client.folder.path().join("known_hosts")).unwrap();
    let reason = client.connect().refused();
    assert!(reason.contains("known_hosts"), "{reason}");
    assert_eq!(server.offers(), [""; 0]);
}

// Passwords, and nobody there.

#[test]
fn a_wrong_password_is_asked_again() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    assert_eq!(talk.question(), password(false));
    talk.says("wrong");
    assert_eq!(talk.question(), password(true));
    talk.says("right");
    talk.works();
}

#[test]
fn too_many_wrong_passwords_end_it() {
    let rules = Rules {
        tries: 3,
        ..Rules::default()
    };
    let server = Server::start(rules);
    let mut talk = Client::friend_of(&server).connect();
    let mut answers = 0;
    loop {
        match talk.next() {
            Status::Asks { .. } => talk.says("wrong"),
            Status::Refused { .. } => break,
            _ => continue,
        }
        answers += 1;
        assert!(answers < 5);
    }
    let connections = server.connections();
    assert_eq!(talk.within(ms(500)), None);
    assert_eq!(server.connections(), connections);
}

#[test]
fn nobody_there_is_said_plainly() {
    let server = Server::start(Rules::default());
    let mut client = Client::of(&server);
    // A port that was free a moment ago.
    client.address.port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let port = client.address.port;
    let reason = client.connect().refused();
    assert_eq!(
        reason,
        format!("127.0.0.1 does not accept connections on port {port}")
    );
}

#[test]
fn a_server_that_says_nothing_times_out() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = Server::start(Rules::default());
    let mut client = Client::of(&server);
    client.address.port = silent.local_addr().unwrap().port();
    client.settings.times.connect = ms(200);
    let reason = client.connect().refused();
    assert_eq!(reason, "127.0.0.1 did not answer in time");
}

#[test]
fn a_secret_does_not_show_itself() {
    let answer = Answer::Secret(Secret::from("hunter2".to_owned()));
    assert_eq!(format!("{answer:?}"), "Secret(Secret(…))");
}

// Keys, the agent and questions of the server.

#[test]
fn a_key_signs_in_without_a_question() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    let ecdsa = Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    };
    for kind in [Algorithm::Ed25519, ecdsa] {
        client.settings.keys.clear();
        let key = client.add_key(kind, None);
        server.rule(|rules| rules.keys = vec![key]);
        client.connect().works();
    }
}

#[test]
fn a_locked_key_asks_for_its_passphrase() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    let key = client.add_key(Algorithm::Ed25519, Some("open"));
    server.rule(|rules| rules.keys = vec![key]);
    let mut talk = client.connect();
    let passphrase = |is_again| Question::Passphrase {
        file: client.settings.keys[0].clone(),
        is_again,
        was_kept: false,
    };
    assert_eq!(talk.question(), passphrase(false));
    talk.says("shut");
    assert_eq!(talk.question(), passphrase(true));
    talk.says("open");
    talk.works();
}

#[test]
fn a_locked_key_that_the_server_does_not_want_is_not_asked_about() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    client.add_key(Algorithm::Ed25519, Some("open"));
    server.rule(|rules| rules.keys = vec![new_key(Algorithm::Ed25519).public_key().clone()]);
    assert_eq!(client.connect().question(), password(false));
}

#[test]
fn a_key_file_that_is_missing_or_broken_is_passed_over() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    let broken = client.folder.path().join("broken");
    fs::write(&broken, "no key at all").unwrap();
    client.settings.keys = vec![PathBuf::from(r"C:\nowhere\id_ed25519"), broken];
    let key = client.add_key(Algorithm::Ed25519, None);
    server.rule(|rules| rules.keys = vec![key]);
    client.connect().works();
}

#[test]
fn an_rsa_key_signs_with_sha2() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    // Making one takes long in a test build, so the tool of Windows does it.
    let path = client.folder.path().join("id_rsa");
    let made = std::process::Command::new(r"C:\Windows\System32\OpenSSH\ssh-keygen.exe")
        .args(["-q", "-t", "rsa", "-b", "2048", "-N", "", "-f"])
        .arg(&path)
        .status();
    assert!(made.unwrap().success());
    let key = PrivateKey::from_openssh(fs::read_to_string(&path).unwrap()).unwrap();
    client.settings.keys = vec![path];
    server.rule(|rules| rules.keys = vec![key.public_key().clone()]);
    client.connect().works();
    let signed = server.offers().pop().unwrap();
    assert_eq!(signed, "signed rsa-sha2-512");
}

#[test]
fn prompts_of_the_server_are_passed_on() {
    let server = Server::start(Rules {
        password: None,
        prompts: vec![
            ("\u{1b}[2JPassword\u{202e}: ", false, "right"),
            ("Code: ", true, "123"),
        ],
        ..Rules::default()
    });
    let mut talk = Client::friend_of(&server).connect();
    let Question::Server {
        name,
        text,
        prompts,
        is_again,
    } = talk.question()
    else {
        panic!("another question");
    };
    // Nothing that would change the window of RMote.
    assert_eq!((&*name, &*text), ("Two[2J steps", "Look at your phone"));
    let prompts: Vec<_> = prompts
        .iter()
        .map(|one| (&*one.text, one.is_shown))
        .collect();
    assert_eq!(prompts, [("[2JPassword: ", false), ("Code: ", true)]);
    assert!(!is_again);
    let answers = |code: &str| {
        let all = ["right", code].map(|text| Secret::from(text.to_owned()));
        Answer::Secrets(all.into())
    };
    talk.session.answer(answers("321"));
    let again = talk.question();
    assert!(matches!(again, Question::Server { is_again: true, .. }));
    talk.session.answer(answers("123"));
    talk.works();
}

#[test]
fn a_key_and_a_password_together_are_possible() {
    let server = Server::start(Rules {
        needs_both: true,
        ..Rules::default()
    });
    let mut client = Client::friend_of(&server);
    let key = client.add_key(Algorithm::Ed25519, None);
    server.rule(|rules| rules.keys = vec![key]);
    client.connect().password();
}

#[test]
fn many_keys_leave_room_for_the_password() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    for _ in 0..10 {
        client.add_key(Algorithm::Ed25519, None);
    }
    server.rule(|rules| rules.keys = vec![new_key(Algorithm::Ed25519).public_key().clone()]);
    client.connect().password();
    let keys = server.offers();
    assert_eq!(keys.iter().filter(|one| one.starts_with("key ")).count(), 4);
}

#[test]
fn without_a_way_in_it_says_what_the_server_wants() {
    let server = Server::start(Rules {
        password: None,
        keys: vec![new_key(Algorithm::Ed25519).public_key().clone()],
        ..Rules::default()
    });
    let reason = Client::friend_of(&server).connect().refused();
    assert_eq!(
        reason,
        "127.0.0.1 does not let me in. It accepts only: publickey"
    );
}

#[test]
fn a_late_answer_is_still_used() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    talk.question();
    server.hang_up();
    std::thread::sleep(ms(200));
    talk.says("right");
    talk.works();
}

#[test]
fn a_late_answer_to_the_server_is_still_used() {
    let server = Server::start(Rules::default());
    server.rule(|rules| {
        rules.password = None;
        rules.prompts = vec![("Code: ", true, "123")];
    });
    let mut talk = Client::friend_of(&server).connect();
    talk.question();
    server.hang_up();
    std::thread::sleep(ms(200));
    talk.session
        .answer(Answer::Secrets(vec!["123".to_owned().into()]));
    talk.works();
}

#[test]
fn a_late_answer_after_a_wrong_one_is_still_used() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    talk.question();
    talk.says("wrong");
    assert_eq!(talk.question(), password(true));
    server.hang_up();
    std::thread::sleep(ms(200));
    talk.says("right");
    talk.works();
}

#[test]
fn an_answer_is_kept_for_the_same_server_only() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    talk.question();
    server.hang_up();
    server.change_key();
    std::thread::sleep(ms(200));
    talk.says("right");
    assert!(matches!(talk.question(), Question::ChangedKey { .. }));
    talk.session.answer(Answer::Trust);
    // It has another key, so the password is asked for once more.
    assert_eq!(talk.question(), password(false));
    assert_eq!(server.offers(), [""; 0]);
}

#[test]
fn a_forgotten_passphrase_leaves_the_password() {
    let server = Server::start(Rules::default());
    for wrong in [&["", "right"][..], &["one", "two", "three", "right"]] {
        let mut client = Client::friend_of(&server);
        let key = client.add_key(Algorithm::Ed25519, Some("forgotten"));
        server.rule(|rules| rules.keys = vec![key]);
        let mut talk = client.connect();
        for answer in wrong {
            let question = talk.question();
            let is_password = matches!(question, Question::Password { .. });
            assert_eq!(is_password, *answer == "right", "{question:?}");
            talk.says(answer);
        }
        talk.works();
    }
}

#[test]
fn every_key_of_the_agent_is_tried_when_only_keys_help() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    client.add_key(Algorithm::Ed25519, None);
    client.add_key(Algorithm::Ed25519, None);
    let pipe = format!(r"\\.\pipe\rmote-test-many-{}", server.port);
    let keys = server::agent_with(&pipe, 9);
    server.rule(|rules| {
        rules.password = None;
        rules.keys = vec![keys[8].clone()];
    });
    client.settings.agent = Agent::Pipe(pipe);
    client.connect().works();
}

#[test]
fn a_loss_while_signing_in_again_is_no_refusal() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    server.rule(|rules| rules.holds_keys = true);
    let signed = || {
        let offers = server.offers();
        offers
            .iter()
            .filter(|one| one.starts_with("signed"))
            .count()
    };
    let before = signed();
    server.hang_up();
    talk.lost();
    wait_for("the key", || signed() > before);
    server.rule(|rules| rules.holds_keys = false);
    server.hang_up();
    talk.lost();
    talk.works();
}

#[test]
fn a_shell_that_was_just_opening_is_lost_and_not_refused() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    server.rule(|rules| rules.holds_shells = true);
    server.hang_up();
    talk.lost();
    talk.works();
    let shell = talk.session.shell(Start::new(80, 24));
    wait_for("the shell", || {
        server.offers().contains(&"shell".to_owned())
    });
    server.hang_up();
    let end = futures_lite::future::block_on(shell).map(|_| ());
    assert!(matches!(end, Err(rmote_core::Error::Lost)), "{end:?}");
}

#[test]
fn cancel_closes() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    talk.question();
    talk.session.answer(Answer::Cancel);
    assert_eq!(talk.next(), Status::Closed);
    // It can be started again.
    talk.session.reconnect();
    talk.password();
}

#[test]
fn a_missing_agent_is_no_obstacle() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    client.settings.agent = Agent::Pipe(r"\\.\pipe\rmote-test-nobody".to_owned());
    client.connect().password();
}

#[test]
fn an_agent_signs_in() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    let pipe = format!(r"\\.\pipe\rmote-test-{}", server.port);
    let key = server::agent(&pipe);
    server.rule(|rules| rules.keys = vec![key]);
    client.settings.agent = Agent::Pipe(pipe);
    client.connect().works();
}

// Remembered secrets.

/// What nobody was asked for.
fn only_wants(talk: &mut Talk) {
    talk.works();
    let is_question = |status: &Status| matches!(status, Status::Asks { .. });
    assert!(!talk.seen.iter().any(is_question), "{:#?}", talk.seen);
}

fn keep(client: &Client, address: &Address, text: &str) {
    let entry = Entry::password(address);
    let secret = Secret::from(text.to_owned());
    client.settings.vault.put(&entry, &secret).unwrap();
}

fn is_kept(client: &Client, entry: &Entry) -> bool {
    client.settings.vault.get(entry).unwrap().is_some()
}

fn count(server: &Server, what: &str) -> usize {
    let offers = server.offers();
    offers.iter().filter(|one| one.starts_with(what)).count()
}

impl Client {
    fn rules(&self, act: impl FnOnce(&mut Passwords)) {
        self.settings.vault.change(act).unwrap();
    }

    fn by_policy(self, policy: Policy) -> Self {
        self.rules(|rules| rules.policy = policy);
        self
    }
}

impl Talk {
    /// What the user is asked to save.
    fn offer(&self) -> Offer {
        let start = Instant::now();
        loop {
            if let Ok(offer) = self.session.offers().try_recv() {
                return offer;
            }
            assert!(start.elapsed() < PATIENCE, "no offer");
            std::thread::sleep(ms(2));
        }
    }

    fn offers_nothing(&self) {
        std::thread::sleep(ms(50));
        assert!(self.session.offers().try_recv().is_err());
    }
}

#[test]
fn a_remembered_password_needs_no_question() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    keep(&client, &client.address, "right");
    let mut talk = client.connect();
    only_wants(&mut talk);
    server.hang_up();
    talk.lost();
    only_wants(&mut talk);
}

#[test]
fn only_a_password_that_was_right_is_remembered() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server).by_policy(Policy::Always);
    let entry = Entry::password(&client.address);
    let mut talk = client.connect();
    talk.question();
    talk.says("wrong");
    assert_eq!(talk.question(), password(true));
    assert!(!is_kept(&client, &entry));
    talk.says("right");
    talk.works();
    assert!(is_kept(&client, &entry));
    only_wants(&mut client.connect());
}

#[test]
fn nothing_is_remembered_without_a_wish() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    let mut talk = client.connect();
    talk.password();
    talk.offer();
    assert!(!is_kept(&client, &Entry::password(&client.address)));
}

#[test]
fn a_remembered_password_that_is_wrong_is_sent_once() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    let entry = Entry::password(&client.address);
    for remember in [true, false] {
        client.rules(|rules| {
            rules.policy = if remember {
                Policy::Always
            } else {
                Policy::Never
            };
        });
        keep(&client, &client.address, "old");
        let before = count(&server, "password");
        let mut talk = client.connect();
        let was_kept = Question::Password {
            user: "me".to_owned(),
            is_again: false,
            was_kept: true,
            is_free: false,
            said: None,
        };
        assert_eq!(talk.question(), was_kept);
        assert_eq!(count(&server, "password"), before + 1);
        // Not even when the user begins anew.
        talk.session.answer(Answer::Cancel);
        talk.until("the end", |status| *status == Status::Closed);
        talk.session.reconnect();
        assert_eq!(talk.question(), was_kept);
        assert_eq!(count(&server, "password"), before + 1);
        talk.says("right");
        talk.works();
        assert_eq!(is_kept(&client, &entry), remember);
    }
}

#[test]
fn a_password_goes_only_where_it_belongs() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    for other in ["you@127.0.0.1:PORT", "me@127.0.0.1", "me@localhost:PORT"] {
        let other = other.replace("PORT", &server.port.to_string());
        keep(&client, &other.parse().unwrap(), "right");
    }
    assert_eq!(client.connect().question(), password(false));
    assert_eq!(count(&server, "password"), 0);
}

#[test]
fn a_changed_key_keeps_the_remembered_password_back() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    keep(&client, &client.address, "right");
    server.change_key();
    let mut talk = client.connect();
    assert!(matches!(talk.question(), Question::ChangedKey { .. }));
    assert_eq!(server.offers(), [""; 0]);
    talk.session.answer(Answer::Trust);
    only_wants_after_trust(&mut talk);
}

fn only_wants_after_trust(talk: &mut Talk) {
    talk.seen.clear();
    only_wants(talk);
}

#[test]
fn a_server_that_hangs_up_does_not_get_it_again_and_again() {
    let server = Server::start(Rules {
        hangs_up_on_passwords: true,
        ..Rules::default()
    });
    let client = Client::friend_of(&server);
    keep(&client, &client.address, "right");
    let mut talk = client.connect();
    for _ in 0..2 {
        talk.refused();
        talk.session.reconnect();
    }
    assert!(matches!(talk.question(), Question::Password { .. }));
    assert_eq!(count(&server, "password"), 2);
}

#[test]
fn a_passphrase_is_remembered_for_its_key() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server).by_policy(Policy::Always);
    client.rules(|rules| rules.saves_passphrases = true);
    let key = client.add_key(Algorithm::Ed25519, Some("open"));
    let file = client.settings.keys[0].clone();
    server.rule(|rules| rules.keys = vec![key.clone()]);
    let mut talk = client.connect();
    talk.question();
    talk.says("open");
    talk.works();
    assert!(is_kept(&client, &Entry::Passphrase { file: file.clone() }));
    only_wants(&mut client.connect());
    // The same key opens another server.
    let other = Server::start(Rules::default());
    other.rule(|rules| rules.keys = vec![key]);
    client.meet(&other);
    client.address.port = other.port;
    only_wants(&mut client.connect());
    // A wrong one is asked about.
    let secret = Secret::from("shut".to_owned());
    let entry = Entry::Passphrase { file: file.clone() };
    client.settings.vault.put(&entry, &secret).unwrap();
    let mut talk = client.connect();
    let was_kept = Question::Passphrase {
        file,
        is_again: false,
        was_kept: true,
    };
    assert_eq!(talk.question(), was_kept);
    client.rules(|rules| rules.saves_passphrases = false);
    talk.says("open");
    talk.works();
    assert!(!is_kept(&client, &entry));
}

#[test]
fn a_password_asked_for_by_the_server_itself_is_remembered_too() {
    let server = Server::start(Rules {
        password: None,
        prompts: vec![("(me@web) Password: ", false, "right")],
        ..Rules::default()
    });
    let client = Client::friend_of(&server).by_policy(Policy::Always);
    let mut talk = client.connect();
    assert_eq!(talk.question(), password(false));
    talk.says("wrong");
    assert_eq!(talk.question(), password(true));
    talk.says("right");
    talk.works();
    only_wants(&mut client.connect());
    keep(&client, &client.address, "old");
    let mut talk = client.connect();
    assert!(matches!(
        talk.question(),
        Question::Password { was_kept: true, .. }
    ));
}

#[test]
fn other_questions_of_the_server_are_always_asked() {
    for prompts in [
        vec![("Verification code: ", false, "right")],
        vec![("New password: ", false, "right")],
        vec![("One-time password: ", false, "right")],
        vec![("Password: ", true, "right")],
        vec![("Password: ", false, "right"), ("Code: ", false, "1")],
    ] {
        let server = Server::start(Rules {
            password: None,
            prompts,
            ..Rules::default()
        });
        let client = Client::friend_of(&server);
        keep(&client, &client.address, "right");
        let question = client.connect().question();
        assert!(matches!(question, Question::Server { .. }), "{question:?}");
    }
}

// Who signs in.

fn asks_for_a_name(talk: &mut Talk) -> Vec<String> {
    match talk.question() {
        Question::User { names, .. } => names,
        question => panic!("{question:?}"),
    }
}

/// Nobody has said who signs in.
fn nameless(server: &Server) -> Client {
    let mut client = Client::friend_of(server);
    client.address.user = None;
    client
}

fn is_me(talk: &mut Talk) {
    talk.seen.clear();
    talk.session.answer(Answer::User("me".to_owned()));
}

#[test]
fn only_the_name_is_asked_for_when_its_password_is_known() {
    let server = Server::start(Rules::default());
    let client = nameless(&server);
    let mut talk = client.connect();
    assert_eq!(asks_for_a_name(&mut talk).len(), 1);
    is_me(&mut talk);
    talk.password();
    let offer = talk.offer();
    let port = server.port;
    let entry = Entry::password(&format!("me@127.0.0.1:{port}").parse().unwrap());
    assert_eq!((&offer.entry, offer.is_newer), (&entry, false));
    offer.answer(Keep::Yes).unwrap();
    // The next time.
    let mut talk = client.connect();
    assert_eq!(asks_for_a_name(&mut talk), ["me"]);
    is_me(&mut talk);
    only_wants(&mut talk);
    talk.offers_nothing();
    // A loss does not make somebody else of the user.
    server.hang_up();
    talk.lost();
    only_wants(&mut talk);
    // Another name has its own password.
    let mut talk = client.connect();
    asks_for_a_name(&mut talk);
    talk.session.answer(Answer::User(" you ".to_owned()));
    let question = Question::Password {
        user: "you".to_owned(),
        is_again: false,
        was_kept: false,
        is_free: true,
        said: None,
    };
    assert_eq!(talk.question(), question);
    // Whoever begins anew may be somebody else, or the same.
    talk.session.answer(Answer::Cancel);
    talk.until("the end", |status| *status == Status::Closed);
    talk.session.reconnect();
    assert_eq!(asks_for_a_name(&mut talk), ["you", "me"]);
}

#[test]
fn a_name_with_a_kept_password_has_a_key() {
    let server = Server::start(Rules::default());
    let client = nameless(&server);
    let entry = Entry::password(&format!("me@127.0.0.1:{}", server.port).parse().unwrap());
    client
        .settings
        .vault
        .put(&entry, &"right".to_owned().into())
        .unwrap();
    let mut talk = client.connect();
    asks_for_a_name(&mut talk);
    talk.session.answer(Answer::User("you".to_owned()));
    // Too late for the password: it was somebody else after all.
    assert!(matches!(
        talk.question(),
        Question::Password { is_free: true, .. }
    ));
    talk.session.answer(Answer::Else);
    let Question::User { names, kept } = talk.question() else {
        panic!("it does not ask for the name");
    };
    assert_eq!(names, ["you", "me"]);
    assert_eq!(kept, ["me"]);
    is_me(&mut talk);
    talk.works();
}

#[test]
fn a_server_with_a_name_keeps_it() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    assert_eq!(talk.question(), password(false));
    // Nothing to change: the list says who it is.
    talk.session.answer(Answer::Else);
    talk.until("the end", |status| *status == Status::Closed);
}

#[test]
fn never_is_never_for_this_server() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    let mut talk = client.connect();
    talk.password();
    talk.offer().answer(Keep::Never).unwrap();
    let mut talk = client.connect();
    talk.password();
    talk.offers_nothing();
    assert!(!is_kept(&client, &Entry::password(&client.address)));
}

#[test]
fn not_now_asks_again_next_time_and_not_after_a_loss() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    let mut talk = client.connect();
    talk.password();
    talk.offer().answer(Keep::NotNow).unwrap();
    server.hang_up();
    talk.lost();
    talk.works();
    talk.offers_nothing();
    let mut talk = client.connect();
    talk.password();
    talk.offer();
}

#[test]
fn a_newer_password_takes_the_place_of_the_old_one() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    let entry = Entry::password(&client.address);
    for keep_it in [Keep::NotNow, Keep::Yes] {
        keep(&client, &client.address, "old");
        let mut talk = client.connect();
        talk.password();
        let offer = talk.offer();
        assert!(offer.is_newer);
        offer.answer(keep_it).unwrap();
        assert_eq!(is_kept(&client, &entry), keep_it == Keep::Yes);
    }
    only_wants(&mut client.connect());
}

#[test]
fn passphrases_are_only_kept_on_wish() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    let key = client.add_key(Algorithm::Ed25519, Some("open"));
    server.rule(|rules| rules.keys = vec![key]);
    for wants in [false, true] {
        client.rules(|rules| rules.saves_passphrases = wants);
        let mut talk = client.connect();
        talk.question();
        talk.says("open");
        talk.works();
        if wants {
            let entry = talk.offer().entry;
            assert!(matches!(entry, Entry::Passphrase { .. }));
        } else {
            talk.offers_nothing();
        }
    }
}

// Credentials.

/// Signs in with it, whatever the address says.
fn with_credential(client: &mut Client, with: With, secret: Option<&str>) -> Credential {
    let one = Credential::new("Work".to_owned(), "me".to_owned(), with);
    client.rules(|rules| rules.put_credential(one.clone()));
    if let Some(secret) = secret {
        let secret = secret.to_owned().into();
        let vault = &client.settings.vault;
        vault.put(&Entry::Credential(one.id), &secret).unwrap();
    }
    client.settings.credential = Some(one.id);
    client.address.user = None;
    one
}

#[test]
fn a_credential_signs_in_without_a_question() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    with_credential(&mut client, With::Password, Some("right"));
    only_wants(&mut client.connect());
    // It may also have a key.
    let key = client.add_key(Algorithm::Ed25519, None);
    let file = client.settings.keys.remove(0);
    server.rule(|rules| (rules.keys, rules.password) = (vec![key], None));
    with_credential(&mut client, With::Key(file), None);
    only_wants(&mut client.connect());
}

#[test]
fn a_credential_opens_its_key() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    let key = client.add_key(Algorithm::Ed25519, Some("open"));
    let file = client.settings.keys.remove(0);
    server.rule(|rules| (rules.keys, rules.password) = (vec![key], None));
    let one = with_credential(&mut client, With::Key(file), Some("open"));
    only_wants(&mut client.connect());
    // A wrong one is asked for, and the new one takes its place.
    let entry = Entry::Credential(one.id);
    let vault = client.settings.vault.clone();
    vault.put(&entry, &"old".to_owned().into()).unwrap();
    let mut talk = client.connect();
    assert!(matches!(
        talk.question(),
        Question::Passphrase { was_kept: true, .. }
    ));
    talk.says("open");
    talk.works();
    client.rules(|rules| rules.saves_passphrases = true);
    let offer = talk.offer();
    assert_eq!(offer.entry, entry);
    offer.answer(Keep::Yes).unwrap();
    only_wants(&mut client.connect());
}

#[test]
fn a_password_that_cannot_be_saved_is_not_lost_in_silence() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server).by_policy(Policy::Always);
    let vault = &client.settings.vault;
    vault.set_master(Some(&"master".to_owned().into())).unwrap();
    vault.lock();
    let mut talk = client.connect();
    talk.password();
    assert_eq!(talk.offer().entry, Entry::password(&client.address));
}

#[test]
fn a_changed_credential_counts_for_every_server_at_once() {
    let servers = [(); 2].map(|()| Server::start(Rules::default()));
    let mut client = Client::friend_of(&servers[0]);
    client.meet(&servers[1]);
    let one = with_credential(&mut client, With::Password, Some("right"));
    let mut talks = [&servers[0], &servers[1]].map(|server| {
        client.address.port = server.port;
        let mut talk = client.connect();
        only_wants(&mut talk);
        talk
    });
    for (server, talk) in servers.iter().zip(&mut talks) {
        server.rule(|rules| rules.password = Some("new".to_owned()));
        server.hang_up();
        talk.lost();
        // The old one goes there only once.
        let before = count(server, "password");
        let question = talk.question();
        assert!(matches!(
            question,
            Question::Password { was_kept: true, .. }
        ));
        assert_eq!(count(server, "password"), before + 1);
        talk.session.answer(Answer::Cancel);
        talk.until("the end", |status| *status == Status::Closed);
    }
    let vault = &client.settings.vault;
    vault
        .put(&Entry::Credential(one.id), &"new".to_owned().into())
        .unwrap();
    for talk in &mut talks {
        talk.session.reconnect();
        talk.seen.clear();
        only_wants(talk);
    }
}

#[test]
fn a_credential_that_is_gone_leaves_the_usual_questions() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    client.settings.credential = Some(7);
    client.connect().password();
    client.address.user = None;
    asks_for_a_name(&mut client.connect());
}

// The master password.

#[test]
fn a_locked_vault_asks_for_the_master_password() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    let vault = client.settings.vault.clone();
    // Nothing is remembered yet, so nobody has to unlock anything.
    vault.set_master(Some(&"master".to_owned().into())).unwrap();
    vault.lock();
    assert_eq!(client.connect().question(), password(false));
    vault.unlock(&"master".to_owned().into()).unwrap();
    keep(&client, &client.address, "right");
    vault.lock();
    let mut talk = client.connect();
    assert_eq!(talk.question(), Question::Unlock { is_again: false });
    talk.says("wrong");
    assert_eq!(talk.question(), Question::Unlock { is_again: true });
    talk.says("master");
    talk.works();
    vault.lock();
    // Without it the server is still there.
    let mut talk = client.connect();
    talk.question();
    talk.says("");
    assert_eq!(talk.question(), password(false));
    talk.says("right");
    talk.works();
    // Another tab has unlocked it.
    let mut talk = client.connect();
    talk.question();
    vault.unlock(&"master".to_owned().into()).unwrap();
    talk.says("");
    talk.works();
}

// One way only.

#[test]
fn only_the_wanted_key_is_shown() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    client.add_key(Algorithm::Ed25519, None);
    let wanted = client.add_key(Algorithm::Ed25519, None);
    let pipe = format!(r"\\.\pipe\rmote-test-way-{}", server.port);
    let held = server::agent(&pipe);
    client.settings.agent = Agent::Pipe(pipe);
    client.settings.way = Way::Key(client.settings.keys[1].clone());
    let reason = client.connect().refused();
    let wants = "127.0.0.1 does not let me in. It accepts only: password";
    assert_eq!(reason, wants);
    let stranger = new_key(Algorithm::Ed25519).public_key().clone();
    server.rule(|rules| rules.keys = vec![stranger.clone()]);
    let reason = client.connect().refused();
    assert!(
        reason.starts_with("127.0.0.1 does not accept the key "),
        "{reason}"
    );
    assert_eq!(count(&server, "key"), 1);
    server.rule(|rules| rules.keys = vec![stranger, wanted]);
    client.connect().works();
    // The agent alone.
    client.settings.way = Way::Agent;
    let reason = client.connect().refused();
    assert_eq!(reason, "127.0.0.1 does not accept a key of the agent");
    server.rule(|rules| rules.keys = vec![held]);
    client.connect().works();
    // No key at all.
    client.settings.way = Way::Password;
    let before = count(&server, "key");
    client.connect().password();
    assert_eq!(count(&server, "key"), before);
}

#[test]
fn a_wanted_key_that_is_not_there_is_named() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    server.rule(|rules| rules.keys = vec![new_key(Algorithm::Ed25519).public_key().clone()]);
    client.settings.way = Way::Key(r"C:\nowhere\id".into());
    let reason = client.connect().refused();
    assert_eq!(reason, r"There is no key C:\nowhere\id");
    let broken = client.folder.path().join("broken");
    fs::write(&broken, "no key at all").unwrap();
    client.settings.way = Way::Key(broken);
    let reason = client.connect().refused();
    assert!(reason.starts_with("RMote cannot read the key "), "{reason}");
}

#[test]
fn a_wanted_key_and_a_password_together_are_possible() {
    let server = Server::start(Rules {
        needs_both: true,
        ..Rules::default()
    });
    let mut client = Client::friend_of(&server);
    let key = client.add_key(Algorithm::Ed25519, None);
    server.rule(|rules| rules.keys = vec![key]);
    client.settings.way = Way::Key(client.settings.keys[0].clone());
    client.connect().password();
}

// Losing the connection and getting it back.

/// Connected with a key, so nothing has to be asked again.
fn with_key(server: &Server) -> (Client, Talk) {
    let mut client = Client::friend_of(server);
    let key = client.add_key(Algorithm::Ed25519, None);
    server.rule(|rules| rules.keys = vec![key]);
    let mut talk = client.connect();
    talk.works();
    (client, talk)
}

#[test]
fn a_quiet_connection_stays() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    talk.stays(ms(1000));
}

#[test]
fn silence_means_lost() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    let start = Instant::now();
    server.fall_silent();
    let (reason, _) = talk.lost();
    // Three unanswered signs of life, and not the first of them.
    assert!(start.elapsed() > ms(250), "{:?}", start.elapsed());
    assert_eq!(reason, "127.0.0.1 stopped answering");
}

#[test]
fn it_tries_again_by_itself() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    server.hang_up();
    talk.lost();
    assert_eq!(talk.next(), Status::Connecting);
    talk.works();
    assert_eq!(server.sign_ins(), 2);
}

#[test]
fn the_pauses_grow_and_then_stay() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    server.stay_away(true);
    server.hang_up();
    for pause in [100, 200, 400, 400] {
        let (_, next) = talk.lost();
        let rest = next.saturating_duration_since(Instant::now());
        assert!(
            rest <= ms(pause) && rest + ms(80) > ms(pause),
            "{pause}: {rest:?}"
        );
    }
    server.stay_away(false);
    talk.works();
    // From the beginning again.
    server.hang_up();
    let (_, next) = talk.lost();
    assert!(next.saturating_duration_since(Instant::now()) <= ms(100));
}

#[test]
fn a_typed_password_lasts_as_long_as_the_connection_comes_back() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    talk.password();
    server.hang_up();
    talk.lost();
    talk.works();
    // Also when the user is faster.
    server.hang_up();
    talk.lost();
    talk.session.reconnect();
    talk.works();
    // Whoever has closed it may be somebody else afterwards.
    talk.session.close();
    talk.until("the end", |status| *status == Status::Closed);
    talk.session.reconnect();
    assert_eq!(talk.question(), password(false));
}

#[test]
fn whoever_closes_it_while_it_waits_is_asked_again() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    client.settings.times.again = vec![Duration::from_secs(60)];
    let mut talk = client.connect();
    talk.password();
    server.hang_up();
    talk.lost();
    talk.session.close();
    talk.until("the end", |status| *status == Status::Closed);
    talk.session.reconnect();
    assert_eq!(talk.question(), password(false));
}

#[test]
fn a_password_that_is_not_right_any_more_is_asked_for_again() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    talk.password();
    server.rule(|rules| rules.password = Some("new".to_owned()));
    server.hang_up();
    talk.lost();
    let question = talk.question();
    assert!(
        matches!(question, Question::Password { was_kept: true, .. }),
        "{question:?}"
    );
    let connections = server.connections();
    assert_eq!(talk.within(ms(600)), None);
    assert_eq!(server.connections(), connections);
}

#[test]
fn a_refusal_ends_the_tries() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    server.rule(|rules| {
        rules.password = None;
        rules.keys = vec![new_key(Algorithm::Ed25519).public_key().clone()];
    });
    server.hang_up();
    talk.lost();
    talk.refused();
    assert_eq!(talk.within(ms(600)), None);
}

#[test]
fn a_key_changed_meanwhile_stops_the_tries() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    let offers = server.offers().len();
    server.change_key();
    server.hang_up();
    talk.lost();
    let question = talk.question();
    assert!(
        matches!(question, Question::ChangedKey { .. }),
        "{question:?}"
    );
    assert_eq!(talk.within(ms(600)), None);
    assert_eq!(server.offers().len(), offers);
}

#[test]
fn reconnect_does_not_wait() {
    let server = Server::start(Rules::default());
    let mut client = Client::friend_of(&server);
    client.settings.times.again = vec![Duration::from_secs(60)];
    let key = client.add_key(Algorithm::Ed25519, None);
    server.rule(|rules| rules.keys = vec![key]);
    let mut talk = client.connect();
    talk.works();
    server.hang_up();
    talk.lost();
    talk.session.reconnect();
    talk.works();
}

#[test]
fn close_ends_everything() {
    let server = Server::start(Rules::default());
    let (client, mut talk) = with_key(&server);
    talk.session.close();
    talk.until("the end", |status| *status == Status::Closed);
    assert_eq!(talk.within(ms(300)), None);
    // Also in the middle of connecting.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut address = client.address.clone();
    address.port = silent.local_addr().unwrap().port();
    let (session, status) = Session::connect(address, client.settings.clone());
    drop(session);
    let start = Instant::now();
    while !status.is_closed() {
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(ms(5));
    }
}

#[test]
fn the_server_is_timed() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    let status = talk.until("a time", |status| {
        matches!(
            status,
            Status::Works {
                answers_in: Some(_)
            }
        )
    });
    let Status::Works {
        answers_in: Some(time),
    } = status
    else {
        unreachable!();
    };
    assert!(time < Duration::from_secs(1));
}

// Shells on the server.

/// A shell and everything it has said so far.
struct Open {
    shell: Shell,
    said: Receiver<Said>,
    text: String,
}

impl Open {
    fn at(talk: &Talk) -> Self {
        let (shell, said) =
            futures_lite::future::block_on(talk.session.shell(Start::new(80, 24))).unwrap();
        Self {
            shell,
            said,
            text: String::new(),
        }
    }

    fn next(&self) -> Said {
        let start = Instant::now();
        loop {
            match self.said.try_recv() {
                Ok(said) => return said,
                Err(TryRecvError::Closed) => panic!("nothing more after {:?}", self.text),
                Err(TryRecvError::Empty) => {
                    assert!(start.elapsed() < PATIENCE, "silence after {:?}", self.text);
                    std::thread::sleep(ms(2));
                }
            }
        }
    }

    fn until(&mut self, wanted: &str) {
        while !self.text.contains(wanted) {
            match self.next() {
                Said::Bytes(bytes) => self.text += &String::from_utf8_lossy(&bytes),
                other => panic!("{other:?} after {:?}", self.text),
            }
        }
    }

    fn end(&mut self) -> Said {
        loop {
            match self.next() {
                Said::Bytes(bytes) => self.text += &String::from_utf8_lossy(&bytes),
                end => return end,
            }
        }
    }

    fn types(&self, text: &str) {
        self.shell.write(text.as_bytes().to_vec()).unwrap();
    }
}

fn wait_for(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < PATIENCE, "{what}");
        std::thread::sleep(ms(5));
    }
}

#[test]
fn what_is_typed_comes_back() {
    let server = Server::start(Rules::default());
    let (_client, talk) = with_key(&server);
    let mut open = Open::at(&talk);
    open.until("$ ");
    open.types("echo привет\r");
    open.until("\r\nпривет\r\n$ ");
    assert_eq!(open.shell.process(), None);
}

#[test]
fn the_server_learns_the_size() {
    let server = Server::start(Rules::default());
    let (_client, talk) = with_key(&server);
    let open = Open::at(&talk);
    open.shell.resize(100, 30).unwrap();
    wait_for("the new size", || server.sizes().len() == 2);
    assert_eq!(server.sizes(), ["xterm-256color 80x24", "100x30"]);
}

#[test]
fn the_exit_code_arrives_after_all_output() {
    let server = Server::start(Rules::default());
    let (_client, talk) = with_key(&server);
    let mut open = Open::at(&talk);
    open.types("exit 3\r");
    assert_eq!(open.end(), Said::Ended { code: Some(3) });
    assert!(open.text.ends_with("last words\r\n"), "{:?}", open.text);
    assert!(open.said.recv_blocking().is_err());
}

#[test]
fn two_shells_share_one_sign_in() {
    let server = Server::start(Rules::default());
    let (_client, talk) = with_key(&server);
    let (mut first, mut second) = (Open::at(&talk), Open::at(&talk));
    first.types("echo one\r");
    second.types("echo two\r");
    first.until("\r\none\r\n");
    second.until("\r\ntwo\r\n");
    assert_eq!((server.sign_ins(), server.connections()), (1, 1));
}

#[test]
fn dropping_a_shell_closes_its_channel_only() {
    let server = Server::start(Rules::default());
    let (_client, talk) = with_key(&server);
    let (first, mut second) = (Open::at(&talk), Open::at(&talk));
    wait_for("both shells", || server.open_shells() == 2);
    drop(first);
    wait_for("the end of one", || server.open_shells() == 1);
    second.types("echo here\r");
    second.until("\r\nhere\r\n");
}

#[test]
fn a_reader_that_is_slow_slows_the_server() {
    let server = Server::start(Rules::default());
    let (_client, talk) = with_key(&server);
    let mut open = Open::at(&talk);
    open.until("$ ");
    open.types("flood\r");
    std::thread::sleep(ms(700));
    let sent = server.sent();
    assert!(sent < 8 * 1024 * 1024, "{sent}");
    // It has stopped, and goes on when somebody reads.
    std::thread::sleep(ms(200));
    assert_eq!(server.sent(), sent);
    for _ in 0..200 {
        open.next();
    }
    assert!(server.sent() > sent);
}

#[test]
fn a_flooded_shell_does_not_hold_up_another() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    let (mut flooded, mut other) = (Open::at(&talk), Open::at(&talk));
    flooded.until("$ ");
    flooded.types("flood\r");
    talk.stays(ms(800));
    other.types("echo here\r");
    other.until("\r\nhere\r\n");
    // Closing it works all the same.
    drop(flooded);
    talk.stays(ms(200));
}

#[test]
fn a_broken_connection_says_lost() {
    let server = Server::start(Rules::default());
    let (_client, mut talk) = with_key(&server);
    let mut open = Open::at(&talk);
    open.until("$ ");
    server.hang_up();
    assert_eq!(open.end(), Said::Lost);
    talk.lost();
    assert!(futures_lite::future::block_on(talk.session.shell(Start::new(80, 24))).is_err());
    talk.works();
    Open::at(&talk).until("$ ");
}

/// `just measure-ssh`: what arrives in a second from a server that is as fast as it can be.
#[test]
#[ignore = "measures, and needs a release build"]
#[allow(clippy::print_stdout, reason = "the number is what it is for")]
fn measure() {
    let server = Server::start(Rules::default());
    let (_client, talk) = with_key(&server);
    let mut open = Open::at(&talk);
    open.until("$ ");
    open.types("flood\r");
    let start = std::time::Instant::now();
    while start.elapsed() < ms(5000) {
        open.next();
    }
    let megabytes = server.sent() as f64 / 1024. / 1024.;
    println!("ssh {:.0} MB/s", megabytes / start.elapsed().as_secs_f64());
}

// A server that asks again without beginning anew.

#[test]
fn a_password_refused_within_one_exchange_is_not_remembered() {
    let server = Server::start(Rules {
        password: None,
        prompts: vec![("Password: ", false, "right")],
        asks_on: true,
        ..Rules::default()
    });
    let client = Client::friend_of(&server).by_policy(Policy::Always);
    let mut talk = client.connect();
    assert_eq!(talk.question(), password(false));
    talk.says("wrong");
    assert_eq!(talk.question(), password(true));
    talk.says("right");
    talk.works();
    only_wants(&mut client.connect());
    keep(&client, &client.address, "old");
    let mut talk = client.connect();
    assert!(matches!(
        talk.question(),
        Question::Password { was_kept: true, .. }
    ));
    talk.says("right");
    talk.works();
    only_wants(&mut client.connect());
}

// What a server starts.

fn all_of(said: &Receiver<Said>) -> String {
    let mut all = String::new();
    while let Ok(said) = futures_lite::future::block_on(said.recv()) {
        match said {
            Said::Bytes(bytes) => all.push_str(&String::from_utf8_lossy(&bytes)),
            _ => break,
        }
    }
    all
}

#[test]
fn a_command_runs_instead_of_a_shell() {
    let server = Server::start(Rules::default());
    let client = Client::friend_of(&server);
    let mut talk = client.connect();
    talk.password();
    let mut start = Start::new(80, 24);
    start.kind = "vt100".to_owned();
    start.command = Some("top -b # once".to_owned());
    let run = |start: &Start| {
        let shell = talk.session.shell(start.clone());
        let (_shell, said) = futures_lite::future::block_on(shell).unwrap();
        all_of(&said)
    };
    assert_eq!(run(&start), "ran top -b # once\r\n");
    start.stays_open = true;
    run(&start);
    let after = "top -b # once\nexec \"$SHELL\" -l";
    assert_eq!(server.commands(), ["top -b # once", after]);
    assert_eq!(server.sizes()[0], "vt100 80x24");
    // Nothing is no command.
    start.command = Some("  ".to_owned());
    let shell = talk.session.shell(start);
    let _shell = futures_lite::future::block_on(shell).unwrap();
    assert_eq!(server.commands().len(), 2);
}

#[test]
fn words_are_pressed_together_only_on_wish() {
    let server = Server::start(Rules {
        only_compressed: true,
        ..Rules::default()
    });
    let mut client = Client::friend_of(&server);
    assert!(client.connect().refused().contains("too old or too new"));
    client.settings.compression = true;
    let mut talk = client.connect();
    talk.password();
    let shell = talk.session.shell(Start::new(80, 24));
    let (shell, said) = futures_lite::future::block_on(shell).unwrap();
    let long = "0123456789".repeat(500);
    shell
        .write(format!("echo {long}\rexit 0\r").into_bytes())
        .unwrap();
    assert!(all_of(&said).contains(&format!("\r\n{long}\r\n")));
}

#[test]
fn it_tells_how_it_is() {
    let rules = Rules {
        health: Some("@system\nDebian\n@disks\n/dev/sda1 100 97 3 97% /\n@end\n"),
        ..Rules::default()
    };
    let server = Server::start(rules);
    let mut talk = Client::friend_of(&server).connect();
    talk.password();
    let health = futures_lite::future::block_on(talk.session.health()).unwrap();
    assert_eq!(health.system.as_deref(), Some("Debian"));
    assert_eq!(health.needs[0].text, "Disk / is 97% full");
}

#[test]
fn a_router_does_not_know_how_it_is() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    talk.password();
    assert_eq!(futures_lite::future::block_on(talk.session.health()), None);
}

fn completing(answer: server::Completes) -> Server {
    Server::start(Rules {
        completes: Some(answer),
        ..Rules::default()
    })
}

fn waits_for(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < PATIENCE, "{what} did not come");
        std::thread::sleep(ms(10));
    }
}

fn asked(line: &str) -> Asked {
    let words: Vec<_> = line.split(' ').map(str::to_owned).collect();
    Asked {
        at: words.len() - 1,
        words,
        ..Asked::default()
    }
}

fn helper(server: &Server) -> (Talk, Option<Helper>) {
    let mut talk = Client::friend_of(server).connect();
    talk.password();
    talk.works();
    let helper = futures_lite::future::block_on(talk.session.helper());
    (talk, helper)
}

fn complete(helper: &Helper, line: &str) -> Option<Vec<String>> {
    let said = futures_lite::future::block_on(helper.complete(asked(line)))?;
    Some(said.into_iter().map(|one| one.text).collect())
}

#[test]
fn a_command_line_is_completed_beside_the_terminal() {
    let server = completing(|words, at| {
        assert_eq!((words[0].as_str(), at), ("cat", 1));
        ["f/etc/", "w/etc/hosts ", "wother", "w/etc/hosts"]
            .map(str::to_owned)
            .to_vec()
    });
    let (_talk, helper) = helper(&server);
    let helper = helper.unwrap();
    assert!(helper.has_rules());
    // Only what goes on with the word, and each once.
    assert_eq!(
        complete(&helper, "cat /e").unwrap(),
        ["/etc/", "/etc/hosts"]
    );
    assert_eq!(server.asked(), [["cat", "/e"]]);
    assert_eq!(server.commands(), Vec::<String>::new());
    drop(helper);
    waits_for("the end of it", || server.open_helpers() == 0);
}

#[test]
fn a_late_answer_belongs_to_nobody() {
    let server = completing(|words, _| vec![format!("w{}x", words[1])]);
    let (_talk, helper) = helper(&server);
    let helper = helper.unwrap();
    assert_eq!(complete(&helper, "a late"), None);
    assert_eq!(complete(&helper, "a b").unwrap(), ["bx"]);
}

#[test]
fn a_hanging_rule_ends_the_helper_and_not_the_terminal() {
    let server = completing(|words, _| vec![format!("w{}x", words[1])]);
    let (mut talk, helper) = helper(&server);
    let helper = helper.unwrap();
    for _ in 0..4 {
        assert_eq!(complete(&helper, "a hangs"), None);
    }
    waits_for("the end of them", || server.open_helpers() == 0);
    // It has begun three times anew, and never again.
    assert_eq!(server.helpers(), 4);
    assert_eq!(complete(&helper, "a b"), None);
    assert_eq!(server.helpers(), 4);
    talk.stays(ms(200));
}

#[test]
fn an_answer_makes_up_for_a_rule_that_hangs() {
    let server = completing(|words, _| vec![format!("w{}x", words[1])]);
    let (_talk, helper) = helper(&server);
    let helper = helper.unwrap();
    for _ in 0..5 {
        assert_eq!(complete(&helper, "a hangs"), None);
        assert_eq!(complete(&helper, "a b").unwrap(), ["bx"]);
    }
}

#[test]
fn a_server_without_bash_is_asked_once() {
    let server = Server::start(Rules::default());
    let (_talk, helper) = helper(&server);
    assert!(helper.is_none());
    assert_eq!(server.helpers(), 1);
}

#[test]
fn many_answers_are_cut() {
    let server = completing(|_, _| (0..2000).map(|ix| format!("wx{ix}")).collect());
    let (_talk, helper) = helper(&server);
    assert_eq!(complete(&helper.unwrap(), "a x").unwrap().len(), 300);
}

const FIRST: &str = "@up\n100.00 1\n@stat\ncpu 0 0 0 100 0 0 0 0 0 0\n";
const SECOND: &str = "@up\n102.00 1\n@stat\ncpu 50 0 0 150 0 0 0 0 0 0\n";

fn beating(pulse: server::Pulses) -> (Server, Talk, Pulse) {
    let server = Server::start(Rules {
        pulse: Some(pulse),
        ..Rules::default()
    });
    let mut talk = Client::friend_of(&server).connect();
    talk.password();
    talk.works();
    let pulse = futures_lite::future::block_on(talk.session.pulse()).unwrap();
    (server, talk, pulse)
}

fn look(pulse: &Pulse, looks: Looks) -> Result<Moment, Quiet> {
    futures_lite::future::block_on(pulse.look(looks))
}

#[test]
fn one_channel_tells_how_the_server_works() {
    let (server, _talk, pulse) = beating(|count, line| match (count, line) {
        (0, "fr") => Some(format!("{FIRST}@rooms\nyes\n")),
        (1, "fp") => Some(format!("{SECOND}@programs\nyes\n")),
        _ => None,
    });
    let looks = Looks {
        rooms: true,
        programs: false,
    };
    let first = look(&pulse, looks).unwrap();
    assert!(first.cpu.is_none() && first.rooms.is_some());
    let looks = Looks {
        rooms: false,
        programs: true,
    };
    let second = look(&pulse, looks).unwrap();
    assert!((second.cpu.unwrap().busy() - 50.).abs() < 0.1);
    assert!(second.rooms.is_none() && second.programs.is_some());
    assert_eq!(server.pulses(), [1, 1, 2]);
    drop(pulse);
    waits_for("the end of it", || server.pulses()[1] == 0);
}

#[test]
fn nobody_waits_for_an_answer_of_before() {
    let (server, _talk, pulse) = beating(|count, _| match count {
        0 => None,
        1 => Some(FIRST.to_owned()),
        _ => Some(SECOND.to_owned()),
    });
    // The window was closed in the middle of it.
    let hanging = pulse.look(Looks::default());
    waits_for("the question", || server.pulses()[2] == 1);
    drop(hanging);
    assert!(look(&pulse, Looks::default()).unwrap().cpu.is_none());
    assert!(look(&pulse, Looks::default()).unwrap().cpu.is_some());
    waits_for("the end of the first", || server.pulses()[1] == 1);
    drop(pulse.look(Looks::default()));
    drop(pulse);
    waits_for("the end of it", || server.pulses()[1] == 0);
}

#[test]
fn a_server_without_scripts_has_no_pulse() {
    let server = Server::start(Rules::default());
    let mut talk = Client::friend_of(&server).connect();
    talk.password();
    talk.works();
    let pulse = futures_lite::future::block_on(talk.session.pulse()).unwrap();
    assert_eq!(look(&pulse, Looks::default()), Err(Quiet::Unknown));
    let (_server, _talk, pulse) = beating(|_, _| Some("@up\n@stat\n".to_owned()));
    assert_eq!(look(&pulse, Looks::default()), Err(Quiet::Unknown));
}

#[test]
fn a_script_that_hangs_does_not_stay_there() {
    let server = Server::start(Rules {
        scripts: vec![("s services;", "hangs"), ("docker podman", "hangs")],
        ..Rules::default()
    });
    let mut talk = Client::friend_of(&server).connect();
    talk.password();
    talk.works();
    // Nobody wants to know any more.
    let asking = talk.session.containers();
    waits_for("the question", || server.sessions() == 1);
    drop(asking);
    waits_for("the end of it", || server.sessions() == 0);
    // It took too long.
    assert!(futures_lite::future::block_on(talk.session.services()).is_none());
    waits_for("the end of it", || server.sessions() == 0);
}

#[test]
fn a_server_with_no_room_for_a_session_can_be_asked_later() {
    let (server, talk, pulse) =
        beating(|count, _| Some(if count == 0 { FIRST } else { SECOND }.to_owned()));
    drop(pulse);
    server.rule(|rules| rules.most_sessions = 0);
    let ask = || futures_lite::future::block_on(talk.session.pulse()).unwrap();
    assert_eq!(look(&ask(), Looks::default()), Err(Quiet::Full));
    server.rule(|rules| rules.most_sessions = 1);
    assert!(look(&ask(), Looks::default()).is_ok());
}

#[test]
fn a_look_right_after_another_one_knows_the_speeds() {
    let (_server, _talk, pulse) = beating(|count, _| {
        let second = SECOND.to_owned();
        Some(match count {
            0 => FIRST.to_owned(),
            1 => second,
            _ => second.replace("102.00", "102.05"),
        })
    });
    look(&pulse, Looks::default()).unwrap();
    for _ in 0..2 {
        let moment = look(&pulse, Looks::default()).unwrap();
        assert!((moment.cpu.unwrap().busy() - 50.).abs() < 0.1);
    }
}

#[test]
fn a_pulse_ends_with_the_connection() {
    let (server, mut talk, pulse) = beating(|_, _| Some(FIRST.to_owned()));
    look(&pulse, Looks::default()).unwrap();
    server.stay_away(true);
    server.hang_up();
    talk.next();
    assert!(look(&pulse, Looks::default()).is_err());
}

#[test]
fn a_program_is_ended_only_when_it_is_the_same() {
    let server = Server::start(Rules {
        scripts: vec![
            // Whatever the shell of that server greets with.
            ("kill -s TERM 7 ", "Welcome to web-1\n\n@ended\ndone\n"),
            ("kill -s KILL 7 ", "Welcome to web-1\n\n@ended\ngone\n"),
            (
                "kill -s TERM 8 ",
                "\n@ended\nsh: 4: kill: Operation not permitted\n",
            ),
        ],
        ..Rules::default()
    });
    let mut talk = Client::friend_of(&server).connect();
    talk.password();
    talk.works();
    let end = |pid, force| {
        futures_lite::future::block_on(talk.session.end_program(pid, 4711, force, None))
    };
    assert_eq!(end(7, Force::Term), Ended::Told);
    assert_eq!(end(7, Force::Kill), Ended::Gone);
    let why = "Operation not permitted".to_owned();
    assert_eq!(end(8, Force::Term), Ended::Refused(why));
    assert_eq!(end(9, Force::Term), Ended::Unknown);
    // It is compared there, a moment before.
    assert!(server.scripts()[0].contains("= 4711 ]"));
}
