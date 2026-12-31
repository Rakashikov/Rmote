//! Shells that outlive their connection, against a server that plays tmux.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod server;

use std::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant},
};

use async_channel::{Receiver, TryRecvError};
use rmote_core::{
    Address, Agent, Answer, Hold, KnownHosts, Picture, Route, Said, Secret, Session, Settings,
    Shell, Start, Status, Times, Vault, Way,
};
use server::{Rules, Server};

const PATIENCE: Duration = Duration::from_secs(15);
const WORD: &str = "ab12";
const NAME: &str = "rmote-ab12";

fn wait<T>(work: impl Future<Output = T>) -> T {
    let mut work = pin!(work);
    let start = Instant::now();
    loop {
        if let Poll::Ready(done) = work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return done;
        }
        assert!(start.elapsed() < PATIENCE, "it takes too long");
        thread::sleep(Duration::from_millis(5));
    }
}

struct Talk {
    session: Session,
    status: Receiver<Status>,
    _folder: tempfile::TempDir,
}

fn connect(server: &Server) -> Talk {
    let folder = tempfile::tempdir().unwrap();
    let known_hosts = KnownHosts::new(folder.path().join("known_hosts"));
    known_hosts
        .remember("127.0.0.1", server.port, &server.key())
        .unwrap();
    let settings = Settings {
        known_hosts,
        keys: Vec::new(),
        agent: Agent::None,
        times: Times {
            connect: Duration::from_secs(5),
            alive: Duration::from_millis(100),
            files: Duration::from_secs(30),
            again: vec![Duration::from_millis(100)],
        },
        vault: Vault::in_memory(),
        way: Way::Any,
        credential: None,
        route: Route::default(),
        compression: false,
        ftp: None,
    };
    let address = Address {
        user: Some("me".to_owned()),
        host: "127.0.0.1".to_owned(),
        port: server.port,
    };
    let (session, status) = Session::connect(address, settings);
    let talk = Talk {
        session,
        status,
        _folder: folder,
    };
    talk.works();
    talk
}

impl Talk {
    fn until(&self, is_it: impl Fn(&Status) -> bool) {
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            match self.status.try_recv() {
                Ok(Status::Asks { .. }) => {
                    let secret = Secret::from("right".to_owned());
                    self.session.answer(Answer::Secret(secret));
                }
                Ok(status) if is_it(&status) => return,
                Ok(_) => {}
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
        panic!("the status did not come");
    }

    fn works(&self) {
        self.until(|status| matches!(status, Status::Works { .. }));
    }

    /// After a loss, and not only as it was before.
    fn comes_back(&self) {
        self.until(|status| matches!(status, Status::Lost { .. }));
        self.works();
    }

    fn open(&self, comes_back: bool) -> (Shell, Receiver<Said>) {
        self.open_with(comes_back, |_| {})
    }

    fn open_with(
        &self,
        comes_back: bool,
        change: impl FnOnce(&mut Start),
    ) -> (Shell, Receiver<Said>) {
        let mut start = Start::new(80, 24);
        start.hold = Some(Hold {
            word: WORD.to_owned(),
            comes_back,
            above: 0,
        });
        change(&mut start);
        wait(self.session.shell(start)).unwrap()
    }
}

fn next(said: &Receiver<Said>) -> Said {
    let start = Instant::now();
    loop {
        match said.try_recv() {
            Ok(said) => return said,
            Err(TryRecvError::Closed) => panic!("nothing comes any more"),
            Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(5)),
        }
        assert!(start.elapsed() < PATIENCE, "nothing was said");
    }
}

fn reads(said: &Receiver<Said>, wanted: &str) -> String {
    let mut text = String::new();
    while !text.contains(wanted) {
        match next(said) {
            Said::Bytes(bytes) => text += &String::from_utf8_lossy(&bytes),
            other => panic!("{other:?} after {text:?}"),
        }
    }
    text
}

fn back(said: &Receiver<Said>) -> Picture {
    match next(said) {
        Said::Back(picture) => *picture,
        other => panic!("{other:?}"),
    }
}

fn holds(what: impl Fn() -> bool) {
    let start = Instant::now();
    while !what() {
        assert!(start.elapsed() < PATIENCE, "it did not come");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_session_goes_on_after_a_loss() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (shell, said) = talk.open(false);
    reads(&said, "$ ");
    shell
        .write(b"echo \xd0\xbf\xd1\x80\xd0\xb8; \\\r".to_vec())
        .unwrap();
    reads(&said, "при; \\\r\n$ ");
    server.hang_up();
    while next(&said) != Said::Lost {}
    // Nobody looks, and it goes on.
    server.tmux(|tmux| tmux.write(NAME, "one\r\ntwo\r\n$ "));
    talk.comes_back();
    let (shell, said) = talk.open(true);
    let picture = back(&said);
    let text = |lines: &[Vec<u8>]| {
        let lines: Vec<_> = lines.iter().map(|it| String::from_utf8_lossy(it)).collect();
        lines.join("\n").trim_end().to_owned()
    };
    assert!(
        text(&picture.lines).ends_with("$ one\ntwo\n$"),
        "{picture:?}"
    );
    assert_eq!(picture.lines, picture.rows);
    assert_eq!((picture.cursor, picture.full), ((2, 4), None));
    shell.write(b"echo again\r".to_vec()).unwrap();
    assert!(!reads(&said, "again\r\n$ ").contains("two"));
}

#[test]
fn a_program_that_fills_the_screen_is_told_apart() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (_shell, said) = talk.open(false);
    reads(&said, "$ ");
    server.tmux(|tmux| tmux.windows.get_mut(NAME).unwrap().is_full_screen = true);
    server.hang_up();
    while next(&said) != Said::Lost {}
    talk.comes_back();
    let picture = back(&talk.open(true).1);
    assert_eq!(picture.full, Some(vec![b"~".to_vec(), b"~".to_vec()]));
    assert_eq!(picture.rows[0], b"$ ");
    // Nothing has left the screen yet, so there is nothing above it.
    assert!(picture.lines.is_empty());
}

