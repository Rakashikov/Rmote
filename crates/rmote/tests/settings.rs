//! The settings, and what they do to the windows.
#![allow(
    clippy::unwrap_used,
    clippy::float_cmp,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::fs;

use gpui_kit::{TestAppContext, component::ActiveTheme as _};
use rmote::{
    settings::{self, Choices, Completes},
    theme::{self, Accent, Tone},
};
use rmote_core::{Change, Scheme, Store};
use rmote_terminal::Ink;
use window::{Before, Fixture, prepare};

fn written(before: &Before) -> Choices {
    Store::new(before.files().join("settings.json"))
        .read()
        .unwrap()
}

#[gpui_kit::test]
async fn a_choice_is_seen_at_once_and_stays(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    window.click("settings", cx);
    window.let_time_pass(cx);
    let (paper, row) = cx.update(|cx| (cx.theme().colors.background, theme::row_height()));
    window.click("Midnight", cx);
    window.click("Compact", cx);
    window.click("accent Violet", cx);
    cx.run_until_parked();
    cx.update(|cx| {
        assert_ne!(cx.theme().colors.background, paper);
        assert!(theme::row_height() < row);
        assert_eq!(cx.theme().colors.primary, Accent::Violet.color());
        // The paper of the terminal goes with the window.
        let of_terminal = theme::ink(Ink::Background, false, Scheme::Rmote);
        assert_eq!(cx.theme().colors.background, of_terminal);
    });
    let kept = written(&before);
    assert_eq!((kept.tone, kept.accent), (Tone::Midnight, Accent::Violet));
    // The next start begins with it.
    let next = before.open(cx).await;
    cx.update(|cx| assert_eq!(settings::get(cx).tone, Tone::Midnight));
    next.keys("ctrl-,", cx);
    next.let_time_pass(cx);
    next.click("reset look", cx);
    cx.run_until_parked();
    assert_eq!(written(&before).tone, Tone::Black);
}

#[gpui_kit::test]
async fn the_light_and_the_dots_behind_everything_can_be_switched_off(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    cx.update(|_| assert!(theme::has_glow() && theme::has_grid()));
    window.click("settings", cx);
    window.let_time_pass(cx);
    window.click("Background glow", cx);
    cx.run_until_parked();
    cx.update(|_| assert!(!theme::has_glow() && theme::has_grid()));
    window.click("Background dots", cx);
    cx.run_until_parked();
    cx.update(|_| assert!(!theme::has_glow() && !theme::has_grid()));
    let kept = written(&before);
    assert_eq!((kept.has_glow, kept.has_grid), (false, false));
    // The next start keeps to it, and the look can be had back as a whole.
    let next = before.open(cx).await;
    cx.update(|_| assert!(!theme::has_glow()));
    next.keys("ctrl-,", cx);
    next.let_time_pass(cx);
    next.click("reset look", cx);
    cx.run_until_parked();
    cx.update(|_| assert!(theme::has_glow() && theme::has_grid()));
}

#[gpui_kit::test]
async fn the_letters_of_terminals_follow_unless_a_server_has_its_own(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let mut own = before.host("own", None);
    own.options.terminal.colors = Some(Scheme::SolarizedDark);
    before
        .hosts()
        .change(|hosts| hosts.apply(Change::Put(own.clone())))
        .unwrap();
    let usual = before.host("usual", None);
    let window = before.open(cx).await;
    window.befriend();
    window.click(("host", own.id), cx);
    let first = window.terminal(cx);
    window.click(("host", usual.id), cx);
    let second = window.terminal(cx);
    window.keys("ctrl-,", cx);
    window.let_time_pass(cx);
    window.click("Terminal", cx);
    window.click("Light", cx);
    window.click("larger letters", cx);
    window.click("Underline", cx);
    cx.run_until_parked();
    let scheme = |terminal: &gpui_kit::Entity<rmote::terminal::Terminal>, cx: &TestAppContext| {
        terminal.read_with(cx, |terminal, cx| terminal.scheme(cx))
    };
    assert_eq!(scheme(&first, cx), Scheme::SolarizedDark);
    assert_eq!(scheme(&second, cx), Scheme::Light);
    let shape = second.read_with(cx, |terminal, _| terminal.snapshot().cursor.unwrap().shape);
    assert_eq!(shape, rmote_terminal::CursorShape::Underline);
    assert_eq!(written(&before).letters, 14);
}

