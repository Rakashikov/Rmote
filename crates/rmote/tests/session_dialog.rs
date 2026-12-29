//! Setting up a connection in the window.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ScrollDelta, TestAppContext, point, px, size};
use rmote_core::{
    Bookmark, Change, Color, Credential, Entry, Host, Options, Program, Proxy, ProxyKind, Scheme,
    SshOptions, TerminalOptions, Through, Way, What, With, Wsl,
};
use window::{Before, Fixture, prepare};

async fn open(before: &Before, cx: &mut TestAppContext) -> Fixture {
    prepare(cx);
    let window = before.open(cx).await;
    window.meet();
    window
}

fn begin(window: &Fixture, cx: &mut TestAppContext) {
    window.click("new connection", cx);
    window.until_seen("host", cx);
}

fn edit(window: &Fixture, host: &Host, cx: &mut TestAppContext) {
    window.right_click(("host", host.id), cx);
    window.click_label("Edit…", cx);
    window.until_seen("save", cx);
}

fn saved(window: &Fixture, cx: &mut TestAppContext) -> Host {
    window.click("save", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("save", cx), "the dialog stayed");
    window.hosts(cx).hosts().last().unwrap().clone()
}

#[gpui_kit::test]
async fn an_address_alone_is_enough(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = open(&before, cx).await;
    begin(&window, cx);
    window.types(&format!("127.0.0.1:{}", window.server.port), cx);
    window.click("save and connect", cx);
    window.until_seen("user name", cx);
    window.types("me", cx);
    window.keys("enter", cx);
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    let hosts = window.hosts(cx);
    let host = &hosts.hosts()[0];
    assert_eq!(host.name, "127.0.0.1");
    assert_eq!(host.address.user, None);
    assert_eq!(host.address.port, window.server.port);
}

#[gpui_kit::test]
async fn a_name_is_kept_only_with_the_tick(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    // Only a window in front tells its fields that they are left.
    window.in_window(cx, |window, _| window.activate_window());
    begin(&window, cx);
    window.types("me@web", cx);
    // Leaving the field takes it apart, and ticks the box.
    window.click("port", cx);
    window.until_seen("user", cx);
    window.click("specify user", cx);
    assert!(!window.sees("user", cx));
    assert_eq!(saved(&window, cx).address.to_string(), "web");
    begin(&window, cx);
    window.types("db", cx);
    window.click("specify user", cx);
    // A tick without a name says nothing.
    window.click("save", cx);
    assert!(window.sees("wrong field", cx));
    window.fill("user", "you", cx);
    saved(&window, cx);
    let hosts = window.hosts(cx);
    let addresses = hosts.hosts().iter().map(|host| host.address.to_string());
    assert!(addresses.collect::<Vec<_>>().contains(&"you@db".to_owned()));
}

#[gpui_kit::test]
async fn a_credential_is_chosen_and_seen_again(cx: &mut TestAppContext) {
    let before = Before::new();
    let one = Credential::new("Work".to_owned(), "me".to_owned(), With::Password);
    let id = one.id;
    before
        .vault
        .change(|rules| rules.put_credential(one))
        .unwrap();
    let window = open(&before, cx).await;
    begin(&window, cx);
    window.types("web", cx);
    window.click("specify user", cx);
    window.click("credentials", cx);
    window.click_label("Work (me)", cx);
    window.until_seen("credential", cx);
    let host = saved(&window, cx);
    assert_eq!(host.credential, Some(id));
    assert_eq!(host.address.user, None);
    edit(&window, &host, cx);
    assert!(window.sees("credential", cx));
    assert_eq!(saved(&window, cx), host);
}

#[gpui_kit::test]
async fn a_credential_is_made_without_leaving(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = open(&before, cx).await;
    begin(&window, cx);
    window.types(&format!("127.0.0.1:{}", window.server.port), cx);
    window.click("specify user", cx);
    window.click("credentials", cx);
    window.click_label("New credential…", cx);
    window.until_seen("fresh name", cx);
    window.fill("fresh name", "Work", cx);
    window.fill("fresh user", "me", cx);
    // What was begun is not lost in silence.
    window.click("save and connect", cx);
    assert!(window.sees("wrong field", cx));
    window.fill("fresh password", "right", cx);
    window.click("add credential", cx);
    window.until_seen("credential", cx);
    window.click("save and connect", cx);
    window.prompt(cx);
    let hosts = window.hosts(cx);
    let id = hosts.hosts()[0].credential.unwrap();
    let secret = before.vault.get(&Entry::Credential(id)).unwrap();
    assert!(secret.is_some());
}

#[gpui_kit::test]
async fn a_command_of_ssh_is_taken_apart(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    begin(&window, cx);
    window.types("ssh -p 2222 me@web", cx);
    assert_eq!(saved(&window, cx).address.to_string(), "me@web:2222");
}

#[gpui_kit::test]
async fn another_kind_keeps_what_was_typed(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    begin(&window, cx);
    window.types("web", cx);
    window.click("part Bookmark", cx);
    window.fill("name", "mine", cx);
    window.click("WSL", cx);
    window.until_seen("system", cx);
    assert!(!window.sees("host", cx));
    window.click("SFTP", cx);
    window.until_seen("host", cx);
    assert!(!window.sees("part Terminal", cx));
    let host = saved(&window, cx);
    assert_eq!((&*host.name, &*host.address.host), ("mine", "web"));
    assert_eq!(host.what, What::Sftp);
}

