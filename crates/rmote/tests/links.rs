//! Opens what stands in the text of a terminal.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use gpui_kit::{
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    TestAppContext,
};
use rmote::settings::LinkClick;
use server::sftp::Tree;
use window::{Before, Fixture, prepare};

const CONTROL: Modifiers = Modifiers {
    control: true,
    alt: false,
    shift: false,
    platform: false,
    function: false,
};

fn tree() -> Tree {
    let tree = Tree::default();
    tree.file("/srv/app/a.txt", "12345");
    tree.file("/srv/app/b.txt", "1");
    tree.file("/srv/my files/it's.txt", "1");
    tree.file("/home/me/notes.txt", "1");
    tree
}

const BASH: &str = "/bin/bash\nGNU bash, version 5.2.21(1)-release (x86_64-pc-linux-gnu)\n";

/// Signed in, and this was printed: in the first row.
async fn printed(text: &str, tree: &Tree, cx: &mut TestAppContext) -> Fixture {
    with_shell(None, text, tree, cx).await
}

/// One that is known tells where its commands begin.
async fn with_shell(
    shell: Option<&'static str>,
    text: &str,
    tree: &Tree,
    cx: &mut TestAppContext,
) -> Fixture {
    prepare(cx);
    let window = Before::new();
    window.server.rule(|rules| {
        rules.files = Some(tree.clone());
        rules.shell = shell;
    });
    let window = window.open(cx).await;
    window.befriend();
    cx.update(|cx| rmote::settings::change(cx, |choices| choices.greets = false));
    window.connect(cx);
    window.prompt(cx);
    window.until("the files", cx, |cx| window.sees("file notes.txt", cx));
    let terminal = window.terminal(cx);
    if shell.is_some() {
        window.until("the marks", cx, |cx| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(20));
            terminal.read_with(cx, |terminal, _| terminal.knows_commands())
        });
    }
    terminal.update(cx, |terminal, cx| {
        let text = format!("\x1b[2J\x1b[H{text}\r\n$ ");
        terminal.look(|screen| screen.feed(text.as_bytes()), cx);
    });
    window.in_window(cx, |_, _| {});
    window
}

impl Fixture {
    fn mouse(
        &self,
        at: (u16, u16),
        held: Modifiers,
        events: &[MouseButton],
        cx: &mut TestAppContext,
    ) {
        let place = |cx: &mut TestAppContext| {
            self.view
                .read_with(cx, |view, cx| view.cell(at.0, at.1, cx).unwrap())
        };
        let position = place(cx);
        self.in_window(cx, |window, cx| {
            let moved = MouseMoveEvent {
                position,
                modifiers: held,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::MouseMove(moved), cx);
            for button in events {
                let down = MouseDownEvent {
                    position,
                    button: *button,
                    modifiers: held,
                    click_count: 1,
                    ..Default::default()
                };
                window.dispatch_event(PlatformInput::MouseDown(down), cx);
                let up = MouseUpEvent {
                    position,
                    button: *button,
                    modifiers: held,
                    click_count: 1,
                };
                window.dispatch_event(PlatformInput::MouseUp(up), cx);
            }
        });
    }

    fn click_at(&self, at: (u16, u16), held: Modifiers, cx: &mut TestAppContext) {
        self.mouse(at, held, &[MouseButton::Left], cx);
    }

    fn hover(&self, at: (u16, u16), cx: &mut TestAppContext) {
        self.mouse(at, CONTROL, &[], cx);
    }

    fn is_link(&self, cx: &mut TestAppContext) -> bool {
        self.view.read_with(cx, |view, cx| view.link(cx).is_some())
    }

    fn until_link(&self, cx: &mut TestAppContext) {
        self.let_time_pass(cx);
        self.until("the link", cx, |cx| self.is_link(cx));
    }

    /// The panel's folder, and what is picked in it.
    fn panel(&self, cx: &mut TestAppContext) -> (String, Vec<String>) {
        self.view.read_with(cx, |view, cx| {
            let panel = view.file_panel(cx).unwrap().read(cx);
            let picked = panel.picked().into_iter();
            (
                panel.path().map(ToString::to_string).unwrap_or_default(),
                picked.map(|item| rmote_core::shown(&item.name)).collect(),
            )
        })
    }

    fn until_panel(&self, folder: &str, picked: &[&str], cx: &mut TestAppContext) {
        self.until(folder, cx, |cx| {
            let (path, names) = self.panel(cx);
            path == folder && names == picked
        });
    }

