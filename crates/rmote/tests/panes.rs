//! Drives the real window with several terminals in a tab.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::time::Duration;

use gpui_kit::{Entity, TestAppContext, component::WindowExt as _, px};
use rmote::{
    actions::{CloseTab, OpenFiles, SplitDown, SplitRight, SplitRightWith},
    place::{Place, TabPlace},
    terminal::{Finished, Terminal, TerminalEvent},
};
use rmote_core::{Change, Store};
use window::{Before, Fixture, prepare};

impl Fixture {
    fn acts(&self, action: impl gpui_kit::Action, cx: &mut TestAppContext) {
        self.in_window(cx, |window, cx| {
            window.dispatch_action(Box::new(action), cx);
        });
        self.let_time_pass(cx);
    }
}

async fn open(cx: &mut TestAppContext) -> Fixture {
    prepare(cx);
    let window = Before::new().open(cx).await;
    window.befriend();
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.greets = false));
    window.resize(1600., 1000., cx);
    cx.run_until_parked();
    window.connect(cx);
    window.shells(1, cx);
    window
}

#[gpui_kit::test]
async fn a_split_shares_the_connection(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.keys("alt-shift-=", cx);
    window.shells(2, cx);
    assert_eq!(window.count(cx), 1, "it is still one tab");
    assert_eq!(window.server.sign_ins(), 1);
    assert_eq!(window.server.open_shells(), 2);
    // The new one has the keys.
    assert_eq!(window.pane(cx), 1);
    window.types("here", cx);
    window.until("the letters", cx, |cx| {
        window.text_of(1, cx).ends_with("$ here")
    });
    assert!(!window.text_of(0, cx).contains("here"));
    let sizes: Vec<_> = window
        .panes(cx)
        .iter()
        .map(|one| one.read_with(cx, |one, _| one.size().columns))
        .collect();
    assert!(sizes[0].abs_diff(sizes[1]) <= 1, "{sizes:?}");
}

#[gpui_kit::test]
async fn a_click_brings_the_keys(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.acts(SplitDown, cx);
    window.shells(2, cx);
    window.click(("pane head", 0_usize), cx);
    assert_eq!(window.pane(cx), 0);
    window.types("up", cx);
    window.until("the letters", cx, |cx| {
        window.text_of(0, cx).ends_with("$ up")
    });
    assert!(!window.text_of(1, cx).contains("up"));
}

#[gpui_kit::test]
async fn arrows_go_from_pane_to_pane(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.acts(SplitRight, cx);
    window.acts(SplitDown, cx);
    window.shells(3, cx);
    assert_eq!(window.pane(cx), 2);
    window.keys("ctrl-alt-up", cx);
    assert_eq!(window.pane(cx), 1);
    window.keys("ctrl-alt-left", cx);
    assert_eq!(window.pane(cx), 0);
    window.keys("ctrl-alt-left", cx);
    assert_eq!(window.pane(cx), 0);
    window.types("left", cx);
    window.until("the letters", cx, |cx| {
        window.text_of(0, cx).ends_with("$ left")
    });
}

#[gpui_kit::test]
async fn closing_panes_leaves_the_tab_until_the_last(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let first = window.terminal(cx);
    window.acts(SplitRight, cx);
    window.shells(2, cx);
    window.keys("ctrl-shift-w", cx);
    assert_eq!((window.count(cx), window.panes(cx).len()), (1, 1));
    assert_eq!(window.terminal(cx), first);
    window.until("the other shell to end", cx, |_| {
        window.server.open_shells() == 1
    });
    assert!(!window.sees(("pane head", 0_usize), cx), "it is alone");
    window.types("still", cx);
    window.until("the letters", cx, |cx| {
        window.text_of(0, cx).ends_with("$ still")
    });
    window.keys("ctrl-shift-w", cx);
    assert_eq!(window.count(cx), 0);
}

#[gpui_kit::test]
async fn a_tab_closes_with_all_its_panes(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.acts(SplitRight, cx);
    window.shells(2, cx);
    window.acts(CloseTab, cx);
    assert_eq!(window.count(cx), 0);
    window.until("no shell", cx, |_| window.server.open_shells() == 0);
}

