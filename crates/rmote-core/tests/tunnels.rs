//! Ports that lead through a connection, against a server that forwards them.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod server;

use std::{
    io::{Read as _, Write as _},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket},
    thread,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use rmote_core::{
    Address, Agent, Answer, Course, End, KnownHosts, Obstacle, Options, Route, Secret, Session,
    Settings, Status, Times, Tunnel, TunnelState, Vault, Way,
};
use server::{Rules, Server};

const PATIENCE: Duration = Duration::from_secs(15);

struct Talk {
    session: Session,
    status: Receiver<Status>,
    _folder: tempfile::TempDir,
}

fn connect(server: &Server) -> Talk {
    connect_patiently(server, Duration::from_millis(100))
}

/// `alive`: how long the server may be silent before it is asked whether it is still there.
fn connect_patiently(server: &Server, alive: Duration) -> Talk {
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
            alive,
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
    fn works(&self) {
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            match self.status.try_recv() {
                Ok(Status::Asks { .. }) => {
                    let secret = Secret::from("right".to_owned());
                    self.session.answer(Answer::Secret(secret));
                }
                Ok(Status::Works { .. }) => return,
                _ => thread::sleep(Duration::from_millis(5)),
            }
        }
        panic!("it does not work");
    }

    /// After a loss, and not only as it was before.
    fn comes_back(&self) {
        let start = Instant::now();
        while !matches!(self.status.try_recv(), Ok(Status::Lost { .. })) {
            assert!(start.elapsed() < PATIENCE, "it was not lost");
        }
        self.works();
    }

    /// How the only one is, as soon as it is like this.
    fn until(&self, is_it: impl Fn(&TunnelState) -> bool) -> TunnelState {
        let changes = self.session.tunnels().changes();
        let start = Instant::now();
        let mut last = Vec::new();
        while start.elapsed() < PATIENCE {
            match changes.try_recv() {
                Ok(all) => {
                    if let Some((_, state)) = all.first().filter(|(_, state)| is_it(state)) {
                        return state.clone();
                    }
                    last = all;
                }
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
        panic!("it is not so: {last:?}");
    }

    fn opens(&self, tunnel: &Tunnel) {
        self.session.tunnels().set(vec![tunnel.clone()]);
        self.until(|state| matches!(state, TunnelState::Works { .. }));
    }
}

/// Says everything once more, and in the end that it is over.
fn echo() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            thread::spawn(move || {
                let mut buffer = [0; 4096];
                while let Ok(count @ 1..) = stream.read(&mut buffer) {
                    stream.write_all(&buffer[..count]).unwrap();
                }
                let _ = stream.write_all(b"bye");
            });
        }
    });
    port
}

/// Not one of those that Windows gives to whoever asks for any: other tests do that meanwhile.
fn free() -> u16 {
    loop {
        let port = rand::random_range(20_000..45_000);
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return port;
        }
    }
}

fn go(port: u16) -> TcpStream {
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    stream
}

fn talks(mut stream: TcpStream) {
    stream.write_all(b"hello").unwrap();
    let mut said = [0; 5];
    stream.read_exact(&mut said).unwrap();
    assert_eq!(&said, b"hello");
    // Each side can say that it is done, and still hear the other.
    stream.shutdown(Shutdown::Write).unwrap();
    let mut rest = String::new();
    stream.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "bye");
}

fn tunnel(course: Course, here: u16, there: u16) -> Tunnel {
    Tunnel {
        id: 1,
        name: String::new(),
        course,
        here: End::local(here),
        there: End {
            host: "db.inside".to_owned(),
            port: there,
        },
        is_shared: false,
        is_on: true,
    }
}

#[test]
fn a_service_of_the_server_answers_here() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (free(), echo());
    talk.opens(&tunnel(Course::Local, here, there));
    talks(go(here));
    talks(go(here));
    assert_eq!(server.ways()[0], format!("db.inside:{there}"));
}

