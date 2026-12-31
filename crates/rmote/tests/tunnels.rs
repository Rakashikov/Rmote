//! Drives the real window with ports that lead through the connection.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::{
    io::{Read as _, Write as _},
    net::{Ipv4Addr, TcpListener, TcpStream},
};

use gpui_kit::TestAppContext;
use rmote_core::{Change, Course, Host, Tunnel, TunnelState};
use window::{Before, Fixture, prepare};

async fn open(cx: &mut TestAppContext) -> (Before, Host, Fixture) {
    prepare(cx);
    let before = Before::new();
    let host = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.greets = false));
    window.resize(1400., 1000., cx);
    window.go(&host, cx);
    (before, host, window)
}

fn free() -> u16 {
    loop {
        let port = rand::random_range(20_000..45_000);
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return port;
        }
    }
}

/// Answers everybody with one word.
fn service() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let _ = stream.unwrap().write_all(b"hello");
        }
    });
    port
}

fn says(port: u16) -> String {
    let mut said = String::new();
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let _ = stream.read_to_string(&mut said);
    said
}

impl Fixture {
    fn go(&self, host: &Host, cx: &mut TestAppContext) {
        self.in_window(cx, |window, cx| {
            self.view
                .update(cx, |view, cx| view.open_host(host.id, window, cx));
        });
        self.shells(1, cx);
    }

    fn shows(&self, cx: &mut TestAppContext) {
        self.keys("ctrl-shift-l", cx);
        self.until_seen("tunnels", cx);
        self.let_time_pass(cx);
    }

    fn put(&self, id: &'static str, text: &str, cx: &mut TestAppContext) {
        self.fill(id, text, cx);
    }

    fn kept(&self, host: &Host, cx: &mut TestAppContext) -> Vec<Tunnel> {
        let hosts = self.hosts(cx);
        hosts.host(host.id).unwrap().options.tunnels.list.clone()
    }

    fn way(&self, id: u64, cx: &mut TestAppContext) -> TunnelState {
        self.terminal(cx).read_with(cx, |terminal, cx| {
            let rmote::terminal::Source::Server(connection) = terminal.source() else {
                return TunnelState::Off;
            };
            connection.read(cx).way(id)
        })
    }

    fn works(&self, id: u64, cx: &mut TestAppContext) {
        self.until("the tunnel", cx, |cx| {
            matches!(self.way(id, cx), TunnelState::Works { .. })
        });
    }

    fn adds(&self, here: u16, there: u16, cx: &mut TestAppContext) {
        self.put("tunnel there", &there.to_string(), cx);
        self.put("tunnel here", &here.to_string(), cx);
        self.click("add tunnel", cx);
    }
}

#[gpui_kit::test]
async fn a_usual_one_is_added_in_one_step(cx: &mut TestAppContext) {
    let (_before, host, window) = open(cx).await;
    window.shows(cx);
    window.click("Redis", cx);
    // It looks for a port that is free.
    window.until("the tunnel", cx, |cx| {
        window.click("add tunnel", cx);
        !window.kept(&host, cx).is_empty()
    });
    let kept = window.kept(&host, cx);
    assert_eq!((&*kept[0].name, kept[0].there.port), ("Redis", 6379));
    assert!(kept[0].here.port >= 6379 && kept[0].is_on && !kept[0].is_shared);
    window.works(kept[0].id, cx);
}

#[gpui_kit::test]
async fn a_service_of_the_server_answers_here(cx: &mut TestAppContext) {
    let (_before, host, window) = open(cx).await;
    window.shows(cx);
    let (here, there) = (free(), service());
    window.adds(here, there, cx);
    window.works(1, cx);
    assert_eq!(says(here), "hello");
    window.click(("switch tunnel", 1_usize), cx);
    window.until("the end", cx, |cx| window.way(1, cx) == TunnelState::Off);
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, here)).is_err());
    window.click(("delete tunnel", 1_usize), cx);
    assert!(window.kept(&host, cx).is_empty());
}

#[gpui_kit::test]
async fn a_taken_port_offers_a_free_one(cx: &mut TestAppContext) {
    let (_before, host, window) = open(cx).await;
    let port = free();
    let _taken = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    window.shows(cx);
    window.adds(port, service(), cx);
    window.click(("use free port", 1_usize), cx);
    window.works(1, cx);
    let now = window.kept(&host, cx)[0].here.port;
    assert_ne!(now, port);
    assert_eq!(says(now), "hello");
}

#[gpui_kit::test]
async fn the_address_is_copied(cx: &mut TestAppContext) {
    let (_before, _host, window) = open(cx).await;
    window.shows(cx);
    let here = free();
    window.adds(here, service(), cx);
    window.works(1, cx);
    window.click(("copy tunnel", 1_usize), cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(format!("127.0.0.1:{here}")));
}

#[gpui_kit::test]
async fn an_open_door_is_warned_of(cx: &mut TestAppContext) {
    let (_before, _host, window) = open(cx).await;
    window.shows(cx);
    assert!(!window.sees("open door", cx));
    window.click("share tunnel", cx);
    window.until_seen("open door", cx);
    // Another kind begins behind a closed one.
    window.click("Browse through the server", cx);
    assert!(!window.sees("open door", cx));
}

