use std::fmt::Write as _;

use super::*;
use crate::{Colors, Screen, ScreenEvent, Size, Way};

const WORD: &str = "w0rd";

fn screen() -> Screen {
    let mut screen = Screen::new(Size::new(20, 6), Colors::default());
    screen.listen_for(WORD.to_owned());
    screen
}

fn prompt() -> String {
    format!("\x1b]133;A;{WORD}\x07$ \x1b]133;B;{WORD}\x07")
}

fn run(command: &str, output: &str, code: i32) -> String {
    format!(
        "{command}\r\n\x1b]133;C;{WORD}\x07{output}\x1b]133;D;{code};{WORD}\x07{}",
        prompt()
    )
}

/// The words of every line that a block says is its own first one.
fn heads(screen: &Screen) -> Vec<String> {
    screen
        .blocks()
        .iter()
        .map(|block| screen.text_of(block.prompt).unwrap_or_default())
        .collect()
}

#[test]
fn a_command_becomes_a_block() {
    let mut screen = screen();
    screen.feed(prompt().as_bytes());
    let mut events = screen.feed(run("ls -l", "one\r\ntwo\r\n", 0).as_bytes());
    let [block] = screen.blocks() else {
        panic!("{:?}", screen.blocks())
    };
    assert_eq!(block.command, "ls -l");
    assert_eq!((block.prompt, block.output, block.end), (0, 1, Some(3)));
    assert_eq!(block.state, BlockState::Done);
    assert_eq!(screen.output(block.id).as_deref(), Some("one\ntwo"));
    let [seen] = screen.snapshot().blocks[..] else {
        panic!("one block")
    };
    assert_eq!((seen.id, seen.first, seen.last), (block.id, 0, 2));
    assert!(seen.has_head);
    assert_eq!(seen.state, BlockState::Done);
    assert_eq!(events.remove(0), ScreenEvent::Began { block: block.id });
    assert!(
        matches!(&events[0], ScreenEvent::Ended { command, code: Some(0), .. } if command == "ls -l"),
        "{events:?}"
    );
}

#[test]
fn the_code_and_the_time_are_told() {
    let mut screen = screen();
    screen.feed(prompt().as_bytes());
    screen.feed(format!("sleep\r\n\x1b]133;C;{WORD}\x07").as_bytes());
    assert_eq!(screen.blocks()[0].state, BlockState::Runs);
    std::thread::sleep(Duration::from_millis(30));
    let events = screen.feed(format!("\x1b]133;D;130;{WORD}\x07").as_bytes());
    let [ScreenEvent::Ended { code, lasted, .. }] = &events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(*code, Some(130));
    assert!(*lasted >= Duration::from_millis(30));
    assert_eq!(screen.blocks()[0].state, BlockState::Failed(130));
    assert_eq!(screen.blocks()[0].lasted, Some(*lasted));
}

#[test]
fn marks_without_the_word_are_nothing() {
    let mut screen = screen();
    for word in ["", ";", ";other", ";w0rd2", ";xw0rd", ";w0rd;"] {
        let text = run("ls", "x\r\n", 0).replace(&format!(";{WORD}"), word);
        let events = screen
            .feed(format!("{}{text}", prompt().replace(&format!(";{WORD}"), word)).as_bytes());
        assert_eq!(events, [], "{word}");
    }
    assert_eq!(screen.blocks(), []);
    let mut deaf = Screen::new(Size::new(20, 6), Colors::default());
    deaf.feed((prompt() + &run("ls", "x\r\n", 0)).as_bytes());
    assert_eq!(deaf.blocks(), []);
}

#[test]
fn a_mark_may_come_in_pieces() {
    let text = prompt() + &run("ls -l", "one\r\ntwo\r\n", 3);
    let mut whole = screen();
    whole.feed(text.as_bytes());
    for cut in 1..text.len() {
        let mut screen = screen();
        screen.feed(&text.as_bytes()[..cut]);
        screen.feed(&text.as_bytes()[cut..]);
        let (one, other) = (&screen.blocks()[0], &whole.blocks()[0]);
        assert_eq!(
            (one.prompt, one.output, one.end),
            (other.prompt, other.output, other.end),
            "{cut}"
        );
        assert_eq!(one.command, "ls -l");
        assert_eq!(one.state, BlockState::Failed(3));
        assert_eq!(screen.snapshot().rows, whole.snapshot().rows);
    }
}