#[test]
fn a_service_here_answers_there() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (echo(), free());
    talk.opens(&tunnel(Course::Remote, here, there));
    talks(go(there));
    assert_eq!(server.ways(), [format!("open localhost:{there}")]);
    talk.session.tunnels().set(Vec::new());
    let start = Instant::now();
    while TcpStream::connect((Ipv4Addr::LOCALHOST, there)).is_ok() {
        assert!(start.elapsed() < PATIENCE, "the server has it still");
    }
}

fn through_socks(port: u16, address: &[u8]) -> (TcpStream, u8) {
    let mut stream = go(port);
    stream.write_all(&[5, 2, 2, 0]).unwrap();
    let mut said = [0; 2];
    stream.read_exact(&mut said).unwrap();
    assert_eq!(said, [5, 0]);
    stream.write_all(&[5, 1, 0]).unwrap();
    stream.write_all(address).unwrap();
    let mut said = [0; 10];
    stream.read_exact(&mut said).unwrap();
    (stream, said[1])
}

#[test]
fn socks_leads_anywhere() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (free(), echo());
    talk.opens(&tunnel(Course::Dynamic, here, 0));
    let port = there.to_be_bytes();
    let name = [&[3, 8][..], b"wiki.lan", &port].concat();
    let four = [&[1, 10, 0, 0, 7][..], &port].concat();
    let six = [&[4][..], &[0; 15], &[1], &port].concat();
    for address in [name, four, six] {
        let (stream, said) = through_socks(here, &address);
        assert_eq!(said, 0);
        talks(stream);
    }
    let ways = ["wiki.lan", "10.0.0.7", "::1"].map(|it| format!("{it}:{there}"));
    assert_eq!(server.ways(), ways);
    // Nobody is there.
    let gone = [&[3, 4][..], b"gone", &free().to_be_bytes()].concat();
    assert_eq!(through_socks(here, &gone).1, 5);
}

#[test]
fn socks_refuses_what_it_does_not_know() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let here = free();
    talk.opens(&tunnel(Course::Dynamic, here, 0));
    // A web page that tries the port says something like this.
    let mut stream = go(here);
    stream.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
    let mut said = Vec::new();
    let _ = stream.read_to_end(&mut said);
    assert!(said.is_empty(), "{said:?}");
    // Only a password.
    let mut stream = go(here);
    stream.write_all(&[5, 1, 2]).unwrap();
    let mut said = [0; 2];
    stream.read_exact(&mut said).unwrap();
    assert_eq!(said, [5, 0xff]);
    assert!(server.ways().is_empty());
}

#[test]
fn nothing_listens_outside() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (free(), echo());
    talk.opens(&tunnel(Course::Local, here, there));
    talks(go(here));
    // The address of this computer in its network. Nothing is sent.
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    if socket.connect("192.0.2.1:9").is_err() {
        return;
    }
    let outside = SocketAddr::new(socket.local_addr().unwrap().ip(), here);
    let answer = TcpStream::connect_timeout(&outside, Duration::from_secs(1));
    assert!(answer.is_err(), "{outside} answers");
}

#[test]
fn a_taken_port_is_named_with_a_free_one() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let port = free();
    let _taken = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    let there = echo();
    let one = tunnel(Course::Local, port, there);
    talk.session.tunnels().set(vec![one.clone()]);
    let state = talk.until(|state| matches!(state, TunnelState::Failed(_)));
    let TunnelState::Failed(Obstacle::Taken {
        port: named,
        free: Some(free),
    }) = state
    else {
        panic!("{state:?}");
    };
    assert_eq!(named, port);
    talk.opens(&Tunnel {
        here: End::local(free),
        ..one
    });
    talks(go(free));
}

#[test]
fn a_port_that_somebody_has_for_all_addresses_is_taken() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    // Bound, but nobody listens: otherwise the firewall would ask whoever runs the tests.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _inside = runtime.enter();
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind((Ipv4Addr::UNSPECIFIED, 0).into()).unwrap();
    let port = socket.local_addr().unwrap().port();
    let one = tunnel(Course::Local, port, 1);
    talk.session.tunnels().set(vec![one]);
    talk.until(|state| matches!(state, TunnelState::Failed(Obstacle::Taken { .. })));
}