    fn settle(&self, cx: &mut TestAppContext) {
        self.let_time_pass(cx);
        for _ in 0..10 {
            self.in_window(cx, |_, _| {});
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[gpui_kit::test]
async fn control_and_a_click_show_a_file(cx: &mut TestAppContext) {
    let window = printed("see /srv/app/a.txt.", &tree(), cx).await;
    window.keys("ctrl-shift-e", cx);
    assert!(!window.sees("files", cx));
    // Nobody has to wait for the line below it.
    window.click_at((0, 8), CONTROL, cx);
    window.until_panel("/srv/app", &["a.txt"], cx);
    assert!(window.sees("files", cx), "they come into sight");
}

#[gpui_kit::test]
async fn a_folder_is_gone_into(cx: &mut TestAppContext) {
    let window = printed("/srv/app/", &tree(), cx).await;
    window.click_at((0, 3), CONTROL, cx);
    window.until_panel("/srv/app", &[], cx);
}

#[gpui_kit::test]
async fn a_path_is_that_of_its_command_and_of_the_home(cx: &mut TestAppContext) {
    let window = with_shell(Some(BASH), "~/notes.txt", &tree(), cx).await;
    window.command("cd /srv", cx);
    window.command("echo app/../app/b.txt", cx);
    window.command("cd /home", cx);
    window.click_at((3, 2), CONTROL, cx);
    window.until_panel("/srv/app", &["b.txt"], cx);
    window.click_at((0, 4), CONTROL, cx);
    window.until_panel("/home/me", &["notes.txt"], cx);
}

#[gpui_kit::test]
async fn a_path_that_is_not_there_is_no_link(cx: &mut TestAppContext) {
    let window = printed("/srv/app/a.txt /srv/app/c.txt", &tree(), cx).await;
    window.hover((0, 20), cx);
    window.settle(cx);
    assert!(!window.is_link(cx));
    window.hover((0, 3), cx);
    window.until_link(cx);
}

#[gpui_kit::test]
async fn it_is_asked_once(cx: &mut TestAppContext) {
    let tree = tree();
    let window = printed("/srv/app/a.txt /srv/app/c.txt", &tree, cx).await;
    let before = tree.looks();
    for column in [2, 20, 3, 21, 4, 22] {
        window.hover((0, column), cx);
        window.settle(cx);
    }
    assert_eq!(tree.looks() - before, 2);
}

#[gpui_kit::test]
async fn a_mouse_that_passes_by_asks_nothing(cx: &mut TestAppContext) {
    let tree = tree();
    let window = printed("/srv/app/a.txt x", &tree, cx).await;
    let before = tree.looks();
    window.hover((0, 2), cx);
    window.hover((0, 15), cx);
    window.settle(cx);
    assert_eq!(tree.looks(), before);
}

#[gpui_kit::test]
async fn a_late_answer_underlines_nothing_else(cx: &mut TestAppContext) {
    let window = printed("/srv/app/a.txt /srv/app/c.txt", &tree(), cx).await;
    window.hover((0, 3), cx);
    window.until_link(cx);
    // Other text comes under the mouse.
    let terminal = window.terminal(cx);
    terminal.update(cx, |terminal, cx| {
        terminal.look(|screen| screen.feed(b"\x1b[H/srv/app/x.txt"), cx);
    });
    window.settle(cx);
    assert!(!window.is_link(cx));
}

#[gpui_kit::test]
async fn without_control_nothing_is_underlined_or_asked(cx: &mut TestAppContext) {
    let tree = tree();
    let window = printed("/srv/app/a.txt https://a.io", &tree, cx).await;
    let before = tree.looks();
    for column in [3, 18] {
        window.mouse((0, column), Modifiers::default(), &[], cx);
        window.settle(cx);
        assert!(!window.is_link(cx));
    }
    assert_eq!(tree.looks(), before);
    // The mouse rests, and the key comes later.
    window.mouse((0, 3), Modifiers::default(), &[], cx);
    window.in_window(cx, |window, cx| {
        let event = gpui_kit::ModifiersChangedEvent {
            modifiers: CONTROL,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::ModifiersChanged(event), cx);
    });
    window.until_link(cx);
}

/// The key may have gone down while another window had the keyboard.
#[gpui_kit::test]
async fn a_click_itself_tells_that_control_is_held(cx: &mut TestAppContext) {
    let window = printed("/srv/app/a.txt", &tree(), cx).await;
    window.mouse((0, 3), Modifiers::default(), &[], cx);
    let place = |cx: &mut TestAppContext| {
        window
            .view
            .read_with(cx, |view, cx| view.cell(0, 3, cx).unwrap())
    };
    let position = place(cx);
    {
        window.in_window(cx, |window, cx| {
            let down = MouseDownEvent {
                position,
                button: MouseButton::Right,
                modifiers: CONTROL,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::MouseDown(down), cx);
        });
    }
    // The key is up again before the server has answered.
    window.mouse((0, 4), Modifiers::default(), &[], cx);
    window.settle(cx);
    window.click_label("Copy Full Path", cx);
}

#[gpui_kit::test]
async fn a_site_goes_to_the_browser(cx: &mut TestAppContext) {
    let window = printed("see https://a.io/x.", &tree(), cx).await;
    window.click_at((0, 8), Modifiers::default(), cx);
    assert_eq!(cx.opened_url(), None);
    window.click_at((0, 8), CONTROL, cx);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.io/x"));
}

#[gpui_kit::test]
async fn a_hidden_address_is_told(cx: &mut TestAppContext) {
    let text = "\x1b]8;;https://evil.io/x\x07good.io\x1b]8;;\x07 https://a.io";
    let window = printed(text, &tree(), cx).await;
    window.hover((0, 3), cx);
    window.until_seen("link address", cx);
    window.hover((0, 12), cx);
    assert!(!window.sees("link address", cx));
}

#[gpui_kit::test]
async fn a_usual_click_selects(cx: &mut TestAppContext) {
    let window = printed("/srv/app/a.txt", &tree(), cx).await;
    window.hover((0, 3), cx);
    window.until_link(cx);
    window.click_at((0, 3), Modifiers::default(), cx);
    window.settle(cx);
    assert_eq!(window.panel(cx).0, "/home/me");
}

#[gpui_kit::test]
async fn a_plain_click_opens_when_it_is_wanted(cx: &mut TestAppContext) {
    let window = printed("/srv/app/a.txt", &tree(), cx).await;
    cx.update(|cx| {
        rmote::settings::change(cx, |choices| choices.opens_links = LinkClick::Plain);
    });
    window.click_at((0, 3), Modifiers::default(), cx);
    window.until_panel("/srv/app", &["a.txt"], cx);
    // A program that wants the mouse has it.
    let terminal = window.terminal(cx);
    terminal.update(cx, |terminal, cx| {
        terminal.look(
            |screen| screen.feed(b"\x1b[?1000h\x1b[Hhttps://a.io/x\x1b[3H"),
            cx,
        );
    });
    window.click_at((0, 3), Modifiers::default(), cx);
    assert_eq!(cx.opened_url(), None);
    window.click_at((0, 3), CONTROL, cx);
    assert!(cx.opened_url().is_some());
}

#[gpui_kit::test]
async fn cd_is_typed_and_quoted_but_not_run(cx: &mut TestAppContext) {
    let window = printed(r#""/srv/my files/it's.txt""#, &tree(), cx).await;
    window.hover((0, 5), cx);
    window.until_link(cx);
    window.mouse((0, 5), CONTROL, &[MouseButton::Right], cx);
    window.click_label("Go to Its Folder (cd)", cx);
    window.until("the command", cx, |cx| {
        window.text_of(0, cx).ends_with("$ cd '/srv/my files'")
    });
}

#[gpui_kit::test]
async fn the_menu_copies_the_path(cx: &mut TestAppContext) {
    let window = printed("~/notes.txt", &tree(), cx).await;
    window.hover((0, 5), cx);
    window.until_link(cx);
    window.mouse((0, 5), CONTROL, &[MouseButton::Right], cx);
    window.click_label("Copy Full Path", cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("/home/me/notes.txt"));
    assert_eq!(
        window.text_of(0, cx),
        "~/notes.txt\n$",
        "nothing was pasted"
    );
}

#[gpui_kit::test]
async fn a_file_opens_from_the_menu(cx: &mut TestAppContext) {
    let window = printed("/srv/app/a.txt:12", &tree(), cx).await;
    window.hover((0, 5), cx);
    window.until_link(cx);
    window.mouse((0, 5), CONTROL, &[MouseButton::Right], cx);
    window.click_label("Edit (line 12)", cx);
    window.until("the editor", cx, |_| !window.opened.borrow().is_empty());
}

#[gpui_kit::test]
async fn the_menu_listens_to_the_keyboard(cx: &mut TestAppContext) {
    let window = printed("~/notes.txt", &tree(), cx).await;
    window.hover((0, 5), cx);
    window.until_link(cx);
    window.mouse((0, 5), CONTROL, &[MouseButton::Right], cx);
    window.let_time_pass(cx);
    window.keys("down", cx);
    window.keys("enter", cx);
    window.until_panel("/home/me", &["notes.txt"], cx);
    assert_eq!(window.text_of(0, cx), "~/notes.txt\n$", "nothing was typed");
}