#[test]
fn a_mark_shows_what_was_held_back() {
    let mut screen = screen();
    let text = format!(
        "\x1b[?2026h{}ls\r\n\x1b]133;C;{WORD}\x07one\r\n\x1b]133;D;0;{WORD}\x07",
        prompt()
    );
    screen.feed(text.as_bytes());
    let block = &screen.blocks()[0];
    assert_eq!(block.command, "ls");
    assert_eq!((block.prompt, block.output, block.end), (0, 1, Some(2)));
}

fn numbered(count: usize, lines: usize) -> String {
    let mut text = prompt();
    for ix in 0..count {
        let mut output = String::new();
        for line in 0..lines {
            let _ = write!(output, "line {line} of a long answer {ix}\r\n");
        }
        text += &run(&format!("cmd{ix}"), &output, 0);
    }
    text
}

fn all_are_right(screen: &Screen) {
    assert!(!screen.blocks().is_empty());
    for block in screen.blocks() {
        // The first one may have lost its head.
        if let Some(line) = screen.text_of(block.prompt) {
            assert!(
                line.starts_with(&format!("$ {}", block.command)),
                "{line} {block:?}"
            );
        }
        let output = screen.output(block.id).unwrap_or_default();
        let number = &block.command[3..];
        let last = output.lines().last().unwrap_or_default();
        assert!(
            last.ends_with(&format!("answer {number}")),
            "{last} {block:?}"
        );
    }
    let last = screen
        .blocks()
        .last()
        .map(|block| screen.text_of(block.prompt).is_some());
    assert_eq!(last, Some(true));
}

#[test]
fn blocks_stay_with_their_lines_when_history_is_full() {
    let mut screen = Screen::new(Size::new(60, 20), Colors::default());
    screen.listen_for(WORD.to_owned());
    screen.feed(numbered(3_000, 9).as_bytes());
    assert_eq!(screen.snapshot().history, HISTORY);
    // Ten lines each: what is thrown away is forgotten.
    let count = screen.blocks().len();
    assert!((1_000..=1_003).contains(&count), "{count}");
    all_are_right(&screen);
}

#[test]
fn blocks_stay_with_their_lines_when_the_window_narrows() {
    let mut screen = Screen::new(Size::new(60, 20), Colors::default());
    screen.listen_for(WORD.to_owned());
    screen.feed(numbered(200, 9).as_bytes());
    for (columns, lines) in [(23, 20), (11, 9), (60, 30), (9, 4), (120, 50)] {
        screen.resize(Size::new(columns, lines));
        assert_eq!(screen.blocks().len(), 200, "{columns}");
        all_are_right(&screen);
        let links = screen.snapshot().rows;
        assert!(!format!("{links:?}").contains(PRIVATE));
    }
    // Every line takes many now, and the oldest do not fit any more.
    screen.feed(numbered(600, 9).as_bytes());
    screen.resize(Size::new(9, 20));
    all_are_right(&screen);
    screen.feed(run("cmd7", "answer 7\r\n", 0).as_bytes());
    all_are_right(&screen);
}

#[test]
fn blocks_are_found_again_behind_a_full_screen_program() {
    let mut screen = Screen::new(Size::new(60, 20), Colors::default());
    screen.listen_for(WORD.to_owned());
    screen.feed(numbered(40, 9).as_bytes());
    screen.feed(format!("vim\r\n\x1b]133;C;{WORD}\x07\x1b[?1049h full").as_bytes());
    assert_eq!(screen.snapshot().blocks, []);
    screen.resize(Size::new(17, 12));
    screen.feed(format!("\x1b[?1049l\x1b]133;D;0;{WORD}\x07{}", prompt()).as_bytes());
    let vim = screen.blocks().last().cloned().unwrap();
    assert_eq!(vim.command, "vim");
    assert_eq!(screen.text_of(vim.prompt).as_deref(), Some("$ vim"));
    for (head, block) in heads(&screen).iter().zip(screen.blocks()) {
        assert_eq!(*head, format!("$ {}", block.command));
    }
}