#[test]
fn a_server_that_forbids_is_named() {
    let server = Server::start(Rules {
        tunnels: false,
        ..Rules::default()
    });
    let talk = connect(&server);
    let (here, there) = (free(), free());
    talk.session
        .tunnels()
        .set(vec![tunnel(Course::Remote, here, there)]);
    let state = talk.until(|state| matches!(state, TunnelState::Failed(_)));
    assert_eq!(state, TunnelState::Failed(Obstacle::Forbidden(there)));
    // This one shows only when somebody wants to go through.
    talk.opens(&tunnel(Course::Local, here, there));
    let _ = go(here).read(&mut [0]);
    let state = talk.until(|state| matches!(state, TunnelState::Failed(_)));
    assert_eq!(state, TunnelState::Failed(Obstacle::Refused));
}

#[test]
fn nobody_behind_the_port_is_said() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (free(), free());
    let troubled = |state: &TunnelState| {
        matches!(
            state,
            TunnelState::Works {
                trouble: Some(_),
                visitors: 0,
                ..
            }
        )
    };
    talk.opens(&tunnel(Course::Local, here, there));
    let _ = go(here).read(&mut [0]);
    let state = format!("{:?}", talk.until(troubled));
    let words = format!("Nobody answers at db.inside:{there} there");
    assert!(state.contains(&words), "{state}");
    talk.opens(&tunnel(Course::Remote, here, there));
    let _ = go(there).read(&mut [0]);
    let state = format!("{:?}", talk.until(troubled));
    let words = format!("Nobody answers at 127.0.0.1:{here} on this computer");
    assert!(state.contains(&words), "{state}");
}

#[test]
fn it_comes_back_after_a_loss() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (one, two, service) = (free(), free(), echo());
    let local = tunnel(Course::Local, one, service);
    let remote = Tunnel {
        id: 2,
        ..tunnel(Course::Remote, service, two)
    };
    talk.session.tunnels().set(vec![local, remote]);
    let changes = talk.session.tunnels().changes();
    let both_work = || {
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            let all = changes.try_recv().unwrap_or_default();
            let works =
                |(_, state): &(u64, TunnelState)| matches!(state, TunnelState::Works { .. });
            if all.len() == 2 && all.iter().all(works) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("they do not work");
    };
    both_work();
    let mut open = go(one);
    open.write_all(b"hello").unwrap();
    open.read_exact(&mut [0; 5]).unwrap();
    server.hang_up();
    // Who was on the way is told.
    let rest = open.read(&mut [0; 5]);
    assert!(matches!(rest, Ok(0) | Err(_)), "{rest:?}");
    talk.comes_back();
    both_work();
    talks(go(one));
    talks(go(two));
}

#[test]
fn switching_off_frees_the_port() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (free(), echo());
    let one = tunnel(Course::Local, here, there);
    talk.opens(&one);
    let mut open = go(here);
    open.write_all(b"hello").unwrap();
    open.read_exact(&mut [0; 5]).unwrap();
    talk.session.tunnels().set(vec![Tunnel {
        is_on: false,
        ..one.clone()
    }]);
    talk.until(|state| *state == TunnelState::Off);
    assert!(matches!(open.read(&mut [0]), Ok(0) | Err(_)));
    drop(TcpListener::bind((Ipv4Addr::LOCALHOST, here)).unwrap());
    // And at once again, with another service.
    let other = Tunnel {
        there: End {
            host: "other".to_owned(),
            port: echo(),
        },
        ..one
    };
    talk.opens(&other);
    talks(go(here));
}

#[test]
fn a_port_that_was_just_opening_is_closed_again() {
    let server = Server::start(Rules::default());
    let talk = connect_patiently(&server, PATIENCE);
    server.rule(|rules| rules.opens_after = Duration::from_millis(500));
    let there = free();
    let one = tunnel(Course::Remote, echo(), there);
    talk.session.tunnels().set(vec![one.clone()]);
    talk.until(|state| *state == TunnelState::Waits);
    let start = Instant::now();
    while server.ways().is_empty() {
        assert!(start.elapsed() < PATIENCE, "nobody has asked");
        thread::sleep(Duration::from_millis(5));
    }
    // The user changes their mind before the server has said anything.
    talk.session.tunnels().set(vec![Tunnel {
        is_on: false,
        ..one
    }]);
    talk.until(|state| *state == TunnelState::Off);
    thread::sleep(Duration::from_millis(700));
    assert!(
        TcpStream::connect((Ipv4Addr::LOCALHOST, there)).is_err(),
        "{:?}",
        server.ways()
    );
}