#[gpui_kit::test]
async fn a_service_here_is_shown_there(cx: &mut TestAppContext) {
    let (_before, host, window) = open(cx).await;
    window.shows(cx);
    window.click("Show my service to the server", cx);
    let (here, there) = (service(), free());
    window.adds(here, there, cx);
    window.works(1, cx);
    assert_eq!(window.kept(&host, cx)[0].course, Course::Remote);
    assert_eq!(says(there), "hello");
}

#[gpui_kit::test]
async fn they_start_with_the_connection(cx: &mut TestAppContext) {
    let (before, host, window) = open(cx).await;
    window.shows(cx);
    let (here, there) = (free(), service());
    window.adds(here, there, cx);
    window.works(1, cx);
    for starts in [false, true] {
        if starts {
            window.shows(cx);
            window.click(("switch tunnel", 1_usize), cx);
            window.click("start tunnels", cx);
        }
        window.keys("escape", cx);
        window.let_time_pass(cx);
        // The port is free again.
        window.keys("ctrl-shift-w", cx);
        window.let_time_pass(cx);
        assert_eq!(window.count(cx), 0);
        window.until("the port", cx, |_| {
            TcpListener::bind((Ipv4Addr::LOCALHOST, here)).is_ok()
        });
        window.go(&host, cx);
        if starts {
            window.works(1, cx);
            assert_eq!(says(here), "hello");
        } else {
            assert_eq!(window.way(1, cx), TunnelState::Off);
        }
    }
    let written = before.hosts().read().unwrap();
    assert!(written.host(host.id).unwrap().options.tunnels.starts);
}

#[gpui_kit::test]
async fn a_change_of_the_server_leaves_them_on(cx: &mut TestAppContext) {
    let (_before, host, window) = open(cx).await;
    window.shows(cx);
    window.adds(free(), service(), cx);
    window.works(1, cx);
    let mut host = window.hosts(cx).host(host.id).unwrap().clone();
    host.name = "shop".to_owned();
    window.change(Change::Put(host), cx);
    window.let_time_pass(cx);
    assert!(matches!(window.way(1, cx), TunnelState::Works { .. }));
}

#[gpui_kit::test]
async fn a_server_not_in_the_list_keeps_them_for_now(cx: &mut TestAppContext) {
    prepare(cx);
    let window = Before::new().open(cx).await;
    window.befriend();
    window.resize(1400., 1000., cx);
    window.connect(cx);
    window.until("the shell", cx, |cx| {
        window.state(cx) == rmote::terminal::State::Runs
    });
    window.shows(cx);
    assert!(window.sees("tunnels for now", cx) && !window.sees("start tunnels", cx));
    let here = free();
    window.adds(here, service(), cx);
    window.works(1, cx);
    assert_eq!(says(here), "hello");
    // The window forgets nothing while the tab is open.
    window.keys("escape", cx);
    window.let_time_pass(cx);
    window.shows(cx);
    assert!(window.sees(("tunnel", 1_usize), cx));
}

#[gpui_kit::test]
async fn wrong_ports_are_named(cx: &mut TestAppContext) {
    let (_before, host, window) = open(cx).await;
    window.shows(cx);
    for wrong in ["", "0", "65536", "web"] {
        window.put("tunnel here", "5000", cx);
        window.put("tunnel there", wrong, cx);
        window.click("add tunnel", cx);
        assert!(window.sees("wrong tunnel", cx), "{wrong}");
    }
    window.put("tunnel there", "80", cx);
    window.put("tunnel host", "http://db", cx);
    window.click("add tunnel", cx);
    assert!(window.sees("wrong tunnel", cx));
    window.put("tunnel host", "db", cx);
    assert!(!window.sees("wrong tunnel", cx), "it is being corrected");
    let here = free();
    window.adds(here, 80, cx);
    window.adds(here, 81, cx);
    assert!(window.sees("wrong tunnel", cx), "the same port twice");
    assert_eq!(window.kept(&host, cx).len(), 1);
}

#[gpui_kit::test]
async fn two_tabs_of_a_server_share_them_after_a_restart(cx: &mut TestAppContext) {
    let (before, _host, window) = open(cx).await;
    window.shows(cx);
    let (here, there) = (free(), service());
    window.adds(here, there, cx);
    window.works(1, cx);
    window.click("start tunnels", cx);
    window.keys("escape", cx);
    window.let_time_pass(cx);
    window.keys("ctrl-shift-d", cx);
    window.until("both tabs", cx, |cx| window.count(cx) == 2);
    window.let_time_pass(cx);
    window.in_window(cx, |window, _| window.remove_window());
    drop(window);
    cx.update(|_| {});
    cx.run_until_parked();
    let window = before.open(cx).await;
    window.until_seen("not connected", cx);
    window.click("again", cx);
    window.works(1, cx);
    // The other one is connected as well, by the same connection.
    window.keys("ctrl-tab", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("not connected", cx));
    window.works(1, cx);
    assert_eq!(says(here), "hello");
}