#[test]
fn a_program_cannot_use_the_private_link() {
    let mut screen = screen();
    let forged = format!(
        "\x1b]8;id=0;{PRIVATE}\x1b\\forged\x1b]8;;\x1b\\ \x1b]8;id=1;{PRIVATE}x\x1b\\y\x1b]8;;\x1b\\\r\n"
    );
    screen.feed((prompt() + &run("cmd1", &forged, 0)).as_bytes());
    screen.resize(Size::new(9, 6));
    screen.resize(Size::new(30, 6));
    assert_eq!(heads(&screen), ["$ cmd1"]);
}

#[test]
fn clear_forgets_blocks() {
    let mut screen = screen();
    screen.feed((prompt() + &run("cmd1", "a\r\n", 0) + &run("cmd2", "a\r\n", 0)).as_bytes());
    let events = screen.feed(run("clear", "\x1b[H\x1b[2J\x1b[3J", 0).as_bytes());
    assert!(matches!(&events[1], ScreenEvent::Ended { command, .. } if command == "clear"));
    assert_eq!(screen.blocks(), []);
    screen.feed(run("cmd3", "answer 3\r\n", 0).as_bytes());
    all_are_right(&screen);
    screen.feed(run("reset", "\x1bc", 0).as_bytes());
    assert_eq!(screen.blocks(), []);
    screen.feed(run("cmd4", "answer 4\r\n", 0).as_bytes());
    all_are_right(&screen);
}

#[test]
fn a_full_screen_program_is_a_block_without_output() {
    let mut screen = screen();
    screen.feed((prompt() + &run("vim", "\x1b[?1049hfull\r\nscreen\x1b[?1049l", 0)).as_bytes());
    let id = screen.blocks()[0].id;
    assert_eq!(screen.output(id), None);
    // It died without giving the screen back.
    let events = screen.feed(run("top", "\x1b[?1049hfull", 137).as_bytes());
    assert!(matches!(
        &events[1],
        ScreenEvent::Ended {
            code: Some(137),
            ..
        }
    ));
}

#[test]
fn a_shell_inside_of_a_command_marks_its_own() {
    let mut screen = screen();
    screen.feed((prompt() + &format!("sudo -i\r\n\x1b]133;C;{WORD}\x07")).as_bytes());
    screen.feed((prompt() + &run("cmd1", "answer 1\r\n", 0)).as_bytes());
    let end = |screen: &Screen, ix: usize| (screen.blocks()[ix].output, screen.blocks()[ix].end);
    assert_eq!(end(&screen, 0), (1, Some(1)));
    assert_eq!(end(&screen, 1), (2, Some(3)));
    // The end of the outer one says nothing about the inner ones.
    let events = screen
        .feed(format!("exit\r\n\x1b]133;C;{WORD}\x07logout\r\n\x1b]133;D;0;{WORD}\x07").as_bytes());
    assert!(matches!(&events[1], ScreenEvent::Ended { command, .. } if command == "exit"));
    assert_eq!(
        screen.feed(format!("\x1b]133;D;0;{WORD}\x07").as_bytes()),
        []
    );
}

#[test]
fn a_new_shell_begins_anew() {
    let mut screen = screen();
    screen.feed((prompt() + &format!("top\r\n\x1b]133;C;{WORD}\x07")).as_bytes());
    assert!(screen.knows_commands());
    screen.listen_for("other".to_owned());
    assert!(!screen.knows_commands());
    assert_eq!(screen.blocks()[0].state, BlockState::Done);
    assert_eq!(screen.feed((prompt() + &run("ls", "", 0)).as_bytes()), []);
}