#[test]
fn another_name_disturbs_nobody() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (free(), echo());
    let one = tunnel(Course::Local, here, there);
    talk.opens(&one);
    let mut open = go(here);
    open.write_all(b"hello").unwrap();
    open.read_exact(&mut [0; 5]).unwrap();
    talk.session.tunnels().set(vec![Tunnel {
        name: "Base".to_owned(),
        ..one
    }]);
    thread::sleep(Duration::from_millis(300));
    talks(open);
}

#[test]
fn an_uninvited_channel_is_refused() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (echo(), free());
    let one = tunnel(Course::Remote, here, there);
    talk.opens(&one);
    assert!(server.knocks(there.into()));
    assert!(!server.knocks(u32::from(there) + 1));
    talk.session.tunnels().set(Vec::new());
    let start = Instant::now();
    while server.knocks(there.into()) {
        assert!(start.elapsed() < PATIENCE, "the door is open still");
    }
}

#[test]
fn visitors_and_bytes_are_counted() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (free(), echo());
    talk.opens(&tunnel(Course::Local, here, there));
    let mut open = go(here);
    open.write_all(b"hello").unwrap();
    open.read_exact(&mut [0; 5]).unwrap();
    talk.until(|state| {
        matches!(
            state,
            TunnelState::Works {
                visitors: 1,
                bytes: 10,
                ..
            }
        )
    });
    drop(open);
    talk.until(|state| matches!(state, TunnelState::Works { visitors: 0, .. }));
}

#[test]
fn an_old_file_is_read() {
    let old: Options = serde_json::from_str("{}").unwrap();
    assert!(old.tunnels.list.is_empty() && !old.tunnels.starts);
    assert_eq!(serde_json::to_string(&old).unwrap(), "{}");
    let mut new = old;
    new.tunnels.starts = true;
    new.tunnels.list = vec![tunnel(Course::Dynamic, 1080, 0)];
    let text = serde_json::to_string(&new).unwrap();
    assert_eq!(serde_json::from_str::<Options>(&text).unwrap(), new);
}

#[test]
fn a_port_that_the_old_connection_still_holds_is_asked_for_again() {
    let server = Server::start(Rules::default());
    let talk = connect(&server);
    let (here, there) = (echo(), free());
    talk.opens(&tunnel(Course::Remote, here, there));
    server.stay_away(true);
    server.hang_up();
    // A server often needs minutes to see that a connection is lost.
    let start = Instant::now();
    let old = loop {
        if let Ok(old) = TcpListener::bind((Ipv4Addr::LOCALHOST, there)) {
            break old;
        }
        assert!(start.elapsed() < PATIENCE);
    };
    server.stay_away(false);
    talk.comes_back();
    talk.until(|state| *state == TunnelState::Failed(Obstacle::Forbidden(there)));
    drop(old);
    talk.until(|state| matches!(state, TunnelState::Works { .. }));
}

#[test]
fn a_proxy_says_that_the_server_forbids_it() {
    let server = Server::start(Rules {
        tunnels: false,
        ..Rules::default()
    });
    let talk = connect(&server);
    let here = free();
    talk.opens(&tunnel(Course::Dynamic, here, 0));
    let name = [&[3, 8][..], b"wiki.lan", &80_u16.to_be_bytes()].concat();
    assert_eq!(through_socks(here, &name).1, 2);
    let state = talk.until(|state| {
        matches!(
            state,
            TunnelState::Works {
                trouble: Some(_),
                ..
            }
        )
    });
    assert!(format!("{state:?}").contains("AllowTcpForwarding"));
}