#[gpui_kit::test]
async fn the_whole_tab_for_one_and_back(cx: &mut TestAppContext) {
    let window = open(cx).await;
    let columns = |cx: &mut TestAppContext| {
        window.in_window(cx, |_, _| {});
        let terminal = window.terminal(cx);
        terminal.read_with(cx, |terminal, _| terminal.size().columns)
    };
    let all = columns(cx);
    window.acts(SplitRight, cx);
    window.shells(2, cx);
    let half = columns(cx);
    assert!(half < all / 2 + 2);
    window.keys("ctrl-shift-enter", cx);
    assert!(columns(cx) + 4 >= all);
    assert_eq!(window.panes(cx).len(), 2, "the other one only hides");
    window.keys("ctrl-shift-enter", cx);
    assert_eq!(columns(cx), half);
    // Whoever goes to one that hides wants to see it.
    window.keys("ctrl-shift-enter", cx);
    window.keys("ctrl-alt-left", cx);
    assert_eq!((window.pane(cx), columns(cx)), (0, half));
}

#[gpui_kit::test]
async fn an_edge_can_be_moved_and_evened_out(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.acts(SplitRight, cx);
    window.shells(2, cx);
    let columns = |cx: &mut TestAppContext| -> Vec<u16> {
        window.in_window(cx, |_, _| {});
        let panes = window.panes(cx);
        let size = |one: &Entity<Terminal>| one.read_with(cx, |one, _| one.size().columns);
        panes.iter().map(size).collect()
    };
    let even = columns(cx);
    window.in_window(cx, |window, cx| {
        use gpui_kit::test::TestWindowExt as _;
        let edge = window.find(("pane edge", 0_usize)).bounds().center();
        let to = edge + gpui_kit::point(px(120.), px(0.));
        window.drag(edge, to, cx);
    });
    let moved = columns(cx);
    assert!(
        moved[0] > even[0] + 5 && moved[1] + 5 < even[1],
        "{moved:?}"
    );
    window.in_window(cx, |window, cx| {
        use gpui_kit::test::TestWindowExt as _;
        let edge = window.find(("pane edge", 0_usize)).bounds().center();
        for click_count in [1, 2] {
            let down = gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: edge,
                modifiers: gpui_kit::Modifiers::default(),
                click_count,
                first_mouse: false,
            };
            window.dispatch_event(gpui_kit::PlatformInput::MouseDown(down), cx);
            let up = gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: edge,
                modifiers: gpui_kit::Modifiers::default(),
                click_count,
            };
            window.dispatch_event(gpui_kit::PlatformInput::MouseUp(up), cx);
        }
    });
    assert_eq!(columns(cx), even);
}

#[gpui_kit::test]
async fn a_small_pane_cannot_be_split(cx: &mut TestAppContext) {
    let window = open(cx).await;
    for _ in 0..9 {
        window.acts(SplitDown, cx);
    }
    let count = window.panes(cx).len();
    assert!((2..=8).contains(&count), "{count}");
    let lines = |one: &Entity<Terminal>| one.read_with(cx, |one, _| one.size().lines);
    let least = window
        .view
        .read_with(cx, |view, _| view.terminals())
        .iter()
        .map(lines)
        .min();
    assert!(least >= Some(4), "{least:?}");
}

#[gpui_kit::test]
async fn eight_are_enough(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.resize(5000., 3000., cx);
    for _ in 0..5 {
        window.acts(SplitRight, cx);
        window.acts(SplitDown, cx);
    }
    let sizes: Vec<_> = window
        .panes(cx)
        .iter()
        .map(|one| one.read_with(cx, |one, _| one.size()))
        .collect();
    assert_eq!(window.panes(cx).len(), 8, "{sizes:?}");
}

#[gpui_kit::test]
async fn a_window_that_becomes_small_keeps_them(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.acts(SplitRight, cx);
    window.acts(SplitDown, cx);
    window.shells(3, cx);
    window.resize(300., 180., cx);
    window.in_window(cx, |_, _| {});
    for left in [2, 1] {
        window.keys("ctrl-shift-w", cx);
        assert_eq!(window.panes(cx).len(), left);
    }
}

#[gpui_kit::test]
async fn a_long_command_in_another_pane_tells_only_when_out_of_sight(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.in_window(cx, |window, _| window.activate_window());
    window.acts(SplitRight, cx);
    window.shells(2, cx);
    let first = window.panes(cx).remove(0);
    let ends = |cx: &mut TestAppContext| {
        let finished = Finished {
            command: "make".to_owned(),
            folder: None,
            code: Some(0),
            lasted: Duration::from_secs(20),
        };
        first.update(cx, |_, cx| cx.emit(TerminalEvent::Finished(finished)));
        window.in_window(cx, |window, cx| window.notifications(cx).len())
    };
    assert_eq!(ends(cx), 0, "it is beside the active one");
    window.keys("ctrl-shift-enter", cx);
    assert_eq!(ends(cx), 1, "the other one hides it");
}