#[test]
fn the_letters_before_the_cursor_are_told() {
    let mut screen = screen();
    screen.feed("a\r\nя漢$  x\x1b[D".as_bytes());
    assert_eq!(screen.before_cursor(), "я漢$  ");
}

fn rows(screen: &Screen) -> Vec<String> {
    let snapshot = screen.snapshot();
    snapshot.rows.iter().map(crate::Row::text).collect()
}

fn answered(count: u64, lines: usize) -> Screen {
    let mut screen = screen();
    let mut text = prompt();
    for ix in 0..count {
        let output: String = (0..lines).map(|line| format!("{ix}.{line}\r\n")).collect();
        text += &run(&format!("cmd{ix}"), &output, 0);
    }
    screen.feed(text.as_bytes());
    screen
}

#[test]
fn a_folded_output_takes_no_rows() {
    let mut screen = answered(3, 3);
    let id = |screen: &Screen, ix: usize| screen.blocks()[ix].id;
    assert_eq!(rows(&screen), ["1.2", "$ cmd2", "2.0", "2.1", "2.2", "$"]);
    let last = id(&screen, 2);
    assert!(screen.fold(last, true));
    assert_eq!(
        rows(&screen),
        ["$ cmd1", "1.0", "1.1", "1.2", "$ cmd2", "$"]
    );
    let snapshot = screen.snapshot();
    assert_eq!(snapshot.cursor.map(|cursor| cursor.line), Some(5));
    let hidden: Vec<_> = snapshot.blocks.iter().map(|seen| seen.hidden).collect();
    assert_eq!(hidden, [0, 3]);
    // What comes next moves it up as usual.
    screen.feed(run("cmd3", "3.0\r\n", 0).as_bytes());
    assert_eq!(
        rows(&screen),
        ["1.1", "1.2", "$ cmd2", "$ cmd3", "3.0", "$"]
    );
    screen.fold(last, false);
    assert_eq!(rows(&screen), ["2.0", "2.1", "2.2", "$ cmd3", "3.0", "$"]);
}

#[test]
fn one_scrolls_past_what_is_folded() {
    let mut screen = answered(3, 200);
    for ix in 0..3 {
        let id = screen.blocks()[ix].id;
        screen.fold(id, true);
    }
    // Everything fits now.
    assert_eq!(rows(&screen), ["$ cmd0", "$ cmd1", "$ cmd2", "$", "", ""]);
    let id = screen.blocks()[1].id;
    screen.fold(id, false);
    assert_eq!(rows(&screen)[4..], ["$ cmd2", "$"]);
    screen.scroll(1);
    assert_eq!(rows(&screen)[5..], ["$ cmd2"]);
    screen.scroll(199);
    assert_eq!(
        rows(&screen),
        ["$ cmd0", "$ cmd1", "1.0", "1.1", "1.2", "1.3"]
    );
    screen.scroll(-199);
    assert_eq!(rows(&screen)[5..], ["$ cmd2"]);
    assert!(screen.scroll_to_block(Way::Older));
    assert_eq!(rows(&screen)[0], "$ cmd1");
    assert!(screen.scroll_to_block(Way::Older));
    assert_eq!(rows(&screen)[0], "$ cmd0");
}

#[test]
fn a_click_below_a_folded_output_hits_the_right_letter() {
    let mut screen = answered(3, 3);
    let id = screen.blocks()[1].id;
    screen.fold(id, true);
    assert_eq!(
        rows(&screen),
        ["$ cmd1", "$ cmd2", "2.0", "2.1", "2.2", "$"]
    );
    let spot = |line| crate::Spot {
        line,
        column: 0,
        is_right_half: false,
    };
    screen.select(spot(1), crate::Extent::Line);
    assert_eq!(
        screen.selected_text().as_deref().map(str::trim),
        Some("$ cmd2")
    );
    assert_eq!(screen.snapshot().selection, [(1, 0..20)]);
    screen.select(spot(0), crate::Extent::Line);
    assert_eq!(
        screen.selected_text().as_deref().map(str::trim),
        Some("$ cmd1")
    );
}

