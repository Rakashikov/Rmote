//! How commands are shown as blocks: a stripe beside each, what became of it, and buttons.

use std::time::{Duration, SystemTime};

use gpui_kit::{Hsla, Pixels};
use jiff::tz::TimeZone;
use rmote_terminal::{BlockState, Seen, Snapshot};

use crate::theme;

/// How many buttons a block has.
pub(crate) const BUTTONS: u16 = 5;

/// What a code usually means. Others are only numbers.
fn meaning(code: i32) -> Option<&'static str> {
    Some(match code {
        126 => "cannot be run",
        127 => "command not found",
        130 => "stopped with Ctrl+C",
        137 => "killed",
        139 => "crashed",
        143 => "asked to end",
        _ => return None,
    })
}

/// `41 s`, `3 min 5 s` or `2 h 4 min`. Nothing below a second.
pub(crate) fn lasts(time: Duration) -> Option<String> {
    let all = time.as_secs();
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    Some(match (hours, minutes, seconds) {
        (0, 0, 0) => return None,
        (0, 0, _) => format!("{seconds} s"),
        (0, _, _) => format!("{minutes} min {seconds} s"),
        _ => format!("{hours} h {minutes} min"),
    })
}

/// `exit 127, command not found`.
pub(crate) fn ended_with(code: i32) -> String {
    let meaning = meaning(code).map(|words| format!(", {words}"));
    format!("exit {code}{}", meaning.unwrap_or_default())
}

/// What became of a command.
pub(crate) fn told(seen: &Seen, now: SystemTime) -> String {
    let mut parts = Vec::new();
    if seen.hidden > 0 {
        let lines = if seen.hidden == 1 { "line" } else { "lines" };
        parts.push(format!("{} {lines} hidden", seen.hidden));
    }
    if seen.state == BlockState::Runs {
        let passed = now.duration_since(seen.began).unwrap_or_default();
        parts.push("running".to_owned());
        parts.extend(lasts(passed));
    } else {
        parts.extend(seen.lasted.and_then(lasts));
    }
    if let BlockState::Failed(code) = seen.state {
        parts.push(ended_with(code));
    }
    parts.join(", ")
}

/// The same with the time when it began, as it stands at the right.
pub(crate) fn note(seen: &Seen, now: SystemTime, zone: &TimeZone) -> String {
    let began = jiff::Timestamp::try_from(seen.began).ok();
    let began = began.map(|began| {
        began
            .to_zoned_datetime(zone.clone())
            .strftime("%H:%M")
            .to_string()
    });
    let told = told(seen, now);
    let parts = [began.unwrap_or_default(), told];
    let parts = parts.iter().filter(|part| !part.is_empty()).cloned();
    parts.collect::<Vec<_>>().join("  ")
}

pub(crate) fn color(state: BlockState) -> Hsla {
    match state {
        BlockState::Runs => theme::runs(),
        BlockState::Done => theme::succeeded(),
        BlockState::Failed(_) => theme::failed(),
    }
}

/// So many columns at the right of a row have no letters.
pub(crate) fn room(snapshot: &Snapshot, row: u16) -> u16 {
    let runs = snapshot.rows.get(usize::from(row)).map(|row| &row.runs);
    let end = runs.and_then(|runs| runs.last());
    let end = end.map_or(0, |run| run.column + run.width);
    let cursor = snapshot.cursor.filter(|cursor| cursor.line == row);
    let end = cursor.map_or(end, |cursor| end.max(cursor.column + cursor.width));
    snapshot.size.columns.saturating_sub(end)
}

/// So many columns something takes, with a free one before it.
pub(crate) fn columns(width: Pixels, cell: Pixels) -> u16 {
    theme::whole((width / cell).ceil()).saturating_add(1)
}

/// The first row of a block where so many columns are free. The command above covers a row.
pub(crate) fn free_row(snapshot: &Snapshot, seen: &Seen, needed: u16) -> Option<u16> {
    let covered = u16::from(snapshot.above.is_some() && snapshot.offset > 0);
    (seen.first.max(covered)..=seen.last).find(|row| room(snapshot, *row) >= needed)
}

#[cfg(test)]
mod tests {
    use rmote_terminal::{Colors, Screen, Size};

    use super::*;

    fn seen(state: BlockState, seconds: u64) -> Seen {
        Seen {
            id: 1,
            first: 0,
            last: 2,
            has_head: true,
            state,
            began: SystemTime::UNIX_EPOCH,
            lasted: (state != BlockState::Runs).then(|| Duration::from_secs(seconds)),
            hidden: 0,
        }
    }

    #[test]
    fn a_failed_command_is_told_in_words() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(18);
        let told = |state, seconds| told(&seen(state, seconds), now);
        assert_eq!(
            told(BlockState::Failed(127), 0),
            "exit 127, command not found"
        );
        assert_eq!(told(BlockState::Failed(1), 23), "23 s, exit 1");
        assert_eq!(told(BlockState::Done, 41), "41 s");
        assert_eq!(told(BlockState::Done, 0), "");
        assert_eq!(told(BlockState::Runs, 0), "running, 18 s");
        let folded = Seen {
            hidden: 12,
            ..seen(BlockState::Done, 185)
        };
        assert_eq!(super::told(&folded, now), "12 lines hidden, 3 min 5 s");
        assert_eq!(
            note(&folded, now, &TimeZone::UTC),
            "00:00  12 lines hidden, 3 min 5 s"
        );
        assert_eq!(
            note(&seen(BlockState::Done, 0), now, &TimeZone::UTC),
            "00:00"
        );
    }

    #[test]
    fn known_codes_have_names() {
        for code in [126, 127, 130, 137, 139, 143] {
            assert!(ended_with(code).starts_with(&format!("exit {code}, ")));
        }
        // Every program means something else by these.
        assert_eq!(ended_with(1), "exit 1");
        assert_eq!(ended_with(2), "exit 2");
        assert_eq!(
            lasts(Duration::from_secs(7440)).as_deref(),
            Some("2 h 4 min")
        );
    }

    #[test]
    fn letters_are_never_covered() {
        let mut screen = Screen::new(Size::new(20, 4), Colors::default());
        screen.feed(
            "$ a long command 123\r\nshort\r\n\x1b[41mfull red\x1b[K\x1b[0m\r\n$ ".as_bytes(),
        );
        let snapshot = screen.snapshot();
        let rooms: Vec<_> = (0..4).map(|row| room(&snapshot, row)).collect();
        assert_eq!(rooms, [0, 15, 0, 17]);
        let seen = seen(BlockState::Done, 0);
        assert_eq!(free_row(&snapshot, &seen, 10), Some(1));
        assert_eq!(free_row(&snapshot, &seen, 16), None);
        assert_eq!(columns(theme::BLOCK_ICON, theme::BLOCK_STRIPE), 6);
    }
}
