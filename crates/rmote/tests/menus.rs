//! The menus and the bar with buttons.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use gpui_kit::test::TestQueryExt as _;
use gpui_kit::{Action, MenuItem, TestAppContext, test::TestWindowExt as _};
use rmote::terminal::State;
use rmote::{actions, settings};
use rmote_core::{Status, What};
use server::sftp::Tree;
use window::{Before, Fixture, prepare};

impl Fixture {
    /// Every entry that can be used now.
    fn entries(&self, cx: &mut TestAppContext) -> Vec<(String, Box<dyn Action>)> {
        let reach = self.view.read_with(cx, |view, _| view.reach());
        let menus = actions::menus(&reach).into_iter();
        let items = menus.flat_map(|menu| menu.items);
        let entries = items.filter_map(|item| match item {
            MenuItem::Action {
                name,
                action,
                disabled: false,
                ..
            } => Some((name.to_string(), action)),
            _ => None,
        });
        entries.collect()
    }

    fn offers(&self, name: &str, cx: &mut TestAppContext) -> bool {
        self.entries(cx).iter().any(|(entry, _)| entry == name)
    }

    fn acts(&self, action: impl Action, cx: &mut TestAppContext) {
        self.in_window(cx, |window, cx| {
            window.dispatch_action(Box::new(action), cx)
        });
        self.let_time_pass(cx);
    }
}

async fn connected(cx: &mut TestAppContext) -> Fixture {
    prepare(cx);
    let before = Before::new();
    let tree = Tree::default();
    tree.file("/home/me/notes.txt", "12345");
    before.server.rule(|rules| rules.files = Some(tree));
    let window = before.open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window.until("the file", cx, |cx| {
        window.sees("file notes.txt".to_owned(), cx)
    });
    window
}

#[gpui_kit::test]
async fn every_menu_entry_does_something(cx: &mut TestAppContext) {
    let window = connected(cx).await;
    window.click("file notes.txt".to_owned(), cx);
    let entries = window.entries(cx);
    let has = |name: &str| entries.iter().any(|(entry, _)| entry == name);
    for name in ["Disconnect", "Download", "Copy", "About RMote"] {
        assert!(has(name), "{name}");
    }
    assert!(!has("Connect"), "it is connected");
    for (name, action) in entries {
        let is_heard = window.in_window(cx, |window, cx| window.is_action_available(&*action, cx));
        assert!(is_heard, "{name}");
    }
}

#[gpui_kit::test]
async fn an_entry_without_a_use_is_grey(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    for name in ["Disconnect", "Copy", "Upload Files…", "Close Tab", "Files"] {
        assert!(!window.offers(name, cx), "{name}");
    }
    assert!(window.offers("New Connection…", cx));
}

#[gpui_kit::test]
async fn disconnect_keeps_the_tab(cx: &mut TestAppContext) {
    let window = connected(cx).await;
    window.click("disconnect", cx);
    window.until("the end", cx, |cx| {
        let status = window.view.read_with(cx, |view, cx| view.status(cx));
        matches!(status, Some(Status::Closed))
    });
    assert_eq!(window.count(cx), 1);
    assert!(window.offers("Connect", cx) && !window.offers("Disconnect", cx));
    window.let_time_pass(cx);
    assert_eq!(
        window.view.read_with(cx, |view, cx| view.status(cx)),
        Some(Status::Closed),
        "it stays away"
    );
    window.acts(actions::Connect, cx);
    window.until("the shell", cx, |cx| window.state(cx) == State::Runs);
}

#[gpui_kit::test]
async fn the_first_button_opens_a_server(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    before.host("web-01", None);
    let window = before.open(cx).await;
    window.click("servers", cx);
    window.click(("server in list", 0_usize), cx);
    assert_eq!(window.count(cx), 1);
}

#[gpui_kit::test]
async fn the_list_of_servers_finds_and_begins_with_what_is_connected(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    before.host("web-01", None);
    before.host("db-main", Some("Production"));
    let window = before.open(cx).await;
    window.befriend();
    window.click("servers", cx);
    window.until_seen("server list", cx);
    window.fill("find server", "db", cx);
    window.keys("enter", cx);
    window.shells(1, cx);
    window.until("the end of the list", cx, |cx| {
        !window.sees("server list", cx)
    });
    let name = window.view.read_with(cx, |view, cx| view.name(cx)).unwrap();
    assert_eq!(name.as_ref(), "db-main");
    // Now it stands above the others, and Enter goes there.
    window.click("servers", cx);
    window.let_time_pass(cx);
    window.keys("enter", cx);
    assert_eq!(window.count(cx), 1, "its tab came into sight");
    window.click("servers", cx);
    window.let_time_pass(cx);
    window.keys("down enter", cx);
    assert_eq!(window.count(cx), 2, "web-01 is the next one");
    window.click("servers", cx);
    window.let_time_pass(cx);
    window.keys("escape", cx);
    window.let_time_pass(cx);
    assert!(!window.sees("server list", cx));
}