#[gpui_kit::test]
async fn an_sftp_tab_has_no_panes(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.acts(OpenFiles, cx);
    assert_eq!(window.count(cx), 2);
    window.acts(SplitRight, cx);
    window.keys("alt-shift--", cx);
    assert_eq!(window.panes(cx).len(), 1);
}

fn place(before: &Before) -> Place {
    let store = Store::<Place>::new(before.files().join("session.json"));
    store.read().unwrap()
}

impl Fixture {
    fn close(self, cx: &mut TestAppContext) {
        self.in_window(cx, |window, _| window.remove_window());
        drop(self);
        // What nobody holds any more is let go after an update.
        cx.update(|_| {});
        cx.run_until_parked();
    }

    fn id_of(&self, name: &str, cx: &mut TestAppContext) -> u64 {
        let hosts = self.hosts(cx);
        let host = hosts.hosts().iter().find(|host| host.name == name);
        host.unwrap().id
    }

    fn columns(&self, cx: &mut TestAppContext) -> Vec<u16> {
        self.in_window(cx, |_, _| {});
        let panes = self.panes(cx);
        let size = |one: &Entity<Terminal>| one.read_with(cx, |one, _| one.size().columns);
        panes.iter().map(size).collect()
    }
}

/// Two servers of the list beside each other, the second one with the keys.
async fn two(cx: &mut TestAppContext) -> (Before, Fixture) {
    prepare(cx);
    let before = Before::new();
    let web = before.host("web-01", None);
    before.host("db-main", None);
    let window = before.open(cx).await;
    window.befriend();
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.greets = false));
    window.resize(1600., 1000., cx);
    window.view.update(cx, |_, _| ());
    window.in_window(cx, |inside, cx| {
        window
            .view
            .update(cx, |view, cx| view.open_host(web.id, inside, cx));
    });
    window.shells(1, cx);
    window.acts(SplitRightWith, cx);
    window.types("db-main", cx);
    window.let_time_pass(cx);
    window.keys("enter", cx);
    window.shells(2, cx);
    (before, window)
}

#[gpui_kit::test]
async fn another_server_opens_in_a_pane(cx: &mut TestAppContext) {
    let (_before, window) = two(cx).await;
    assert_eq!((window.count(cx), window.pane(cx)), (1, 1));
    assert_eq!(window.server.sign_ins(), 2, "it is another connection");
    let name = |cx: &mut TestAppContext| window.view.read_with(cx, |view, cx| view.name(cx));
    assert_eq!(name(cx).unwrap(), "db-main");
    window.keys("ctrl-alt-left", cx);
    assert_eq!(name(cx).unwrap(), "web-01");
}

#[gpui_kit::test]
async fn the_files_follow_the_active_pane(cx: &mut TestAppContext) {
    let (_before, window) = two(cx).await;
    let files = |cx: &mut TestAppContext| {
        let panel = window
            .view
            .read_with(cx, |view, cx| view.file_panel(cx).cloned());
        panel.unwrap().entity_id()
    };
    let second = files(cx);
    window.keys("ctrl-alt-left", cx);
    let first = files(cx);
    assert_ne!(first, second);
    window.keys("ctrl-alt-right", cx);
    assert_eq!(files(cx), second);
    // On one connection they share them.
    window.acts(SplitDown, cx);
    assert_eq!(files(cx), second);
}

#[gpui_kit::test]
async fn a_server_in_a_pane_is_found_in_the_list(cx: &mut TestAppContext) {
    let (_before, window) = two(cx).await;
    for (name, pane) in [("web-01", 0), ("db-main", 1), ("web-01", 0)] {
        let id = window.id_of(name, cx);
        window.in_window(cx, |inside, cx| {
            let open = |view: &mut rmote::workspace::Workspace, cx: &mut gpui_kit::Context<_>| {
                view.open_host(id, inside, cx);
            };
            window.view.update(cx, open);
        });
        assert_eq!((window.count(cx), window.pane(cx)), (1, pane), "{name}");
    }
}

