//! What servers write about the files in a folder. `MLSD` has rules. For `LIST` everybody does what
//! they want: most write like `ls -l`, those of Windows like `dir`.

use crate::{Kind, storage::About};

/// A name, and what is known about it.
pub(crate) type Entry = (Vec<u8>, About);

const DAY: i64 = 24 * 60 * 60;
const MONTHS: [&[u8]; 12] = [
    b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov", b"dec",
];

/// Days since 1970, by the calendar of today.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

fn time(year: i64, month: i64, day: i64, seconds: i64) -> Option<i64> {
    let is_date = (1970..=2105).contains(&year) && (1..=12).contains(&month);
    let is_day = (1..=31).contains(&day) && (0..=DAY).contains(&seconds);
    (is_date && is_day).then(|| days(year, month, day) * DAY + seconds)
}

fn year_of(now: i64) -> i64 {
    let days_now = now.div_euclid(DAY);
    let year = 1970 + days_now * 400 / 146_097;
    if days(year, 1, 1) > days_now {
        year - 1
    } else if days(year + 1, 1, 1) <= days_now {
        year + 1
    } else {
        year
    }
}

fn number<T: std::str::FromStr>(text: &[u8]) -> Option<T> {
    // Signs would be read as well.
    let is_number = !text.is_empty() && text.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(text)
        .ok()
        .filter(|_| is_number)?
        .parse()
        .ok()
}

fn is_name(name: &[u8]) -> bool {
    !matches!(name, b"" | b"." | b"..") && !name.contains(&b'/')
}

/// `20261228181200`, perhaps with parts of a second.
pub(crate) fn stamp(text: &[u8]) -> Option<u32> {
    let text = text.split(|byte| *byte == b'.').next()?;
    moment(text)?.try_into().ok()
}

pub(crate) fn moment(text: &[u8]) -> Option<i64> {
    if text.len() != 14 {
        return None;
    }
    let part = |from: usize, to: usize| number::<i64>(&text[from..to]);
    let seconds = part(8, 10)? * 3600 + part(10, 12)? * 60 + part(12, 14)?;
    time(part(0, 4)?, part(4, 6)?, part(6, 8)?, seconds)
}

/// A line of `MLSD`: `type=file;size=12;modify=20261228181200; name`. The name may be a whole path,
/// as with `MLST`.
pub(crate) fn facts(line: &[u8]) -> Option<Entry> {
    let space = line.iter().position(|byte| *byte == b' ')?;
    let (facts, name) = (&line[..space], &line[space + 1..]);
    let mut about = About::default();
    let mut has_kind = false;
    about.has_size = false;
    let mut number_of = [None, None];
    for fact in facts.split(|byte| *byte == b';') {
        let Some(sign) = fact.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let (what, value) = (fact[..sign].to_ascii_lowercase(), &fact[sign + 1..]);
        let small = value.to_ascii_lowercase();
        match &*what {
            b"type" => {
                has_kind = true;
                about.kind = match &*small {
                    b"file" => Kind::File,
                    // `MLST` may call a folder so.
                    b"dir" | b"cdir" | b"pdir" => Kind::Folder,
                    other if other.starts_with(b"os.unix=s") => {
                        let to = value.iter().position(|byte| *byte == b':');
                        about.leads_to = to.map(|to| value[to + 1..].to_vec());
                        Kind::Link
                    }
                    _ => Kind::Other,
                };
            }
            b"size" | b"sizd" => {
                let size = number(value);
                (about.size, about.has_size) = (size.unwrap_or(0), size.is_some());
            }
            b"modify" => about.modified = stamp(value),
            b"unix.mode" => {
                let mode = std::str::from_utf8(value).ok();
                let mode = mode.and_then(|mode| u32::from_str_radix(mode, 8).ok());
                about.mode = mode.map(|mode| mode & 0o7777);
            }
            b"unix.ownername" => about.owner = Some(crate::shown(value)),
            b"unix.groupname" => about.group = Some(crate::shown(value)),
            b"unix.uid" | b"unix.owner" => number_of[0] = Some(crate::shown(value)),
            b"unix.gid" | b"unix.group" => number_of[1] = Some(crate::shown(value)),
            _ => {}
        }
    }
    let [owner, group] = number_of;
    about.owner = about.owner.or(owner);
    about.group = about.group.or(group);
    (has_kind && !name.is_empty()).then(|| (name.to_vec(), about))
}

/// The same for an entry of a folder.
pub(crate) fn entry(line: &[u8]) -> Option<Entry> {
    let is_itself = |fact: &[u8]| {
        fact.eq_ignore_ascii_case(b"type=cdir") || fact.eq_ignore_ascii_case(b"type=pdir")
    };
    let mut facts_in = line.split(|byte| matches!(byte, b';' | b' '));
    if facts_in.any(is_itself) {
        return None;
    }
    facts(line).filter(|(name, _)| is_name(name))
}