#[test]
fn what_is_found_is_unfolded() {
    let mut screen = answered(3, 3);
    let id = screen.blocks()[0].id;
    screen.fold(id, true);
    assert!(screen.find("0.1", Way::Older));
    assert!(rows(&screen).contains(&"0.1".to_owned()));
}

#[test]
fn only_a_finished_output_can_be_folded() {
    let mut screen = screen();
    screen.feed(
        (prompt() + &run("true", "", 0) + &format!("top\r\n\x1b]133;C;{WORD}\x07a\r\n")).as_bytes(),
    );
    for ix in 0..2 {
        let id = screen.blocks()[ix].id;
        assert!(!screen.fold(id, true));
    }
    // A prompt behind an output without a line end stays in sight.
    let mut screen = self::screen();
    screen.feed((prompt() + &run("printf", "a\r\nb", 0)).as_bytes());
    let id = screen.blocks()[0].id;
    assert!(screen.fold(id, true));
    assert_eq!(rows(&screen)[..3], ["$ printf", "b$", ""]);
}

#[test]
fn a_long_output_tells_whose_it_is() {
    let mut screen = answered(2, 9);
    let above = |screen: &Screen| screen.snapshot().above.map(|above| above.1);
    assert_eq!(above(&screen).as_deref(), Some("cmd1"));
    screen.scroll_to_block(Way::Older);
    assert_eq!(above(&screen), None);
    screen.scroll(2);
    assert_eq!(above(&screen).as_deref(), Some("cmd0"));
}

#[test]
fn a_command_in_sight_is_not_told_again() {
    let mut screen = screen();
    // The prompt has two lines, and only the first one is above.
    let two = format!("\x1b]133;A;{WORD}\x07here\r\n$ \x1b]133;B;{WORD}\x07");
    screen.feed((two + &run("cmd", &"x\r\n".repeat(4), 0)).as_bytes());
    assert_eq!(rows(&screen)[0], "$ cmd");
    assert_eq!(screen.snapshot().above, None);
    screen.feed(b"\r\n");
    assert_eq!(rows(&screen)[0], "x");
    let above = screen.snapshot().above.map(|above| above.1);
    assert_eq!(above.as_deref(), Some("cmd"));
}

#[test]
fn an_empty_enter_is_no_block() {
    let mut screen = screen();
    let empty = format!("\r\n\x1b]133;D;0;{WORD}\x07{}", prompt());
    screen.feed((prompt() + &empty + &empty).as_bytes());
    assert_eq!(screen.blocks(), []);
}

#[test]
fn one_goes_from_command_to_command() {
    let mut screen = screen();
    screen.feed(numbered(5, 9).as_bytes());
    let head = |screen: &Screen| screen.snapshot().rows[0].text();
    for ix in [4, 3, 2, 1, 0] {
        assert!(screen.scroll_to_block(Way::Older));
        assert_eq!(head(&screen), format!("$ cmd{ix}"));
    }
    assert!(!screen.scroll_to_block(Way::Older));
    assert!(screen.scroll_to_block(Way::Newer));
    assert_eq!(head(&screen), "$ cmd1");
}

#[test]
fn a_screen_full_of_scrolling_does_not_mix_blocks_up() {
    let mut screen = screen();
    screen.feed((prompt() + &run("cmd1", "answer 1\r\n", 0)).as_bytes());
    // One piece throws away more lines than anybody can count.
    let storm = "\x1b[6S".repeat(10_000);
    screen.feed(
        run(
            "cmd2",
            &format!("\x1b[?2026h{storm}\x1b[?2026l\x1b[Hanswer 2\r\n"),
            0,
        )
        .as_bytes(),
    );
    screen.feed(run("cmd3", "answer 3\r\n", 0).as_bytes());
    for block in screen.blocks() {
        if let Some(line) = screen.text_of(block.prompt) {
            assert!(
                line.starts_with(&format!("$ {}", block.command)),
                "{line} {block:?}"
            );
        }
    }
    assert_eq!(
        screen.blocks().last().map(|block| block.command.as_str()),
        Some("cmd3")
    );
}
