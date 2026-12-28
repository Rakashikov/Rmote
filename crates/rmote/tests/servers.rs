//! Drives the real window with a list of servers.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::fs;

use gpui_kit::{
    TestAppContext,
    component::WindowExt as _,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use rmote::{
    place::{Place, TabPlace, WindowPlace},
    theme,
};
use rmote_core::{Change, Entry, Host, Program, Store, Way};
use window::{Before, Fixture, prepare};

// The list and the tabs.

impl Fixture {
    fn open_host(&self, host: &Host, cx: &mut TestAppContext) {
        let (view, id) = (self.view.clone(), host.id);
        self.in_window(cx, |window, cx| {
            view.update(cx, |view, cx| view.open_host(id, window, cx));
        });
    }

    fn change(&self, change: Change, cx: &mut TestAppContext) {
        let library = self.view.read_with(cx, |view, _| view.library().clone());
        library.update(cx, |library, cx| library.change(change, cx));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
async fn a_server_has_one_tab(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", Some("Production"));
    let window = before.open(cx).await;
    window.befriend();
    window.open_host(&web, cx);
    window.prompt(cx);
    window.keys("ctrl-shift-n", cx);
    window.open_host(&web, cx);
    assert_eq!(window.count(cx), 1);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn only_a_server_that_let_the_user_in_is_recent(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.meet();
    window.open_host(&web, cx);
    window.until_seen("password", cx);
    assert_eq!(before.hosts().read().unwrap().recent(), []);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.until("the file", cx, |_| {
        !before.hosts().read().unwrap().recent().is_empty()
    });
    let hosts = before.hosts().read().unwrap();
    assert_eq!(hosts.recent()[0].host, Some(web.id));
}

#[gpui_kit::test]
async fn a_typed_address_goes_the_way_of_the_list(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    web.way = Way::Key(r"C:\nowhere\id".into());
    let put = Change::Put(web.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    let window = before.open(cx).await;
    window.meet();
    window.connect(cx);
    window.until_seen("not connected", cx);
    assert_eq!(window.server.offers(), [""; 0]);
}

#[gpui_kit::test]
async fn a_damaged_list_is_left_alone(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let file = before.files().join("hosts.json");
    fs::write(&file, "{ \"version\": 1, \"hosts\": [").unwrap();
    let window = before.open(cx).await;
    let library = window.view.read_with(cx, |view, _| view.library().clone());
    let problem = library.read_with(cx, |library, _| library.problem().cloned());
    let wanted =
        "The list of servers cannot be read: it is damaged. RMote leaves the file as it is.";
    assert_eq!(problem.unwrap(), wanted);
    window.change(Change::Put(web), cx);
    // Connecting does not need it.
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "{ \"version\": 1, \"hosts\": ["
    );
}

#[gpui_kit::test]
async fn a_change_is_seen_at_once_and_written(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    window.open_host(&web, cx);
    window.prompt(cx);
    // Another window adds one meanwhile.
    let other = before.host("web-02", None);
    web.name = "web-one".to_owned();
    window.change(Change::Put(web.clone()), cx);
    let library = window.view.read_with(cx, |view, _| view.library().clone());
    window.until("both", cx, |cx| {
        library.read_with(cx, |library, _| library.hosts().host(other.id).is_some())
    });
    let hosts = before.hosts().read().unwrap();
    assert_eq!(hosts.host(web.id).unwrap().name, "web-one");
    assert_eq!(hosts.hosts().len(), 2);
}

// The list beside the terminal.

fn two_folders(before: &Before) -> [Host; 3] {
    [
        before.host("web-01", Some("Production")),
        before.host("web-02", Some("Production")),
        before.host("db-test", Some("Staging")),
    ]
}

fn row(host: &Host) -> (&'static str, u64) {
    ("host", host.id)
}

#[gpui_kit::test]
async fn a_click_opens_a_server_and_comes_back_to_it(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let [web, ..] = two_folders(&before);
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
    window.click("start PowerShell", cx);
    assert_eq!(window.count(cx), 2);
    window.click(row(&web), cx);
    assert_eq!(window.count(cx), 2);
    window.command("echo again", cx);
    window.until_row("again", cx);
}

#[gpui_kit::test]
async fn a_click_wakes_a_connection_that_ended(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.click(row(&web), cx);
    window.until_seen("fingerprint", cx);
    window.click("cancel", cx);
    window.until_seen("not connected", cx);
    window.let_time_pass(cx);
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    assert_eq!(window.count(cx), 1);
}

#[gpui_kit::test]
async fn folders_close_and_open(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let [web, _, db] = two_folders(&before);
    let window = before.open(cx).await;
    window.click("folder Production", cx);
    assert!(!window.sees(row(&web), cx));
    assert!(window.sees(row(&db), cx));
    // Searching looks into closed ones, too.
    window.click("find host", cx);
    window.types("prod 01", cx);
    assert!(window.sees(row(&web), cx));
    assert!(!window.sees(row(&db), cx));
    assert!(!window.sees("folder Staging", cx));
    window.keys("escape", cx);
    assert!(!window.sees(row(&web), cx));
    window.click("folder Production", cx);
    assert!(window.sees(row(&web), cx));
}

#[gpui_kit::test]
async fn the_list_can_be_used_without_a_mouse(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let [web, ..] = two_folders(&before);
    let window = before.open(cx).await;
    window.befriend();
    window.click("find host", cx);
    // The first folder.
    window.keys("down left", cx);
    assert!(!window.sees(row(&web), cx));
    window.keys("right", cx);
    assert!(window.sees(row(&web), cx));
    window.keys("down left left", cx);
    assert!(!window.sees(row(&web), cx));
    window.types("web-01", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
    // The search is over.
    assert!(window.sees("folder Staging", cx));
}

#[gpui_kit::test]
async fn escape_goes_back_to_the_terminal(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let [web, ..] = two_folders(&before);
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    window.click("find host", cx);
    window.types("x", cx);
    assert!(window.sees("nothing found", cx));
    window.keys("escape escape", cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn one_more_tab_needs_no_second_sign_in(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    window.right_click(row(&web), cx);
    window.click_label("Open in New Tab", cx);
    window.until("two tabs", cx, |cx| window.count(cx) == 2);
    window.prompt(cx);
    assert_eq!(window.server.sign_ins(), 1);
}

#[gpui_kit::test]
async fn a_deleted_server_takes_its_password_along(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let entry = Entry::password(&web.address);
    before
        .vault
        .put(&entry, &"right".to_owned().into())
        .unwrap();
    let window = before.open(cx).await;
    window.meet();
    window.click(row(&web), cx);
    window.prompt(cx);
    window.right_click(row(&web), cx);
    window.click_label("Delete…", cx);
    window.until("the question", cx, |cx| {
        window.in_window(cx, |window, _| window.try_find_by_label("Delete").is_some())
    });
    window.presses("enter", cx);
    window.until("nothing", cx, |_| {
        before.vault.get(&entry).unwrap().is_none()
    });
    window.until("the file", cx, |_| {
        before.hosts().read().unwrap().hosts().is_empty()
    });
    window.let_time_pass(cx);
    // The tab goes on.
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn a_password_stays_while_another_server_needs_it(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    before.host("the same", None);
    let entry = Entry::password(&web.address);
    before
        .vault
        .put(&entry, &"right".to_owned().into())
        .unwrap();
    let window = before.open(cx).await;
    let library = window.view.read_with(cx, |view, _| view.library().clone());
    window.change(Change::Remove(web.id), cx);
    library.update(cx, |library, cx| library.forget(&web.address, cx));
    window.let_time_pass(cx);
    assert!(before.vault.get(&entry).unwrap().is_some());
}

#[gpui_kit::test]
async fn hundreds_of_servers_draw_only_what_is_seen(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = |ix: u32| {
        let name = format!("{ix} with a name that is much longer than the list is wide");
        Host::new(name, format!("me@10.0.0.{ix}").parse().unwrap())
    };
    let all: Vec<_> = (0..500).map(host).collect();
    let put = all.clone();
    before
        .hosts()
        .change(|hosts| {
            for host in put {
                hosts.apply(Change::Put(host));
            }
        })
        .unwrap();
    let window = before.open(cx).await;
    assert!(window.sees(row(&all[0]), cx));
    assert!(!window.sees(row(&all[499]), cx));
    let sidebar = window.in_window(cx, |window, _| window.find("sidebar").bounds());
    let first = window.in_window(cx, |window, _| window.find(row(&all[0])).bounds());
    assert!(first.right() <= sidebar.right(), "{first:?} in {sidebar:?}");
    window.click("find host", cx);
    window.keys("up", cx);
    for _ in 0..40 {
        window.keys("down", cx);
    }
    assert!(window.sees(row(&all[39]), cx));
    assert!(!window.sees(row(&all[0]), cx));
}

#[gpui_kit::test]
async fn a_small_window_has_room_for_everything(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    let small = theme::window_least();
    cx.simulate_window_resize(window.window, small);
    window.let_time_pass(cx);
    window.in_window(cx, |window, _| {
        for id in ["search", "terminal", "toolbar"] {
            let bounds = window.find(id).bounds();
            assert!(bounds.right() <= small.width, "{id}: {bounds:?}");
        }
        let reconnect = window.find("reconnect").bounds();
        assert!(reconnect.right() <= window.find("search").bounds().left());
        assert!(window.find("terminal").bounds().size.width > small.width / 2.);
    });
}

#[gpui_kit::test]
async fn an_empty_list_helps_to_begin(cx: &mut TestAppContext) {
    prepare(cx);
    let window = Before::new().open(cx).await;
    assert!(window.sees("no servers", cx));
    window.click("add first", cx);
    window.until_seen("host", cx);
}

#[gpui_kit::test]
async fn reconnect_begins_anew(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    window.click("reconnect", cx);
    window.until("a second sign-in", cx, |_| window.server.sign_ins() == 2);
    window.prompt(cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

// The dialog.

#[gpui_kit::test]
async fn a_new_server_is_saved_and_opened(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    window.meet();
    window.click("new connection", cx);
    window.until_seen("host", cx);
    window.types("web-01", cx);
    window.fill("folder", "Production", cx);
    window.fill("host", &format!("me@127.0.0.1:{}", window.server.port), cx);
    window.click("Password", cx);
    window.fill("host password", "right", cx);
    window.click("remember", cx);
    window.click("host password", cx);
    window.presses("enter", cx);
    window.prompt(cx);
    window.let_time_pass(cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
    window.until("the file", cx, |_| {
        !before.hosts().read().unwrap().hosts().is_empty()
    });
    let hosts = before.hosts().read().unwrap();
    let host = &hosts.hosts()[0];
    assert_eq!(host.name, "web-01");
    assert_eq!(host.folder.as_deref(), Some("Production"));
    let address = format!("me@127.0.0.1:{}", window.server.port);
    assert_eq!(host.address.to_string(), address);
    assert_eq!(host.way, Way::Password);
    let entry = Entry::password(&host.address);
    window.until("the password", cx, |_| {
        before.vault.get(&entry).unwrap().is_some()
    });
    let text = fs::read_to_string(before.files().join("hosts.json")).unwrap();
    assert!(!text.contains("right"), "{text}");
}

#[gpui_kit::test]
async fn a_wrong_field_is_named_and_the_dialog_stays(cx: &mut TestAppContext) {
    prepare(cx);
    let window = Before::new().open(cx).await;
    window.click("new connection", cx);
    window.until_seen("host", cx);
    window.presses("enter", cx);
    assert!(window.sees("wrong field", cx));
    window.fill("host", "web", cx);
    assert!(!window.sees("wrong field", cx));
    window.fill("port", "70000", cx);
    window.presses("enter", cx);
    assert!(window.sees("wrong field", cx));
    window.fill("port", "22", cx);
    window.click("Key", cx);
    window.click("host", cx);
    window.presses("enter", cx);
    assert!(window.sees("wrong field", cx));
    window.keys("escape", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("host", cx));
    assert_eq!(window.hosts(cx).hosts(), []);
    assert_eq!(window.count(cx), 0);
}

#[gpui_kit::test]
async fn another_address_does_not_get_the_old_password(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let entry = Entry::password(&web.address);
    before
        .vault
        .put(&entry, &"right".to_owned().into())
        .unwrap();
    let window = before.open(cx).await;
    window.right_click(row(&web), cx);
    window.click_label("Edit…", cx);
    window.until_seen("host", cx);
    window.fill("name", "db-01", cx);
    window.fill("user", "you", cx);
    window.presses("enter", cx);
    window.until("nothing", cx, |_| {
        before.vault.get(&entry).unwrap().is_none()
    });
    let hosts = window.hosts(cx);
    let host = hosts.host(web.id).unwrap();
    assert_eq!((&*host.name, hosts.hosts().len()), ("db-01", 1));
    assert_eq!(host.address.user.as_deref(), Some("you"));
    assert_eq!(window.count(cx), 0);
}

#[gpui_kit::test]
async fn a_password_is_remembered_from_the_question(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    window.meet();
    window.connect(cx);
    window.until_seen("password", cx);
    window.click("remember", cx);
    window.click("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    window.keys("ctrl-shift-w", cx);
    window.connect(cx);
    window.prompt(cx);
    // Without the tick the wrong one is forgotten.
    window
        .server
        .rule(|rules| rules.password = Some("new".to_owned()));
    window.keys("ctrl-shift-w", cx);
    window.connect(cx);
    window.until_seen("not right", cx);
    window.types("new", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    let entry = Entry::password(
        &format!("me@127.0.0.1:{}", window.server.port)
            .parse()
            .unwrap(),
    );
    window.until("nothing", cx, |_| {
        before.vault.get(&entry).unwrap().is_none()
    });
}

#[gpui_kit::test]
async fn a_folder_is_renamed(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let [web, ..] = two_folders(&before);
    let window = before.open(cx).await;
    window.right_click("folder Production", cx);
    window.click_label("Rename…", cx);
    window.until_seen("folder name", cx);
    window.types("Live", cx);
    window.presses("enter", cx);
    assert_eq!(
        window.hosts(cx).host(web.id).unwrap().folder.as_deref(),
        Some("Live")
    );
    assert!(window.sees("folder Live", cx));
}

// The start page.

#[gpui_kit::test]
async fn a_visit_can_be_repeated_and_saved(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    assert!(!window.sees(("recent", 0_usize), cx));
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.keys("ctrl-shift-w", cx);
    // A visit alone does not put it in the list.
    assert_eq!(window.hosts(cx).hosts(), []);
    window.click(("recent", 0_usize), cx);
    window.prompt(cx);
    window.keys("ctrl-shift-w", cx);
    window.right_click(("recent", 0_usize), cx);
    window.click_label("Save to the List…", cx);
    window.until_seen("host", cx);
    window.presses("enter", cx);
    window.prompt(cx);
    let hosts = window.hosts(cx);
    assert_eq!(hosts.hosts()[0].name, "127.0.0.1");
    assert_eq!(hosts.hosts()[0].address.port, window.server.port);
}

// The palette.

#[gpui_kit::test]
async fn the_palette_finds_servers_and_commands(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let [web, ..] = two_folders(&before);
    let window = before.open(cx).await;
    window.befriend();
    window.click("find host", cx);
    window.keys("ctrl-k", cx);
    window.types("prod web-01", cx);
    window.keys("enter", cx);
    window.prompt(cx);
    assert_eq!(window.view.read_with(cx, |view, _| view.count()), 1);
    window.let_time_pass(cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
    // From the terminal, and back to it.
    window.keys("ctrl-shift-k", cx);
    window.types("dupl", cx);
    // Once for the text, once for the palette.
    window.keys("escape escape", cx);
    window.let_time_pass(cx);
    window.command("echo there", cx);
    window.until_row("there", cx);
    window.keys("ctrl-shift-k", cx);
    window.types("dupl", cx);
    window.keys("enter", cx);
    window.until("two tabs", cx, |cx| window.count(cx) == 2);
    window.keys("ctrl-shift-k", cx);
    window.types("find in", cx);
    window.keys("enter", cx);
    window.types("no such text", cx);
    window.until_seen("nothing-found", cx);
    let _ = web;
}

#[gpui_kit::test]
async fn ctrl_k_belongs_to_the_program_in_a_terminal(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    window.keys("ctrl-k", cx);
    let has_dialog = window.in_window(cx, |window, cx| window.has_active_dialog(cx));
    assert!(!has_dialog);
    window.keys("ctrl-shift-k", cx);
    let has_dialog = window.in_window(cx, |window, cx| window.has_active_dialog(cx));
    assert!(has_dialog);
}

// The next start.

impl Fixture {
    fn close(self, cx: &mut TestAppContext) {
        self.in_window(cx, |window, _| window.remove_window());
        drop(self);
        // What nobody holds any more is let go after an update.
        cx.update(|_| {});
        cx.run_until_parked();
    }
}

fn place(before: &Before) -> Place {
    let store = Store::<Place>::new(before.files().join("session.json"));
    store.read().unwrap()
}

#[gpui_kit::test]
async fn the_tabs_come_back_and_wait(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let [web, ..] = two_folders(&before);
    let window = before.open(cx).await;
    window.befriend();
    window.click("start PowerShell", cx);
    window.click(row(&web), cx);
    window.prompt(cx);
    window.command("echo secret words", cx);
    window.until_row("secret words", cx);
    window.keys("ctrl-shift-n", cx);
    let other = format!("me@localhost:{}", window.server.port);
    window.types(&other, cx);
    window.keys("enter", cx);
    window.until_seen("fingerprint", cx);
    window.click("cancel", cx);
    window.let_time_pass(cx);
    window.keys("ctrl-tab ctrl-tab", cx);
    window.click("folder Staging", cx);
    window.close(cx);
    let kept = place(&before);
    let tabs = [
        TabPlace::Shell(Program::powershell()),
        TabPlace::Host(web.id),
        TabPlace::Address(other.parse().unwrap()),
    ];
    assert_eq!((kept.tabs.as_slice(), kept.active), (&tabs[..], 1));
    let text = fs::read_to_string(before.files().join("session.json")).unwrap();
    assert!(!text.contains("secret words"), "{text}");

    let connections = before.server.connections();
    let window = before.open(cx).await;
    assert_eq!(window.count(cx), 3);
    assert!(window.sees("not connected", cx));
    assert!(window.sees("folder Staging", cx));
    window.let_time_pass(cx);
    assert_eq!(before.server.connections(), connections);
    window.keys("enter", cx);
    window.prompt(cx);
    window.command("echo here", cx);
    window.until_row("here", cx);
}

#[gpui_kit::test]
async fn a_click_in_the_list_wakes_a_tab(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let [web, _, db] = two_folders(&before);
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    window.click(row(&db), cx);
    window.prompt(cx);
    window.close(cx);
    // One of them is not in the list any more.
    let remove = Change::Remove(db.id);
    before.hosts().change(|hosts| hosts.apply(remove)).unwrap();
    let window = before.open(cx).await;
    assert_eq!(window.count(cx), 1);
    window.click(row(&web), cx);
    window.prompt(cx);
    assert_eq!(window.count(cx), 1);
}

#[gpui_kit::test]
async fn without_tabs_it_begins_with_the_start_page(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    fs::create_dir_all(before.files()).unwrap();
    fs::write(before.files().join("session.json"), "damaged").unwrap();
    let window = before.open(cx).await;
    assert_eq!(window.count(cx), 0);
    assert!(window.sees("address", cx));
    window.click("start PowerShell", cx);
    window.close(cx);
    assert_eq!(place(&before).tabs.len(), 1);
}

#[gpui_kit::test]
async fn it_remembers_also_when_it_does_not_end_well(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    window.click("start PowerShell", cx);
    cx.simulate_window_resize(window.window, theme::window_least());
    window.until("the file", cx, |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        let kept = place(&before);
        let width = kept.window.map(|window| window.width);
        kept.tabs.len() == 1 && width == Some(f32::from(theme::window_least().width))
    });
}

#[gpui_kit::test]
async fn a_window_of_a_screen_that_is_gone_comes_to_the_middle(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let place = |x| WindowPlace {
            x,
            y: 10.,
            width: 700.,
            height: 500.,
            is_maximized: false,
        };
        let (bounds, _) = theme::window_bounds(Some(place(20.)), cx);
        assert_eq!(WindowPlace::from(bounds), place(20.));
        let (bounds, _) = theme::window_bounds(Some(place(90_000.)), cx);
        let (middle, _) = theme::window_bounds(None, cx);
        assert_eq!(WindowPlace::from(bounds), WindowPlace::from(middle));
    });
}

// A server that is edited while it has a tab.

#[gpui_kit::test]
async fn a_mended_address_is_used_by_its_tab(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    let right = std::mem::replace(&mut web.address, "me@127.0.0.1:1".parse().unwrap());
    let put = Change::Put(web.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.until_seen("not connected", cx);
    web.address = right;
    window.change(Change::Put(web.clone()), cx);
    window.click(row(&web), cx);
    window.prompt(cx);
    assert_eq!(window.count(cx), 1);
}

#[gpui_kit::test]
async fn a_mended_way_is_used_by_its_tab(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    web.way = Way::Key(r"C:\nowhere\id".into());
    let put = Change::Put(web.clone());
    before.hosts().change(|hosts| hosts.apply(put)).unwrap();
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.until_seen("not connected", cx);
    web.way = Way::Any;
    window.change(Change::Put(web.clone()), cx);
    window.click("again", cx);
    window.prompt(cx);
}

#[gpui_kit::test]
async fn a_tab_that_works_stays_where_it_is_and_says_so(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    // Now the name belongs to another machine.
    web.address = "me@127.0.0.1:1".parse().unwrap();
    window.change(Change::Put(web.clone()), cx);
    window.command("echo still here", cx);
    window.until_row("still here", cx);
    let name = window.view.read_with(cx, |view, cx| view.name(cx).unwrap());
    assert_eq!(name, "127.0.0.1");
    window.click(row(&web), cx);
    window.until_seen("not connected", cx);
    assert_eq!(window.count(cx), 2);
}

#[gpui_kit::test]
async fn a_new_way_counts_from_the_next_connection(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    window.click(row(&web), cx);
    window.prompt(cx);
    web.way = Way::Password;
    window.change(Change::Put(web.clone()), cx);
    window.command("echo still here", cx);
    window.until_row("still here", cx);
    window.click("reconnect", cx);
    window.until_seen("password", cx);
}

// What is typed into a dialog.

#[gpui_kit::test]
async fn a_question_does_not_come_between_a_dialog_and_its_keys(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    let window = before.open(cx).await;
    window.meet();
    // Before the server has had time to ask.
    let (view, id) = (window.view.clone(), web.id);
    window.in_window(cx, |window, cx| {
        view.update(cx, |view, cx| view.open_host(id, window, cx));
        window.click("new connection", cx);
    });
    window.until_seen("name", cx);
    window.until("the question", cx, |cx| {
        window
            .view
            .read_with(cx, |view, cx| view.waits_for_the_user(0, cx))
    });
    window.let_time_pass(cx);
    assert!(!window.sees("password", cx));
    window.types("web-02", cx);
    window.let_time_pass(cx);
    window.keys("escape", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("name", cx));
    assert_eq!(window.server.offers(), [""; 0]);
    // It is still there for whoever wants to answer.
    assert!(!window.sees("connection lost", cx));
    window.click("sign in", cx);
    window.until_seen("password", cx);
    window.types("right", cx);
    window.keys("enter", cx);
    window.prompt(cx);
}

#[gpui_kit::test]
async fn a_server_saved_at_the_last_moment_is_there(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    let host = Host::new("web-01".to_owned(), "me@web".parse().unwrap());
    let Fixture { window, view, .. } = window;
    let changes = [Change::Put(host.clone()), Change::Remove(1)];
    cx.update(|cx| {
        window
            .update(cx, |_, window, cx| {
                let library = view.read(cx).library().clone();
                library.update(cx, |library, cx| {
                    for change in changes {
                        library.change(change, cx);
                    }
                });
                window.remove_window();
            })
            .unwrap();
        // The program ends before anything else gets its turn.
        drop(view);
    });
    let hosts = before.hosts().read().unwrap();
    assert_eq!(hosts.hosts(), [host]);
}