/// A line of `LIST`. `now` is needed because recent files have no year.
pub(crate) fn line(line: &[u8], now: i64) -> Option<Entry> {
    let entry = if line.first()?.is_ascii_digit() {
        windows(line)
    } else {
        unix(line, now)
    };
    entry.filter(|(name, _)| is_name(name))
}

/// Words, and where each of them ends.
fn words(line: &[u8]) -> Vec<(&[u8], usize)> {
    let mut words = Vec::new();
    let mut start = None;
    for (ix, byte) in line.iter().chain([&b' ']).enumerate() {
        match (start, *byte == b' ') {
            (None, false) => start = Some(ix),
            (Some(from), true) => {
                words.push((&line[from..ix], ix));
                start = None;
            }
            _ => {}
        }
    }
    words
}

fn clock(text: &[u8]) -> Option<i64> {
    let mut parts = text.split(|byte| *byte == b':');
    let (hour, minute) = (number::<i64>(parts.next()?)?, number::<i64>(parts.next()?)?);
    let second = parts.next().map_or(Some(0), number)?;
    let is_time = hour < 24 && minute < 60 && second < 61;
    is_time.then_some(hour * 3600 + minute * 60 + second)
}

/// `Dec 28 18:12`, `28 Dec 2025` or `2026-12-28 18:12`.
fn date(words: &[(&[u8], usize)], now: i64) -> Option<(i64, usize)> {
    let word = |ix: usize| words.get(ix).map(|word| word.0);
    let first = word(0)?;
    if first.len() == 10 && first[4] == b'-' && first[7] == b'-' {
        let (year, month) = (number(&first[..4])?, number(&first[5..7])?);
        let time = time(year, month, number(&first[8..])?, clock(word(1)?)?)?;
        return Some((time, 2));
    }
    let month = |text: &[u8]| {
        let text = text.to_ascii_lowercase();
        let place = MONTHS.iter().position(|month| **month == text)?;
        i64::try_from(place + 1).ok()
    };
    let (month, day) = match month(first) {
        Some(month) => (month, number(word(1)?)?),
        None => (month(word(1)?)?, number(first)?),
    };
    let last = word(2)?;
    if last.contains(&b':') {
        let year = year_of(now);
        let this = time(year, month, day, clock(last)?)?;
        // Of the last months. A clock that is a little ahead is no reason for another year.
        let time = if this > now + DAY {
            time(year - 1, month, day, clock(last)?)?
        } else {
            this
        };
        return Some((time, 3));
    }
    Some((time(number(last)?, month, day, 0)?, 3))
}

fn unix(line: &[u8], now: i64) -> Option<Entry> {
    let kind = match line.first()? {
        b'-' => Kind::File,
        b'd' => Kind::Folder,
        b'l' => Kind::Link,
        b'b' | b'c' | b'p' | b's' | b'D' => Kind::Other,
        _ => return None,
    };
    let words = words(line);
    let rights = words.first()?.0;
    let mode = mode(rights.get(1..10)?)?;
    // The size stands before the date, and somebody before the size.
    let (place, (modified, length)) =
        (2..words.len()).find_map(|place| Some((place, date(&words[place..], now)?)))?;
    let size = number(words[place - 1].0)?;
    let mut people = &words[1..place - 1];
    if people
        .first()
        .is_some_and(|word| number::<u64>(word.0).is_some())
        && people.len() > 1
    {
        people = &people[1..];
    }
    let name_at = words.get(place + length - 1)?.1 + 1;
    let mut name = line.get(name_at..)?.to_vec();
    let mut leads_to = None;
    if kind == Kind::Link
        && let Some(arrow) = name.windows(4).position(|part| part == b" -> ")
    {
        leads_to = Some(name.split_off(arrow + 4));
        name.truncate(arrow);
    }
    let person = |ix: usize| {
        let word = people.get(ix)?.0;
        // The number of a device, not of a person.
        (!word.ends_with(b",")).then(|| crate::shown(word))
    };
    let about = About {
        kind,
        size: if kind == Kind::Other { 0 } else { size },
        modified: modified.try_into().ok(),
        mode: Some(mode),
        owner: person(0),
        group: person(1),
        leads_to,
        ..About::default()
    };
    Some((name, about))
}

/// `rwxr-sr-t`
fn mode(rights: &[u8]) -> Option<u32> {
    let mut mode = 0;
    for (ix, sign) in rights.iter().enumerate() {
        let bit = 0o400 >> ix;
        let special = [0o4000, 0o2000, 0o1000][ix / 3];
        mode |= match (ix % 3, sign) {
            (_, b'-') => 0,
            (0, b'r') | (1, b'w') | (2, b'x') => bit,
            (2, b's' | b't') => bit | special,
            (2, b'S' | b'T' | b'l' | b'L') => special,
            _ => return None,
        };
    }
    Some(mode)
}

