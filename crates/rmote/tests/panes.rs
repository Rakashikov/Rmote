//! Drives the real window with several terminals in a tab.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::time::Duration;

use gpui_kit::{Entity, TestAppContext, VisualTestContext, component::WindowExt as _, px, size};
use rmote::{
    actions::{CloseTab, OpenFiles, SplitDown, SplitRight},
    terminal::{Finished, State, Terminal, TerminalEvent},
};
use rmote_terminal::Row;
use window::{Before, Fixture, prepare};

impl Fixture {
    /// In the order in which one reads.
    fn panes(&self, cx: &mut TestAppContext) -> Vec<Entity<Terminal>> {
        self.view.read_with(cx, |view, _| view.terminals())
    }

    fn pane(&self, cx: &mut TestAppContext) -> usize {
        let (all, active) = (self.panes(cx), self.terminal(cx));
        all.iter().position(|one| *one == active).unwrap()
    }

    fn text_of(&self, pane: usize, cx: &mut TestAppContext) -> String {
        let terminal = self.panes(cx).remove(pane);
        let snapshot = terminal.read_with(cx, |terminal, _| terminal.snapshot());
        let rows: Vec<_> = snapshot.rows.iter().map(Row::text).collect();
        rows.join("\n").trim_end().to_owned()
    }

    fn shells(&self, count: usize, cx: &mut TestAppContext) {
        self.until("the shells", cx, |cx| {
            let panes = self.panes(cx);
            let runs = |one: &Entity<Terminal>, cx: &mut TestAppContext| {
                one.read_with(cx, |one, _| *one.state() == State::Runs)
            };
            panes.len() == count && panes.iter().all(|one| runs(one, cx))
        });
        for pane in 0..count {
            self.until("a prompt", cx, |cx| self.text_of(pane, cx).ends_with('$'));
        }
    }

    fn resize(&self, width: f32, height: f32, cx: &mut TestAppContext) {
        let inside = VisualTestContext::from_window(self.window, cx);
        inside.simulate_resize(size(px(width), px(height)));
        self.in_window(cx, |_, _| {});
    }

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
