//! What moves, and when it does not.
#![allow(
    clippy::unwrap_used,
    clippy::float_cmp,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::{cell::Cell, fs, rc::Rc, thread, time::Duration};

use gpui_kit::{Context, IntoElement, Render, TestAppContext, Window, div};
use rmote::{
    loading,
    motion::{self, Entrance, Motion},
    settings::{self, Choices},
};
use rmote_core::{Status, Store};
use server::sftp::Tree;
use window::{Before, Fixture, prepare};

fn moving(animations: Motion) -> Before {
    let before = Before::new();
    fs::create_dir_all(before.files()).unwrap();
    Store::<Choices>::new(before.files().join("settings.json"))
        .change(|choices| choices.animations = animations)
        .unwrap();
    before
}

fn lights(window: &Fixture, cx: &mut TestAppContext) -> usize {
    window
        .view
        .read_with(cx, |view, cx| view.effects().read(cx).count())
}

fn opening(window: &Fixture, cx: &mut TestAppContext) -> bool {
    window.view.read_with(cx, |view, cx| view.is_opening(cx))
}

async fn connected(before: &Before, cx: &mut TestAppContext) -> Fixture {
    prepare(cx);
    let window = before.open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    window
}

#[gpui_kit::test]
async fn quiet_levels_play_nothing(cx: &mut TestAppContext) {
    for level in [Motion::Off, Motion::Smooth] {
        let window = connected(&moving(level), cx).await;
        assert_eq!(lights(&window, cx), 0);
        window.server.stay_away(true);
        window.server.hang_up();
        window.until("the loss", cx, |cx| {
            let status = window.view.read_with(cx, |view, cx| view.status(cx));
            matches!(status, Some(Status::Lost { .. }))
        });
        assert_eq!(lights(&window, cx), 0);
    }
}

#[gpui_kit::test]
async fn nothing_opens_when_it_is_off(cx: &mut TestAppContext) {
    prepare(cx);
    let window = moving(Motion::Off).open(cx).await;
    window.view.update(cx, |view, cx| view.begin(cx));
    assert!(!opening(&window, cx));
}

#[gpui_kit::test]
async fn a_lost_server_lights_the_edge_once(cx: &mut TestAppContext) {
    let window = connected(&moving(Motion::Vivid), cx).await;
    // Somebody was let in.
    window.until("dark", cx, |cx| lights(&window, cx) == 0);
    window.server.stay_away(true);
    window.server.hang_up();
    window.until("a light", cx, |cx| lights(&window, cx) == 1);
    window.until("dark again", cx, |cx| lights(&window, cx) == 0);
    // It tries again and again, and that is no news.
    window.let_time_pass(cx);
    assert_eq!(lights(&window, cx), 0);
}

#[gpui_kit::test]
async fn a_finished_file_is_answered(cx: &mut TestAppContext) {
    let before = moving(Motion::Vivid);
    let tree = Tree::default();
    tree.file("/home/me/notes.txt", "12345");
    before.server.rule(|rules| rules.files = Some(tree));
    let window = connected(&before, cx).await;
    window.until("the file", cx, |cx| {
        window.sees("file notes.txt".to_owned(), cx)
    });
    window.until("dark", cx, |cx| lights(&window, cx) == 0);
    window.click("file notes.txt".to_owned(), cx);
    window.click("download", cx);
    window.until("the question", cx, |cx| cx.did_prompt_for_paths());
    let folder = window.folder.path().to_owned();
    cx.simulate_path_prompt_response(|_| Some(vec![folder]));
    window.until("the end", cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(20));
        lights(&window, cx) > 0
    });
}

#[gpui_kit::test]
async fn a_key_ends_the_opening(cx: &mut TestAppContext) {
    prepare(cx);
    let window = moving(Motion::Vivid).open(cx).await;
    let pictures = |hurry: bool, cx: &mut TestAppContext| {
        window.view.update(cx, |view, cx| view.begin(cx));
        assert!(opening(&window, cx));
        if hurry {
            window.keys("escape", cx);
        }
        let mut count = 0;
        while opening(&window, cx) {
            window.in_window(cx, |_, _| {});
            thread::sleep(Duration::from_millis(34));
            count += 1;
            assert!(count < 200, "it never ends");
        }
        count
    };
    let (all, few) = (pictures(false, cx), pictures(true, cx));
    assert!(few * 3 < all * 2, "{few} of {all}");
}