#[gpui_kit::test]
async fn a_font_that_is_gone_is_kept_but_not_used(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    Store::<Choices>::new(before.files().join("settings.json"))
        .change(|choices| choices.font = Some("No Such Mono".to_owned()))
        .unwrap();
    let _window = before.open(cx).await;
    cx.update(|cx| {
        assert_eq!(cx.theme().mono_font_family.as_ref(), "Geist Mono");
        settings::change(cx, |choices| choices.letters = 12);
    });
    cx.run_until_parked();
    assert_eq!(written(&before).font.as_deref(), Some("No Such Mono"));
}

#[gpui_kit::test]
async fn tabs_stay_away_when_told_so(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let host = before.host("web", None);
    let tabs = format!(r#"{{"version":1,"tabs":[{{"host":{}}}]}}"#, host.id);
    fs::write(before.files().join("session.json"), tabs).unwrap();
    assert_eq!(before.open(cx).await.count(cx), 1);
    Store::<Choices>::new(before.files().join("settings.json"))
        .change(|choices| choices.reopens = false)
        .unwrap();
    assert_eq!(before.open(cx).await.count(cx), 0);
}

#[gpui_kit::test]
async fn folders_stay_closed_without_the_tabs(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    before.host("web", Some("Work"));
    let place = r#"{"version":1,"closed_folders":["Work"]}"#;
    fs::write(before.files().join("session.json"), place).unwrap();
    Store::<Choices>::new(before.files().join("settings.json"))
        .change(|choices| choices.reopens = false)
        .unwrap();
    let window = before.open(cx).await;
    window.view.read_with(cx, |view, cx| {
        assert!(view.sidebar().read(cx).closed().contains("Work"));
    });
}

#[gpui_kit::test]
async fn a_tab_that_works_asks_when_told_so(cx: &mut TestAppContext) {
    let window = Fixture::open(cx).await;
    window.befriend();
    window.connect(cx);
    window.prompt(cx);
    cx.update(|cx| settings::change(cx, |choices| choices.asks_before_closing = true));
    window.keys("ctrl-shift-w", cx);
    window.until_seen("still running", cx);
    assert_eq!(window.count(cx), 1);
    window.click("stop and close", cx);
    window.let_time_pass(cx);
    assert_eq!(window.count(cx), 0);
}

#[gpui_kit::test]
async fn passwords_can_be_ruled_from_here(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    window.keys("ctrl-,", cx);
    window.let_time_pass(cx);
    window.click("Passwords", cx);
    window.click("Always", cx);
    cx.run_until_parked();
    let rules = before.vault.rules().unwrap();
    assert_eq!(rules.policy, rmote_core::Policy::Always);
    window.click("open passwords", cx);
    cx.run_until_parked();
    assert!(
        window
            .view
            .read_with(cx, |view, _| view.passwords().is_some())
    );
}

#[test]
fn old_settings_get_the_new_choices() {
    let old: Choices = serde_json::from_str(r#"{"greets":false,"letters":15}"#).unwrap();
    assert!(old.marks && old.suggests && old.remembers && !old.greets);
    assert_eq!(
        (old.completes, old.tells_after),
        (Completes::AfterPause, Some(10))
    );
    let never: Choices =
        serde_json::from_str(r#"{"tells_after":null,"completes":"Never"}"#).unwrap();
    assert_eq!(
        (never.completes, never.tells_after),
        (Completes::Never, None)
    );
}

#[gpui_kit::test]
async fn the_terminal_page_says_what_commands_do(cx: &mut TestAppContext) {
    prepare(cx);
    let before = Before::new();
    let window = before.open(cx).await;
    window.click("settings", cx);
    window.let_time_pass(cx);
    window.click("Terminal", cx);
    window.let_time_pass(cx);
    window.scrolls("letters", 260., cx);
    window.click("With Tab", cx);
    window.scrolls("With Tab", 180., cx);
    window.click("1 min", cx);
    cx.run_until_parked();
    let kept = written(&before);
    assert_eq!(
        (kept.completes, kept.tells_after),
        (Completes::OnTab, Some(60))
    );
}