#[gpui_kit::test]
async fn panes_come_back_after_a_start(cx: &mut TestAppContext) {
    let (before, window) = two(cx).await;
    window.acts(SplitDown, cx);
    window.shells(3, cx);
    window.keys("ctrl-alt-up", cx);
    window.keys("ctrl-shift-t", cx);
    window.keys("ctrl-shift-tab", cx);
    let sizes = window.columns(cx);
    window.close(cx);
    let kept = place(&before);
    assert_eq!(kept.tabs.len(), 2);
    assert_eq!(kept.splits.len(), 1);

    let connections = before.server.connections();
    let window = before.open(cx).await;
    window.resize(1600., 1000., cx);
    assert_eq!(window.count(cx), 2);
    assert_eq!((window.panes(cx).len(), window.pane(cx)), (3, 1));
    assert_eq!(window.columns(cx), sizes);
    window.let_time_pass(cx);
    assert_eq!(before.server.connections(), connections, "servers wait");
    // The two panes of this server come back together.
    window.keys("enter", cx);
    window.until("both", cx, |_| window.server.open_shells() == 2);
    assert_eq!(before.server.connections(), connections + 1);
}

#[gpui_kit::test]
async fn an_older_rmote_finds_the_active_pane(cx: &mut TestAppContext) {
    let (before, window) = two(cx).await;
    window.keys("ctrl-alt-left", cx);
    let web = window.id_of("web-01", cx);
    window.close(cx);
    assert_eq!(place(&before).tabs, [TabPlace::Host(web)]);
}

#[gpui_kit::test]
async fn a_broken_split_opens_as_a_tab(cx: &mut TestAppContext) {
    let (before, window) = two(cx).await;
    window.close(cx);
    let store = Store::<Place>::new(before.files().join("session.json"));
    let mut place = place(&before);
    for split in place.splits.values_mut() {
        split.panes.pop();
    }
    store.replace(&place).unwrap();
    let window = before.open(cx).await;
    assert_eq!((window.count(cx), window.panes(cx).len()), (1, 1));
}

#[gpui_kit::test]
async fn a_removed_server_leaves_the_others(cx: &mut TestAppContext) {
    let (before, window) = two(cx).await;
    window.acts(SplitDown, cx);
    let db = window.id_of("db-main", cx);
    window.close(cx);
    before
        .hosts()
        .change(|hosts| hosts.apply(Change::Remove(db)))
        .unwrap();
    let window = before.open(cx).await;
    assert_eq!((window.count(cx), window.panes(cx).len()), (1, 1));
    let name = window.view.read_with(cx, |view, cx| view.name(cx));
    assert_eq!(name.unwrap(), "web-01");
}

#[gpui_kit::test]
async fn a_closed_tab_comes_back_with_its_panes(cx: &mut TestAppContext) {
    let (_before, window) = two(cx).await;
    window.acts(CloseTab, cx);
    assert_eq!(window.count(cx), 0);
    window.click("reopen tabs", cx);
    assert_eq!((window.count(cx), window.panes(cx).len()), (1, 2));
}

/// What was opened from the menu has the keyboard, and not the terminal behind it.
#[gpui_kit::test]
async fn a_window_from_the_menu_gets_the_keys(cx: &mut TestAppContext) {
    let window = open(cx).await;
    window.until("the prompt", cx, |cx| window.text_of(0, cx).ends_with('$'));
    for (menu, entry) in [("View", "Split Right With…"), ("File", "New Connection…")] {
        window.click_label(menu, cx);
        window.let_time_pass(cx);
        window.click_label(entry, cx);
        window.let_time_pass(cx);
        window.types("zz", cx);
        for _ in 0..10 {
            window.in_window(cx, |_, _| {});
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!window.text_of(0, cx).contains('z'), "{entry}");
        window.in_window(cx, |window, cx| window.close_all_dialogs(cx));
        window.let_time_pass(cx);
    }
}

#[gpui_kit::test]
async fn a_long_name_leaves_the_close_button_in_sight(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let long = "a-server-with-a-very-long-name-that-nobody-can-read-to-its-end";
    let host = before.host(long, None);
    let window = before.open(cx).await;
    window.befriend();
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.greets = false));
    window.resize(1300., 800., cx);
    window.in_window(cx, |inside, cx| {
        let open = |view: &mut rmote::workspace::Workspace, cx: &mut gpui_kit::Context<_>| {
            view.open_host(host.id, inside, cx);
        };
        window.view.update(cx, open);
    });
    window.shells(1, cx);
    window.acts(SplitRight, cx);
    window.shells(2, cx);
    window.let_time_pass(cx);
    window.click(("close pane", 0_usize), cx);
    window.let_time_pass(cx);
    assert_eq!(window.panes(cx).len(), 1);
}