/// Shows a page, and tells how much of it was there.
struct Book {
    page: u8,
    entrance: Entrance<u8>,
    part: f32,
}

impl Render for Book {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.page, window, cx);
        self.part = self.entrance.part(0);
        div()
    }
}

#[gpui_kit::test]
async fn leafing_does_not_wait(cx: &mut TestAppContext) {
    let _window = Fixture::open(cx).await;
    cx.update(|cx| settings::change(cx, |choices| choices.animations = Motion::Vivid));
    let (book, cx) = cx.add_window_view(|_, _| Book {
        page: 1,
        entrance: Entrance::default(),
        part: 0.,
    });
    let mut turn = |page: u8| {
        book.update(cx, |book, cx| {
            book.page = page;
            cx.notify();
        });
        cx.run_until_parked();
        book.read_with(cx, |book, _| book.part)
    };
    assert_eq!(turn(1), 1., "the first one is simply there");
    thread::sleep(Duration::from_millis(400));
    assert!(turn(2) < 1.);
    assert_eq!(turn(3), 1.);
}

#[gpui_kit::test]
async fn it_rests_in_a_window_behind_others(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    assert!(!cx.update(|cx| motion::is_awake(cx)));
    window.in_window(cx, |window, cx| {
        window.activate_window();
        motion::touch(cx);
    });
    assert!(cx.update(|cx| motion::is_awake(cx)));
}

#[gpui_kit::test]
async fn it_rests_when_nobody_ever_came(cx: &mut TestAppContext) {
    prepare(cx);
    let window = moving(Motion::Vivid).open(cx).await;
    window.in_window(cx, |window, _| window.activate_window());
    cx.run_until_parked();
    assert!(cx.update(|cx| motion::is_awake(cx)));
    assert!(cx.update(|cx| loading::goes_on(Duration::from_secs(5), cx)));
    cx.executor().advance_clock(Duration::from_secs(21));
    assert!(!cx.update(|cx| motion::is_awake(cx)));
    assert!(!cx.update(|cx| loading::goes_on(Duration::from_secs(5), cx)));
    assert!(
        cx.update(|cx| loading::goes_on(Duration::ZERO, cx)),
        "it still fades in"
    );
    window.keys("a", cx);
    assert!(cx.update(|cx| motion::is_awake(cx)));
}

#[gpui_kit::test]
async fn the_light_of_the_start_page_costs_nothing_elsewhere(cx: &mut TestAppContext) {
    prepare(cx);
    let window = moving(Motion::Vivid).open(cx).await;
    window.in_window(cx, |window, cx| {
        window.activate_window();
        motion::touch(cx);
    });
    let count = Rc::new(Cell::new(0));
    let backdrops = window
        .view
        .read_with(cx, |view, _| view.backdrops().clone());
    let _watching = backdrops.map(|one| {
        let seen = count.clone();
        cx.update(|cx| cx.observe(&one, move |_, _| seen.set(seen.get() + 1)))
    });
    let pictures = |cx: &mut TestAppContext| {
        count.set(0);
        for _ in 0..10 {
            cx.executor().advance_clock(motion::BEAT);
            cx.run_until_parked();
        }
        count.get()
    };
    assert!(pictures(cx) > 5, "it wanders on the start page");
    cx.update(|cx| settings::change(cx, |choices| choices.has_glow = false));
    assert_eq!(pictures(cx), 0, "it is switched off");
    cx.update(|cx| settings::change(cx, |choices| choices.has_glow = true));
    window.connect(cx);
    window.until("dark", cx, |cx| lights(&window, cx) == 0);
    assert_eq!(pictures(cx), 0);
}

#[gpui_kit::test]
async fn a_terminal_arrives_once(cx: &mut TestAppContext) {
    for level in [Motion::Smooth, Motion::Vivid] {
        prepare(cx);
        let window = moving(level).open(cx).await;
        window.befriend();
        window.connect(cx);
        window.until_seen("arrival", cx);
        window.until("the end of it", cx, |cx| !window.sees("arrival", cx));
        window.prompt(cx);
    }
}