#[gpui_kit::test]
async fn a_mistake_opens_its_own_part(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    begin(&window, cx);
    window.types("web", cx);
    window.click("part Terminal", cx);
    window.fill("font size", "900", cx);
    window.click("part Bookmark", cx);
    window.click("save", cx);
    assert!(window.sees("font size", cx));
    assert!(window.sees("wrong field", cx));
    window.fill("font size", "15", cx);
    window.click("part Network", cx);
    window.fill("through", "me@", cx);
    window.click("part Bookmark", cx);
    window.click("save", cx);
    assert!(window.sees("through", cx));
    assert!(window.sees("wrong field", cx));
}

#[gpui_kit::test]
async fn a_change_brings_everything_back(cx: &mut TestAppContext) {
    let before = Before::new();
    let near = before.host("near", None);
    let mut host = before.host("web-01", Some("Production"));
    host.address = "me@web:2222".parse().unwrap();
    host.way = Way::Key("C:/keys/one".into());
    host.options = Options {
        ssh: SshOptions {
            compression: true,
            command: Some("top".to_owned()),
            stays_open: true,
            shows_files: true,
            follows_folder: true,
        },
        terminal: TerminalOptions {
            font: Some("Consolas".to_owned()),
            size: Some(15),
            colors: Some(Scheme::SolarizedDark),
            backspace_is_h: true,
            kind: "vt220".to_owned(),
            log: Some("C:/logs/web.txt".into()),
            paste_delay: Some(20),
            highlights: true,
        },
        bookmark: Bookmark {
            locks_title: true,
            color: Some(Color::Rose),
            note: "careful".to_owned(),
            tells_of_loss: true,
        },
        ..Options::default()
    };
    host.options.network.through = Some(Through::Host(near.id));
    host.options.network.proxy = Some(Proxy {
        kind: ProxyKind::Http,
        address: "us@proxy:3128".parse().unwrap(),
    });
    let mut system = Host::new("linux".to_owned(), "Debian".parse().unwrap());
    system.what = What::Wsl(Wsl {
        system: Some("Debian".to_owned()),
        user: Some("root".to_owned()),
        folder: Some("/srv".to_owned()),
        command: Some("htop".to_owned()),
    });
    let window = open(&before, cx).await;
    for host in [host, system] {
        window.change(Change::Put(host.clone()), cx);
        edit(&window, &host, cx);
        window.click("save", cx);
        window.let_time_pass(cx);
        assert!(!window.sees("save", cx), "the dialog stayed");
        assert_eq!(window.hosts(cx).host(host.id), Some(&host));
    }
}

#[gpui_kit::test]
async fn a_visit_without_saving_leaves_the_list_alone(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = open(&before, cx).await;
    begin(&window, cx);
    window.types(&format!("me@127.0.0.1:{}", window.server.port), cx);
    window.click("part Sign-in", cx);
    window.fill("command", "top", cx);
    window.click("only connect", cx);
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.until("the command", cx, |_| window.server.commands() == ["top"]);
    assert_eq!(window.hosts(cx).hosts(), []);
}

#[gpui_kit::test]
async fn a_visit_without_saving_goes_as_it_was_typed(cx: &mut TestAppContext) {
    let before = Before::new();
    let host = before.host("web-01", None);
    let window = open(&before, cx).await;
    edit(&window, &host, cx);
    window.click("part Sign-in", cx);
    window.fill("command", "top", cx);
    window.click("only connect", cx);
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.until("the command", cx, |_| window.server.commands() == ["top"]);
    window.let_time_pass(cx);
    window.until("the end of it", cx, |cx| {
        let terminal = window.terminal(cx);
        terminal.read_with(cx, |terminal, _| {
            matches!(terminal.state(), rmote::terminal::State::Ended { .. })
        })
    });
    // Also the next time: by now the list has noted the visit.
    window.keys("enter", cx);
    window.until("the command again", cx, |_| {
        window.server.commands() == ["top", "top"]
    });
    assert_eq!(window.hosts(cx).hosts(), [host]);
}

#[gpui_kit::test]
async fn tab_goes_from_field_to_field(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    begin(&window, cx);
    window.click("part Bookmark", cx);
    window.click("host", cx);
    window.types("web", cx);
    window.keys("tab", cx);
    window.keys("ctrl-a", cx);
    window.types("2222", cx);
    let host = saved(&window, cx);
    assert_eq!(host.address.to_string(), "web:2222");
}

#[gpui_kit::test]
async fn everything_is_in_reach_in_a_small_window(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    cx.simulate_window_resize(window.window, size(px(640.), px(400.)));
    begin(&window, cx);
    window.types("web", cx);
    window.click("part Terminal", cx);
    let inside = |id: &'static str, cx: &mut TestAppContext| {
        window.in_window(cx, |window, _| {
            let bounds = window.find(id).bounds();
            bounds.top() >= px(0.) && bounds.bottom() <= px(400.)
        })
    };
    // The buttons are always there, the rest comes by scrolling.
    assert!(inside("save", cx));
    let turn = |by: f32| ScrollDelta::Pixels(point(px(0.), px(by)));
    window.in_window(cx, |window, cx| {
        window.scroll("host", turn(-4000.), cx);
    });
    assert!(inside("backspace", cx));
    window.in_window(cx, |window, cx| {
        window.scroll("backspace", turn(4000.), cx);
    });
    assert!(inside("host", cx));
}

#[gpui_kit::test]
async fn a_system_of_this_computer_is_opened(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    begin(&window, cx);
    window.click("WSL", cx);
    window.until_seen("system", cx);
    window.fill("system", "Debian", cx);
    window.fill("system user", "root", cx);
    let host = saved(&window, cx);
    let What::Wsl(wsl) = &host.what else {
        panic!("not a system: {:?}", host.what);
    };
    assert_eq!(host.name, "Debian");
    let arguments = Program::wsl(wsl).args;
    assert!(arguments.iter().any(|it| it == "Debian"), "{arguments:?}");
}