/// `12-28-26  06:12PM       <DIR>          name`
fn windows(line: &[u8]) -> Option<Entry> {
    let words = words(line);
    let mut date = words.first()?.0.split(|byte| *byte == b'-');
    let (month, day) = (number(date.next()?)?, number(date.next()?)?);
    let year = date.next()?;
    let year = match (year.len(), number::<i64>(year)?) {
        (2, year) if year < 70 => year + 2000,
        (2, year) => year + 1900,
        (_, year) => year,
    };
    let clock_text = words.get(1)?.0.to_ascii_lowercase();
    let (text, half) = match clock_text.strip_suffix(b"pm") {
        Some(text) => (text, Some(12 * 3600)),
        None => match clock_text.strip_suffix(b"am") {
            Some(text) => (text, Some(0)),
            None => (&*clock_text, None),
        },
    };
    let seconds = match (clock(text)?, half) {
        // Twelve is the first hour of a half.
        (seconds, Some(half)) => seconds % (12 * 3600) + half,
        (seconds, None) => seconds,
    };
    let (what, end) = *words.get(2)?;
    let (kind, size) = match what {
        b"<DIR>" => (Kind::Folder, 0),
        b"<JUNCTION>" | b"<SYMLINKD>" | b"<SYMLINK>" => (Kind::Link, 0),
        size => (Kind::File, number(size)?),
    };
    let rest = line.get(end + 1..)?;
    let name = if kind == Kind::File {
        rest
    } else {
        rest.trim_ascii_start()
    };
    let about = About {
        kind,
        size,
        modified: time(year, month, day, seconds)?.try_into().ok(),
        ..About::default()
    };
    Some((name.to_vec(), about))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// December 31 of 2026, noon.
    const NOW: i64 = 1_798_718_400;

    fn at(text: &str) -> u32 {
        stamp(text.as_bytes()).unwrap()
    }

    fn listed(text: &str) -> (String, About) {
        let (name, about) = line(text.as_bytes(), NOW).unwrap();
        (String::from_utf8(name).unwrap(), about)
    }

    #[test]
    fn times_are_those_of_the_calendar() {
        assert_eq!(stamp(b"19700101000000"), Some(0));
        assert_eq!(stamp(b"20000229000000"), Some(951_782_400));
        assert_eq!(stamp(b"20261231120000.123"), Some(1_798_718_400));
        assert_eq!(stamp(b"20261331120000"), None);
        assert_eq!(stamp(b"2026"), None);
        assert_eq!(year_of(NOW), 2026);
        assert_eq!(year_of(NOW + DAY / 2), 2027);
        assert_eq!(year_of(0), 1970);
        assert_eq!(year_of(1_767_225_600), 2026);
        assert_eq!(year_of(1_767_225_599), 2025);
    }

    #[test]
    fn facts_are_read() {
        // ProFTPD.
        let line = b"modify=20261228181200;perm=adfrw;size=4711;type=file;unique=1U2;UNIX.group=33;UNIX.groupname=www;UNIX.mode=0644;UNIX.owner=0;UNIX.ownername=root; index of all.php";
        let (name, about) = entry(line).unwrap();
        assert_eq!(name, b"index of all.php");
        assert_eq!((about.kind, about.size), (Kind::File, 4711));
        assert_eq!(about.modified, Some(at("20261228181200")));
        assert_eq!(about.mode, Some(0o644));
        assert_eq!(about.owner.as_deref(), Some("root"));
        assert_eq!(about.group.as_deref(), Some("www"));
        // FileZilla Server.
        let (name, about) = entry(b"type=dir;modify=20261228181200;perms=cplem;  odd").unwrap();
        assert_eq!((&*name, about.kind), (&b" odd"[..], Kind::Folder));
        assert_eq!((about.mode, about.owner), (None, None));
        let link = entry(b"Type=OS.unix=slink:/var;Size=3; www").unwrap();
        assert_eq!(link.1.kind, Kind::Link);
        // The number, when there is no name.
        let (_, about) = entry(b"type=file;UNIX.uid=1001; a").unwrap();
        assert_eq!(about.owner.as_deref(), Some("1001"));
    }

    #[test]
    fn a_folder_does_not_contain_itself() {
        assert_eq!(entry(b"type=cdir; /home"), None);
        assert_eq!(entry(b"type=pdir; .."), None);
        assert_eq!(entry(b"type=dir; ."), None);
        assert_eq!(entry(b"type=file; ../../etc/passwd"), None);
        assert_eq!(entry(b"type=file;"), None);
        assert_eq!(entry(b"size=3; a"), None);
        // `MLST` answers with the whole path.
        assert_eq!(facts(b"type=file;size=3; /a/b").unwrap().0, b"/a/b");
        assert_eq!(facts(b"type=cdir; /a").unwrap().1.kind, Kind::Folder);
    }

    #[test]
    fn lines_of_unix_are_read() {
        let (name, about) = listed("-rw-r--r--   1 www-data www      4711 Dec 28 18:12 index.php");
        assert_eq!(name, "index.php");
        assert_eq!((about.kind, about.size), (Kind::File, 4711));
        assert_eq!(about.mode, Some(0o644));
        assert_eq!(about.modified, Some(at("20261228181200")));
        assert_eq!(about.owner.as_deref(), Some("www-data"));
        assert_eq!(about.group.as_deref(), Some("www"));

        let (name, about) = listed("drwxrwsr-t+ 12 0 0 4096 Feb  3  2024  two  words ");
        assert_eq!((&*name, about.kind), (" two  words ", Kind::Folder));
        assert_eq!(about.mode, Some(0o3775));
        assert_eq!(about.modified, Some(at("20240203000000")));
        assert_eq!(about.owner.as_deref(), Some("0"));

        let (name, about) = listed("lrwxrwxrwx 1 root root 9 Jan 5 10:00 www -> /var/www");
        assert_eq!((&*name, about.kind), ("www", Kind::Link));
        assert_eq!(about.modified, Some(at("20260105100000")));

        // Without a group, and without the number of links.
        let (name, about) = listed("-rw------- 1 me 12 Dec 28 18:12 a");
        assert_eq!((&*name, about.size), ("a", 12));
        assert_eq!((about.owner.as_deref(), about.group), (Some("me"), None));
        let (_, about) = listed("-rw------- me users 12 28 Dec 2025 a");
        assert_eq!(about.owner.as_deref(), Some("me"));
        assert_eq!(about.modified, Some(at("20251228000000")));
        let (name, about) = listed("-rw-r--r-- 1 me me 5 2026-12-28 18:12 b");
        assert_eq!((&*name, about.modified), ("b", Some(at("20261228181200"))));

        let (name, about) = listed("brw-rw---- 1 root disk 8, 0 Dec 28 18:12 sda");
        assert_eq!((&*name, about.kind, about.size), ("sda", Kind::Other, 0));
        // A name that looks like a date.
        assert_eq!(
            listed("-rw-r--r-- 1 me me 5 Dec 28 18:12 May 5 2020").0,
            "May 5 2020"
        );
    }

    #[test]
    fn a_file_from_last_year_has_no_year_either() {
        let february = 1_770_000_000;
        let (_, about) = line(b"-rw-r--r-- 1 a b 5 Dec 28 18:12 c", february).unwrap();
        assert_eq!(about.modified, Some(at("20251228181200")));
    }

    #[test]
    fn lines_of_windows_are_read() {
        let (name, about) = listed("12-28-26  06:12PM       <DIR>          my folder");
        assert_eq!((&*name, about.kind), ("my folder", Kind::Folder));
        assert_eq!(about.modified, Some(at("20261228181200")));
        let (name, about) = listed("02-03-2024  12:05AM                 4711 a b.txt");
        assert_eq!((&*name, about.size), ("a b.txt", 4711));
        assert_eq!(about.modified, Some(at("20240203000500")));
        assert_eq!(about.mode, None);
        assert_eq!(
            listed("02-03-99  18:05 1 a").1.modified,
            Some(at("19990203180500"))
        );
    }

    #[test]
    fn junk_is_passed_over() {
        for text in [
            "",
            "total 12",
            "-rw-r--r--",
            "drwxr-xr-x 1 a b 0 Dec 28 18:12 .",
            "drwxr-xr-x 1 a b 0 Dec 28 18:12 ..",
            "-rw-r--r-- 1 a b x Dec 28 18:12 c",
            "-rw-r--r-- 1 a b 1 Dec 28 18:12",
            "-rw-r--r-- 1 a b 1 Dec 28 18:12 ../c",
            "-rw-r--r-- 1 a b 1 Dec 99 18:12 c",
            "12-28-26",
            "12-28-26 06:12PM",
            "12-28-26 06:12PM <DIR>",
            "550 No such folder",
            "d",
            "ls: cannot open",
        ] {
            assert_eq!(line(text.as_bytes(), NOW), None, "{text}");
        }
        assert_eq!(facts(b""), None);
        assert_eq!(facts(b" "), None);
        assert_eq!(facts("type=file;size=я; я".as_bytes()).unwrap().1.size, 0);
    }
}
