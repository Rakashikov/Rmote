//! Real programs, as they were recorded, end with the right text on the screen.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use rmote_terminal::{Colors, Row, Screen, Size};

fn check(name: &str, size: Size) {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/recorded");
    let recording = std::fs::read(format!("{folder}/{name}.recording")).unwrap();
    let expected = std::fs::read_to_string(format!("{folder}/{name}.txt")).unwrap();
    // The pieces end anywhere, as they do when they come from a server.
    for piece in [recording.len(), 7] {
        let mut screen = Screen::new(size, Colors::default());
        for bytes in recording.chunks(piece) {
            screen.feed(bytes);
        }
        let rows: Vec<_> = screen.snapshot().rows.iter().map(Row::text).collect();
        assert_eq!(rows, expected.lines().collect::<Vec<_>>());
    }
}

#[test]
fn htop_in_tmux() {
    check("tmux_htop", Size::new(105, 29));
}

#[test]
fn git_log_in_tmux() {
    check("tmux_git_log", Size::new(105, 29));
}

#[test]
fn vim() {
    check("vim_simple_edit", Size::new(80, 24));
}