#[test]
fn the_size_goes_there_and_the_program_draws_itself_again() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (shell, said) = talk.open(false);
    reads(&said, "$ ");
    shell.resize(100, 30).unwrap();
    let sizes = || server.tmux(|tmux| tmux.windows[NAME].sizes.clone());
    holds(|| sizes() == ["80x24", "100x30"]);
    drop((shell, said));
    let (shell, said) = talk.open(true);
    back(&said);
    shell.resize(90, 20).unwrap();
    holds(|| sizes().last().unwrap() == "90x20");
    let sizes = sizes();
    assert!(sizes.contains(&"81x24".to_owned()), "{sizes:?}");
}

#[test]
fn the_rows_above_are_told() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (_shell, said) = talk.open_with(false, |start| start.hold.as_mut().unwrap().above = 3);
    assert_eq!(reads(&said, "$ "), "\x1b[H\r\n\r\n\r\n$ ");
}

#[test]
fn a_command_begins_in_it() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (_shell, said) = talk.open_with(false, |start| {
        start.command = Some("cd '/a b'; ls".to_owned());
        start.stays_open = true;
        start.kind = "xterm".to_owned();
    });
    reads(&said, "$ ");
    let script = server.tmux(|tmux| tmux.scripts[0].clone());
    // Without the quotes, of which there are several layers.
    let plain: String = script.chars().filter(|it| !"'\\\"".contains(*it)).collect();
    for part in [
        "exec sh -c PATH=$PATH:",
        "-x 80 -y 24",
        "env -u TMUX -u TMUX_PANE TERM=xterm $SHELL -c cd /a b; ls\nexec $SHELL -l",
        "history-limit 10000",
    ] {
        assert!(plain.contains(part), "{part} in {plain}");
    }
}

#[test]
fn a_server_without_tmux_gives_a_usual_shell_and_says_how() {
    for (says, wanted) in [
        ("rmote-none ubuntu debian\n", "sudo apt install tmux"),
        (
            "hello\nrmote-none rocky rhel centos fedora\n",
            "sudo dnf install tmux",
        ),
        ("rmote-none  \n", "Install tmux 3.2 or newer"),
        (
            "rmote-old tmux 2.8\n",
            "The tmux 2.8 of this server is too old",
        ),
        ("sh: not found\n", "does not say whether it has tmux"),
    ] {
        let server = Server::start(Rules {
            no_tmux: Some(says),
            ..Rules::default()
        });
        let talk = connect(&server);
        let (shell, said) = talk.open(false);
        match next(&said) {
            Said::NotKept(why) => assert!(why.contains(wanted), "{why}"),
            other => panic!("{other:?}"),
        }
        reads(&said, "$ ");
        shell.write(b"echo works\r".to_vec()).unwrap();
        reads(&said, "works\r\n$ ");
    }
}

#[test]
fn a_session_that_is_gone_begins_anew() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (_shell, said) = talk.open(true);
    assert_eq!(next(&said), Said::Anew);
    reads(&said, "$ ");
}

#[test]
fn one_that_was_taken_says_so() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (_shell, said) = talk.open(false);
    reads(&said, "$ ");
    let other = connect(&server);
    let (_other_shell, other_said) = other.open(true);
    back(&other_said);
    assert_eq!(next(&said), Said::Taken);
}

#[test]
fn closing_leaves_it_and_ending_ends_it() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (shell, said) = talk.open(false);
    reads(&said, "$ ");
    drop((shell, said));
    holds(|| wait(talk.session.kept()).iter().any(|one| !one.is_taken));
    let left = wait(talk.session.kept());
    assert_eq!((left.len(), &*left[0].word), (1, WORD));
    let (_shell, said) = talk.open(true);
    back(&said);
    assert!(wait(talk.session.end_kept(WORD)));
    assert_eq!(next(&said), Said::Ended { code: None });
    assert_eq!(wait(talk.session.kept()), []);
    assert!(!wait(talk.session.end_kept(WORD)));
    assert!(!wait(talk.session.end_kept("x' ; reboot '")));
}

#[test]
fn a_shell_that_ends_is_over() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (shell, said) = talk.open(false);
    reads(&said, "$ ");
    shell.write(b"exit\r".to_vec()).unwrap();
    let start = Instant::now();
    while next(&said) != (Said::Ended { code: None }) {
        assert!(start.elapsed() < PATIENCE);
    }
}

#[test]
fn one_that_was_too_slow_has_not_ended() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (_shell, said) = talk.open(false);
    reads(&said, "$ ");
    server.tmux(|tmux| tmux.leave(NAME, "%exit too far behind\n"));
    assert_eq!(next(&said), Said::Behind);
    let (_shell, said) = talk.open(true);
    back(&said);
    // Nobody knows why, and the session may be there.
    server.tmux(|tmux| tmux.leave(NAME, "%exit lost tty\n"));
    assert_eq!(next(&said), Said::Taken);
}
