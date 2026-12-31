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
    let is_new = window.sees("go", cx);
    window.click(if is_new { "go" } else { "save" }, cx);
    window.let_time_pass(cx);
    assert!(!window.sees("session form", cx), "the dialog stayed");
    window.hosts(cx).hosts().last().unwrap().clone()
}

#[gpui_kit::test]
async fn kept_is_saved_and_connects(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = open(&before, cx).await;
    begin(&window, cx);
    window.types(&format!("127.0.0.1:{}", window.server.port), cx);
    window.click("go", cx);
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
    window.click("Ask me each time", cx);
    assert!(!window.sees("user", cx));
    assert_eq!(saved(&window, cx).address.to_string(), "web");
}

#[gpui_kit::test]
async fn this_user_needs_a_name(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    begin(&window, cx);
    window.types("db", cx);
    window.click("This user", cx);
    // Without a name that says nothing.
    window.click("go", cx);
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
    window.click("Saved credential", cx);
    // None is chosen yet.
    window.click("go", cx);
    assert!(window.sees("wrong field", cx));
    window.click("credential Work", cx);
    let host = saved(&window, cx);
    assert_eq!(host.credential, Some(id));
    assert_eq!(host.address.user, None);
    edit(&window, &host, cx);
    assert!(window.sees("credential Work", cx));
    assert_eq!(saved(&window, cx), host);
}

#[gpui_kit::test]
async fn a_credential_is_made_without_leaving(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = open(&before, cx).await;
    begin(&window, cx);
    window.types(&format!("127.0.0.1:{}", window.server.port), cx);
    window.click("Saved credential", cx);
    window.click("new credential", cx);
    window.until_seen("fresh name", cx);
    window.fill("fresh name", "Work", cx);
    window.fill("fresh user", "me", cx);
    // What was begun is not lost in silence.
    window.click("go", cx);
    assert!(window.sees("wrong field", cx));
    window.fill("fresh password", "right", cx);
    window.click("add credential", cx);
    window.until_seen("credential Work", cx);
    window.click("go", cx);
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
    window.click("part In the list", cx);
    window.fill("name", "mine", cx);
    window.click("part Connection", cx);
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
    window.click("Own", cx);
    window.fill("font size", "900", cx);
    window.click("part In the list", cx);
    window.click("go", cx);
    assert!(window.sees("font size", cx));
    assert!(window.sees("wrong field", cx));
    window.fill("font size", "15", cx);
    window.click("part Network", cx);
    window.fill("through", "me@", cx);
    window.click("part In the list", cx);
    window.click("go", cx);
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
            offers_root: false,
            keeps: None,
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
            marks: Some(false),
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
async fn not_kept_is_not_saved(cx: &mut TestAppContext) {
    let before = Before::new();
    let window = open(&before, cx).await;
    begin(&window, cx);
    window.types(&format!("me@127.0.0.1:{}", window.server.port), cx);
    window.click("part Terminal", cx);
    window.fill("command", "top", cx);
    window.click("keeps", cx);
    window.click("go", cx);
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.until("the command", cx, |_| window.server.commands() == ["top"]);
    assert_eq!(window.hosts(cx).hosts(), []);
}

#[gpui_kit::test]
async fn tab_goes_from_field_to_field(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    begin(&window, cx);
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
    assert!(inside("go", cx));
    let turn = |by: f32| ScrollDelta::Pixels(point(px(0.), px(by)));
    window.in_window(cx, |window, cx| {
        window.scroll("terminal picture", turn(-4000.), cx);
    });
    window.click("old servers", cx);
    window.in_window(cx, |window, cx| {
        window.scroll("old servers", turn(-4000.), cx);
    });
    assert!(inside("backspace", cx));
    window.in_window(cx, |window, cx| {
        window.scroll("backspace", turn(4000.), cx);
    });
    assert!(inside("terminal picture", cx));
}

/// Saved only: opening it would start the real one.
fn system(window: &Fixture, cx: &mut TestAppContext) -> Host {
    let mut host = Host::new("linux".to_owned(), "WSL".parse().unwrap());
    host.what = What::Wsl(Wsl::default());
    window.change(Change::Put(host.clone()), cx);
    edit(window, &host, cx);
    host
}

#[gpui_kit::test]
async fn a_system_of_this_computer_is_typed(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    system(&window, cx);
    window.fill("system", "Debian", cx);
    window.fill("system user", "root", cx);
    let host = saved(&window, cx);
    let What::Wsl(wsl) = &host.what else {
        panic!("not a system: {:?}", host.what);
    };
    let arguments = Program::wsl(wsl).args;
    assert!(arguments.iter().any(|it| it == "Debian"), "{arguments:?}");
}

#[gpui_kit::test]
async fn a_system_is_chosen_with_one_click(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    let found = ["Debian", "Ubuntu"].map(|name| {
        Program::wsl(&Wsl {
            system: Some(name.to_owned()),
            ..Wsl::default()
        })
    });
    window.in_window(cx, |_, cx| {
        window
            .view
            .update(cx, |view, cx| view.set_programs(found.to_vec(), cx));
    });
    system(&window, cx);
    assert!(!window.sees("system", cx));
    window.click("system Ubuntu", cx);
    let host = saved(&window, cx);
    let What::Wsl(wsl) = &host.what else {
        panic!("not a system: {:?}", host.what);
    };
    assert_eq!(wsl.system.as_deref(), Some("Ubuntu"));
}

#[gpui_kit::test]
async fn an_old_server_is_only_saved(cx: &mut TestAppContext) {
    let before = Before::new();
    let host = before.host("web-01", None);
    let window = open(&before, cx).await;
    edit(&window, &host, cx);
    assert!(!window.sees("go", cx) && !window.sees("keeps", cx));
    window.click("part In the list", cx);
    window.fill("name", "web-02", cx);
    assert_eq!(saved(&window, cx).name, "web-02");
    assert_eq!(window.count(cx), 0);
}

#[gpui_kit::test]
async fn the_picture_shows_the_colour(cx: &mut TestAppContext) {
    let window = open(&Before::new(), cx).await;
    begin(&window, cx);
    window.types("web", cx);
    window.click("part In the list", cx);
    assert!(window.sees("picture usual", cx));
    window.click("Rose", cx);
    assert!(window.sees("picture Rose", cx));
    window.click("Like the folder", cx);
    assert!(window.sees("picture usual", cx));
}