#[gpui_kit::test]
async fn a_server_has_its_tools_in_its_menu(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    let has = |label: &str, cx: &mut TestAppContext| {
        window.in_window(cx, |window, _| window.try_find_by_label(label).is_some())
    };
    window.right_click(("host", host.id), cx);
    assert!(!has("Show Its Tab", cx) && !has("Statistics…", cx) && !has("Reconnect", cx));
    // They can be prepared before anybody connects.
    window.click_label("Tunnels…", cx);
    window.until_seen("tunnels", cx);
    window.let_time_pass(cx);
    window.fill("tunnel there", "5432", cx);
    window.fill("tunnel here", "45432", cx);
    window.click("add tunnel", cx);
    let tunnels = |cx: &mut TestAppContext| {
        let hosts = window.hosts(cx);
        hosts.host(host.id).unwrap().options.tunnels.list.clone()
    };
    assert_eq!(tunnels(cx)[0].here.port, 45432);
    assert_eq!(window.count(cx), 0, "nothing was opened");
    window.keys("escape", cx);
    window.let_time_pass(cx);
    window.click(("host", host.id), cx);
    window.prompt(cx);
    window.right_click(("host", host.id), cx);
    assert!(has("Show Its Tab", cx) && has("Statistics…", cx));
    window.keys("escape", cx);
    // In a small window the toolbar has no words, so only the menu says this.
    window.resize(860., 800., cx);
    window.right_click(("host", host.id), cx);
    window.click_label("Disconnect", cx);
    window.until("the end", cx, |cx| {
        let status = window.view.read_with(cx, |view, cx| view.status(cx));
        matches!(status, Some(Status::Closed))
    });
}

#[gpui_kit::test]
async fn the_servers_panel_hides(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    assert!(window.sees("sidebar", cx));
    window.acts(actions::ToggleServers, cx);
    assert!(!window.sees("sidebar", cx));
    window.acts(actions::ToggleServers, cx);
    assert!(window.sees("sidebar", cx));
}

#[gpui_kit::test]
async fn the_edges_hide_both_sides(cx: &mut TestAppContext) {
    let window = connected(cx).await;
    let width = |cx: &mut TestAppContext| {
        window.in_window(cx, |window, _| window.find("terminal").bounds().size.width)
    };
    let before = width(cx);
    window.click("toggle servers", cx);
    assert!(!window.sees("sidebar", cx) && window.sees("files", cx));
    let wider = width(cx);
    assert!(wider > before);
    window.click("toggle files", cx);
    assert!(!window.sees("files", cx));
    assert!(width(cx) > wider);
    // The keys are in the terminal again.
    window.command("echo here", cx);
    window.until_row("here", cx);
    // Both were away already, so they come.
    window.click("only the middle", cx);
    assert!(window.sees("files", cx) && window.sees("sidebar", cx));
}

#[gpui_kit::test]
async fn both_sides_come_back_as_they_were(cx: &mut TestAppContext) {
    let window = connected(cx).await;
    window.click("toggle servers", cx);
    window.keys("ctrl-shift-m", cx);
    assert!(!window.sees("files", cx) && !window.sees("sidebar", cx));
    window.keys("ctrl-shift-m", cx);
    assert!(window.sees("files", cx) && !window.sees("sidebar", cx));
}

#[gpui_kit::test]
async fn a_page_without_files_has_one_edge(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    assert!(window.sees("toggle servers", cx));
    assert!(!window.sees("toggle files", cx));
}

#[gpui_kit::test]
async fn larger_text_stops_at_its_end(cx: &mut TestAppContext) {
    let window = connected(cx).await;
    let letters = |cx: &mut TestAppContext| cx.update(|cx| settings::get(cx).letters);
    let before = letters(cx);
    window.acts(actions::LargerText, cx);
    assert_eq!(letters(cx), before + 1);
    for _ in 0..30 {
        window.in_window(cx, |window, cx| {
            window.dispatch_action(Box::new(actions::LargerText), cx);
        });
    }
    let most = letters(cx);
    window.acts(actions::LargerText, cx);
    assert_eq!(letters(cx), most);
    window.acts(actions::SmallerText, cx);
    assert_eq!(letters(cx), most - 1);
}

#[gpui_kit::test]
async fn closed_tabs_come_back(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    assert!(!window.sees("reopen tabs", cx));
    window.acts(actions::NewTab, cx);
    window.acts(actions::CloseTab, cx);
    assert_eq!(window.count(cx), 0);
    window.click("reopen tabs", cx);
    assert_eq!(window.count(cx), 1);
}

#[gpui_kit::test]
async fn files_of_a_server_open_without_its_terminal(cx: &mut TestAppContext) {
    let window = connected(cx).await;
    window.acts(actions::OpenFiles, cx);
    assert_eq!(window.count(cx), 2);
    window.until("both sides", cx, |cx| window.sees("fetch", cx));
    assert!(!window.offers("Select All", cx), "there is no terminal");
    // The list knows nothing of it.
    assert!(
        window
            .hosts(cx)
            .hosts()
            .iter()
            .all(|host| host.what != What::Sftp)
    );
}
