//! What a terminal says first on a server: where one is, how the server is, and what needs somebody.

use std::time::Duration;

use rmote_core::{Address, Health, ProxyKind, Room, Route};
use rmote_terminal::Size;

/// Everything in it is known, nothing is guessed.
pub(crate) struct Facts {
    /// As the list calls the server.
    pub name: String,
    pub address: Address,
    /// Who signs in, when it is not the one of the address.
    pub user: Option<String>,
    pub route: Route,
    /// Everything is written into this file.
    pub record: Option<String>,
    /// `None` when the server did not say it.
    pub health: Option<Health>,
}

// Colours of the terminal, so that they follow its look.
const RED: u8 = 31;
const GREEN: u8 = 32;
const AMBER: u8 = 33;
const PLACE: u8 = 36;
const QUIET: u8 = 90;
const STRONG: u8 = 1;

/// Between the edges. More would only be harder to read.
const WIDEST: usize = 72;
/// Below this a frame would be mostly air and broken lines.
const NARROWEST: usize = 40;
const LABEL: usize = 12;
const BAR: usize = 12;

/// A piece of a line and its colour. 0 is the usual one.
type Piece = (u8, String);
type Line = Vec<Piece>;
/// The lower the number, the sooner it goes when the terminal has too few lines.
type Ranked = (u8, Line);

/// It is there however small the terminal is.
const MUST: u8 = 9;

fn piece(color: u8, text: impl Into<String>) -> Piece {
    // A name must not be able to say something to the terminal.
    let text: String = text.into();
    (color, text.chars().filter(|it| !it.is_control()).collect())
}

fn width(line: &[Piece]) -> usize {
    line.iter().map(|(_, text)| text.chars().count()).sum()
}

/// Cuts a line that is too long.
fn fit(line: Line, room: usize) -> Line {
    if width(&line) <= room {
        return line;
    }
    let mut left = room.saturating_sub(1);
    let mut fitting = Vec::new();
    for (color, text) in line {
        let short: String = text.chars().take(left).collect();
        left -= short.chars().count();
        fitting.push((color, short));
    }
    fitting.push((0, "\u{2026}".to_owned()));
    fitting
}

/// What needs somebody must be read to its end, so it goes on in the next line.
fn wrapped(text: &str, room: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let Some(line) = lines.last_mut() else {
            break;
        };
        if line.is_empty() {
            word.clone_into(line);
        } else if line.chars().count() + 1 + word.chars().count() <= room {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(word.to_owned());
        }
    }
    lines
}

fn size(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss, reason = "one digit is shown")]
    let mut size = bytes as f64 / 1024. / 1024.;
    let mut unit = "MB";
    for next in ["GB", "TB", "PB"] {
        if size < 1000. {
            break;
        }
        size /= 1024.;
        unit = next;
    }
    if size < 10. {
        format!("{size:.1} {unit}")
    } else {
        format!("{size:.0} {unit}")
    }
}

fn time(up: Duration) -> String {
    let minutes = up.as_secs() / 60;
    let (days, hours) = (minutes / 60 / 24, minutes / 60 % 24);
    match (days, hours) {
        (0, 0) => format!("{} min", minutes.max(1)),
        (0, hours) => format!("{hours} h {} min", minutes % 60),
        (1, hours) => format!("1 day {hours} h"),
        (days, hours) => format!("{days} days {hours} h"),
    }
}

fn row(label: &str, value: Line) -> Line {
    let mut row = vec![piece(QUIET, format!("{label:<LABEL$}"))];
    row.extend(value);
    row
}

/// `percent` may be more than 100. The bar is full then.
fn bar(label: &str, percent: u64, text: String) -> Line {
    let color = match percent {
        0..75 => GREEN,
        75..90 => AMBER,
        _ => RED,
    };
    let full = usize::try_from(percent.min(100)).unwrap_or(100);
    // A little is not nothing.
    let full = (full * BAR).div_ceil(100);
    row(
        label,
        vec![
            piece(color, "\u{2501}".repeat(full)),
            piece(QUIET, "\u{2500}".repeat(BAR - full)),
            piece(0, format!("  {text}")),
        ],
    )
}

fn room(label: &str, room: Room) -> Line {
    let percent = room.percent();
    let text = format!("{percent}%, {} of {}", size(room.used), size(room.total));
    bar(label, percent, text)
}

fn place(facts: &Facts) -> Vec<Line> {
    let address = &facts.address;
    let mut place = address.host.clone();
    if let Some(user) = facts.user.as_ref().or(address.user.as_ref()) {
        place = format!("{user}@{place}");
    }
    if address.port != 22 {
        place = format!("{place}, port {}", address.port);
    }
    let proxy = facts.route.proxy.as_ref().map(|proxy| {
        let kind = match proxy.kind {
            ProxyKind::Socks5 => "SOCKS5",
            ProxyKind::Http => "HTTP",
        };
        format!("{kind} proxy {}", proxy.address.host)
    });
    let hops = facts.route.hops.iter().map(|hop| hop.name.clone());
    let between: Vec<_> = proxy.into_iter().chain(hops).collect();
    let mut lines = vec![vec![piece(PLACE, place)]];
    if !between.is_empty() {
        let way = format!("Through {}", between.join(", then "));
        lines.push(vec![piece(0, way)]);
    }
    if let Some(record) = &facts.record {
        lines.push(vec![piece(0, format!("Recorded in {record}"))]);
    }
    lines
}

fn state(health: &Health) -> Vec<Ranked> {
    let mut lines = Vec::new();
    let text = |text: &str| vec![piece(0, text)];
    if let Some(system) = &health.system {
        lines.push((8, row("System", text(system))));
    }
    if let Some(kernel) = &health.kernel {
        lines.push((1, row("Kernel", text(kernel))));
    }
    if let Some(processor) = &health.processor {
        lines.push((2, row("Processor", text(processor))));
    }
    if let Some(machine) = &health.machine {
        lines.push((1, row("Inside", text(machine))));
    }
    if !health.addresses.is_empty() {
        lines.push((4, row("Addresses", text(&some(&health.addresses, 3)))));
    }
    if !health.ports.is_empty() {
        lines.push((5, row("Open ports", text(&some(&health.ports, 8)))));
    }
    if let Some(clock) = &health.clock {
        lines.push((2, row("Clock", text(clock))));
    }
    if let Some(up) = health.up {
        let users = match health.users {
            Some(1) => ", 1 user signed in".to_owned(),
            Some(count @ 2..) => format!(", {count} users signed in"),
            _ => String::new(),
        };
        lines.push((7, row("Up", text(&format!("{}{users}", time(up))))));
    }
    if let Some([load, ..]) = health.load {
        let line = match health.cores.filter(|cores| *cores > 0) {
            Some(cores) => {
                let share = f64::from(load) / f64::from(cores) * 100.;
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a load is small, and never below nothing"
                )]
                let percent = share as u64;
                let on = if cores == 1 { "core" } else { "cores" };
                bar("Load", percent, format!("{load:.2} on {cores} {on}"))
            }
            None => row("Load", text(&format!("{load:.2}"))),
        };
        lines.push((8, line));
    }
    // What is nearly full stays, the rest may go.
    let rank = |room: &Room, calm: u8| if room.percent() >= 75 { MUST } else { calm };
    if let Some(memory) = health.memory {
        lines.push((MUST, room("Memory", memory)));
    }
    if let Some(swap) = health.swap {
        lines.push((rank(&swap, 1), room("Swap", swap)));
    }
    for (ix, disk) in health.disks.iter().take(3).enumerate() {
        let calm = if ix == 0 { MUST } else { 4 };
        let label = format!("Disk {}", disk.place);
        let label: String = label.chars().take(LABEL - 1).collect();
        lines.push((rank(&disk.room, calm), room(&label, disk.room)));
    }
    lines
}

/// What works there, and who was there.
fn life(health: &Health) -> Vec<Ranked> {
    let mut lines = Vec::new();
    let mut tell =
        |rank: u8, label: &str, text: String| lines.push((rank, row(label, vec![piece(0, text)])));
    if let Some(count) = health.processes {
        tell(1, "Processes", count.to_string());
    }
    if !health.busy.is_empty() {
        let busy = health.busy.iter();
        let busy: Vec<_> = busy
            .map(|(name, share)| format!("{name} {share:.0}%"))
            .collect();
        tell(5, "Busiest", busy.join(", "));
    }
    if !health.heavy.is_empty() {
        let heavy = health.heavy.iter();
        let heavy: Vec<_> = heavy
            .map(|(name, took)| format!("{name} {}", size(*took)))
            .collect();
        tell(3, "Largest", heavy.join(", "));
    }
    match health.containers {
        None | Some(0) => {}
        Some(1) => tell(4, "Docker", "1 container runs".to_owned()),
        Some(count) => tell(4, "Docker", format!("{count} containers run")),
    }
    if let Some(last) = &health.last {
        tell(6, "Last time", last.clone());
    }
    let refused = match health.wrong {
        None | Some(0) => return lines,
        Some(1) => "1 wrong password since yesterday".to_owned(),
        Some(count) => format!("{count} wrong passwords since yesterday"),
    };
    tell(6, "Refused", refused);
    lines
}

/// Lets go of what matters least until the rest can be seen at once, with the edges between the
/// parts, the line of the shell, and the question about the password that comes above.
fn shorten(parts: &mut Vec<Vec<Ranked>>, lines: usize) {
    loop {
        parts.retain(|part| !part.is_empty());
        let needed = parts.iter().map(|part| part.len() + 1).sum::<usize>() + 5;
        let ranks = parts.iter().flatten().map(|(rank, _)| *rank);
        let least = ranks.min().filter(|rank| *rank < MUST);
        let Some(least) = least.filter(|_| needed > lines) else {
            return;
        };
        let part = parts.iter_mut().rev().find_map(|part| {
            let ix = part.iter().rposition(|(rank, _)| *rank == least)?;
            Some((part, ix))
        });
        let Some((part, ix)) = part else {
            return;
        };
        part.remove(ix);
    }
}

/// The first ones, and how many more there are.
fn some<T: ToString>(all: &[T], most: usize) -> String {
    let shown: Vec<_> = all.iter().take(most).map(T::to_string).collect();
    match all.len().saturating_sub(most) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

fn needs(health: &Health, width: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    for need in &health.needs {
        let (sign, color) = if need.is_urgent {
            ("! ", RED)
        } else {
            ("\u{2022} ", AMBER)
        };
        for (ix, text) in wrapped(&need.text, width.saturating_sub(2))
            .into_iter()
            .enumerate()
        {
            let sign = if ix == 0 { sign } else { "  " };
            lines.push(vec![piece(color, sign), piece(0, text)]);
        }
    }
    lines
}

fn paint(line: &[Piece]) -> String {
    let pieces = line.iter().map(|(color, text)| match color {
        0 => text.clone(),
        color => format!("\x1b[{color}m{text}\x1b[0m"),
    });
    pieces.collect()
}

pub(crate) fn greeting(facts: &Facts, screen: Size) -> Vec<u8> {
    // Two before the frame, its sides, and one free column at the end.
    let inside = usize::from(screen.columns).saturating_sub(5).min(WIDEST);
    let is_framed = inside >= NARROWEST;
    let width_of_text = if is_framed {
        inside - 4
    } else {
        inside.max(20)
    };
    let title = piece(STRONG, facts.name.clone());
    let version = concat!("RMote ", env!("CARGO_PKG_VERSION"));
    let must = |lines: Vec<Line>| lines.into_iter().map(|line| (MUST, line)).collect();
    let mut parts: Vec<Vec<Ranked>> = vec![must(place(facts))];
    if let Some(health) = &facts.health {
        parts.push(state(health));
        parts.push(life(health));
        parts.push(must(needs(health, width_of_text)));
    }
    let is_well = facts.health.as_ref().is_some_and(|health| {
        // Whoever told nothing may still need a lot.
        health.needs.is_empty() && health.memory.is_some() && !health.disks.is_empty()
    });
    if is_well {
        let well = vec![piece(GREEN, "\u{2713} Nothing needs you")];
        parts.push(must(vec![well]));
    }
    shorten(&mut parts, usize::from(screen.lines));
    let needs_somebody = facts.health.as_ref().is_some_and(|it| !it.needs.is_empty());
    let last = parts.len().saturating_sub(1);
    let mut said = String::new();
    if !is_framed {
        said += &format!("{}\r\n", paint(&[title]));
        for (_, line) in parts.into_iter().flatten() {
            said += &format!("{}\r\n", paint(&fit(line, width_of_text)));
        }
        return (said + "\r\n").into_bytes();
    }
    let edge = |from: char, name: Option<Piece>, end: &str, to: char| {
        let mut line = vec![piece(QUIET, format!("{from}\u{2500}"))];
        let mut taken = 1;
        if let Some(name) = name {
            let name = fit(vec![name], inside.saturating_sub(end.chars().count() + 8));
            taken += width(&name) + 2;
            line.push(piece(0, " "));
            line.extend(name);
            line.push(piece(0, " "));
        }
        let end = if end.is_empty() {
            String::new()
        } else {
            format!(" {end} \u{2500}")
        };
        let rest = inside.saturating_sub(taken + end.chars().count());
        line.push(piece(
            QUIET,
            format!("{}{end}{to}", "\u{2500}".repeat(rest)),
        ));
        format!("  {}\r\n", paint(&line))
    };
    let side = paint(&[piece(QUIET, "\u{2502}")]);
    said += &edge('\u{250c}', Some(title), version, '\u{2510}');
    for (ix, part) in parts.into_iter().enumerate() {
        if ix > 0 {
            let name = (ix == last && needs_somebody).then(|| piece(AMBER, "Needs attention"));
            said += &edge('\u{251c}', name, "", '\u{2524}');
        }
        for (_, line) in part {
            let line = fit(line, width_of_text);
            let after = " ".repeat(inside.saturating_sub(2 + width(&line)));
            said += &format!("  {side}  {}{after}{side}\r\n", paint(&line));
        }
    }
    said += &edge('\u{2514}', None, "", '\u{2518}');
    (said + "\r\n").into_bytes()
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::indexing_slicing,
        reason = "a failed setup must fail the test"
    )]

    use rmote_core::{Disk, Hop, Need, Way};

    use super::*;

    /// As it is read, without its colours.
    fn read(facts: &Facts, columns: u16) -> Vec<String> {
        plain(facts, columns, 60)
    }

    fn plain(facts: &Facts, columns: u16, lines: u16) -> Vec<String> {
        let screen = Size { columns, lines };
        let text = String::from_utf8(greeting(facts, screen)).unwrap();
        let mut plain = String::new();
        let mut is_color = false;
        for sign in text.chars() {
            match sign {
                '\x1b' => is_color = true,
                'm' if is_color => is_color = false,
                _ if is_color => {}
                _ => plain.push(sign),
            }
        }
        plain.lines().map(str::to_owned).collect()
    }

    fn facts(address: &str) -> Facts {
        Facts {
            name: "web-01".to_owned(),
            address: address.parse().unwrap(),
            user: None,
            route: Route::default(),
            record: None,
            health: None,
        }
    }

    fn health() -> Health {
        let room = |used: u64, total: u64| Room {
            used: used << 30,
            total: total << 30,
        };
        Health {
            system: Some("Ubuntu 24.04.3 LTS".to_owned()),
            kernel: Some("Linux 6.8.0-101-generic x86_64".to_owned()),
            up: Some(Duration::from_secs(1_053_012)),
            load: Some([0.64, 0.5, 0.4]),
            cores: Some(4),
            processes: Some(298),
            memory: Some(room(2, 8)),
            swap: None,
            disks: vec![Disk {
                place: "/".to_owned(),
                room: room(30, 57),
            }],
            users: Some(1),
            addresses: vec!["192.168.156.38".to_owned(), "10.8.0.1".to_owned()],
            processor: Some("Intel Xeon Silver 4310".to_owned()),
            machine: Some("kvm".to_owned()),
            clock: Some("Tue 29 Dec 15:17 +05".to_owned()),
            last: Some("Mon Dec 28 17:36 from 10.0.0.7".to_owned()),
            wrong: Some(312),
            busy: vec![("php-fpm8.3".to_owned(), 17.5)],
            heavy: vec![("mysqld".to_owned(), 1 << 30)],
            containers: Some(3),
            ports: vec![22, 443],
            needs: Vec::new(),
        }
    }

    fn is_even(rows: &[String]) -> bool {
        let mut framed = rows.iter().filter(|row| !row.is_empty());
        let wide = framed.next().unwrap().chars().count();
        framed.all(|row| row.chars().count() == wide)
    }

    #[test]
    fn it_tells_how_the_server_is() {
        let mut facts = facts("me@web:2222");
        facts.health = Some(health());
        for columns in [60, 80, 200] {
            let rows = read(&facts, columns);
            assert!(is_even(&rows), "{rows:#?}");
            assert!(rows[0].chars().count() < usize::from(columns), "{rows:#?}");
            let text = rows.join("\n");
            for part in [
                "web-01",
                "me@web, port 2222",
                "Ubuntu 24.04.3 LTS",
                "12 days 4 h, 1 user signed in",
                "0.64 on 4 cores",
                "25%, 2.0 GB of 8.0 GB",
                "53%, 30 GB of 57 GB",
                "Nothing needs you",
                "Intel Xeon Silver 4310",
                "Tue 29 Dec 15:17 +05",
                "Mon Dec 28 17:36 from 10.0.0.7",
                "312 wrong passwords since yesterday",
                "php-fpm8.3 18%",
                "mysqld 1.0 GB",
                "3 containers",
                "22, 443",
            ] {
                assert!(text.contains(part), "{part} is not in\n{text}");
            }
        }
    }

    #[test]
    fn what_needs_somebody_is_read_to_its_end() {
        let mut facts = facts("web");
        let long =
            "4 services have failed: a-very-long-name-of-a-service, another-long-name and 2 more";
        facts.health = Some(Health {
            needs: vec![Need {
                is_urgent: true,
                text: long.to_owned(),
            }],
            ..health()
        });
        let rows = read(&facts, 60);
        assert!(is_even(&rows), "{rows:#?}");
        let text = rows.join("\n");
        assert!(
            text.contains("Needs attention") && text.contains("and 2 more"),
            "{text}"
        );
        assert!(!text.contains("Nothing needs you"), "{text}");
    }

    #[test]
    fn it_fits_into_a_low_terminal_and_keeps_what_matters() {
        let mut facts = facts("me@web");
        facts.health = Some(Health {
            needs: vec![Need {
                is_urgent: true,
                text: "The service nginx has failed".to_owned(),
            }],
            ..health()
        });
        let rows = plain(&facts, 80, 18);
        // The shell needs the last one, and a question may take two.
        assert!(rows.len() < 16, "{rows:#?}");
        let text = rows.join("\n");
        for part in ["web-01", "Memory", "Disk /", "Ubuntu", "nginx has failed"] {
            assert!(text.contains(part), "{part} is not in\n{text}");
        }
        assert!(!text.contains("Kernel"), "{text}");
        assert!(read(&facts, 80).join("\n").contains("Kernel"));
    }

    #[test]
    fn a_silent_server_is_not_called_well() {
        let mut facts = facts("web");
        let text = read(&facts, 80).join("\n");
        assert!(!text.contains("Nothing needs you"), "{text}");
        facts.health = Some(Health {
            system: Some("Some system".to_owned()),
            ..Health::default()
        });
        let text = read(&facts, 80).join("\n");
        assert!(text.contains("Some system"), "{text}");
        assert!(!text.contains("Nothing needs you"), "{text}");
    }

    #[test]
    fn it_tells_who_and_which_way() {
        let mut facts = facts("web");
        facts.user = Some("deploy".to_owned());
        facts.route.hops = vec![Hop {
            name: "bastion".to_owned(),
            address: "me@jump".parse().unwrap(),
            way: Way::Any,
            credential: None,
        }];
        let text = read(&facts, 80).join("\n");
        assert!(text.contains("deploy@web"), "{text}");
        assert!(text.contains("Through bastion"), "{text}");
        // A credential signs in, whatever the address says.
        facts.address = "bob@web".parse().unwrap();
        let text = read(&facts, 80).join("\n");
        assert!(
            text.contains("deploy@web") && !text.contains("bob"),
            "{text}"
        );
    }

    #[test]
    fn a_narrow_terminal_gets_no_frame() {
        let mut facts = facts("me@web");
        facts.health = Some(health());
        let rows = read(&facts, 36);
        let text = rows.join("\n");
        assert!(
            text.contains("me@web") && !text.contains('\u{2502}'),
            "{text}"
        );
        assert!(rows.iter().all(|row| row.chars().count() <= 36), "{text}");
    }

    #[test]
    fn a_name_cannot_command_the_terminal() {
        let mut facts = facts("web");
        facts.name = "a\x1b]0;x\x07b".to_owned();
        facts.health = Some(Health {
            system: Some("\x1b]52;c;eA==\x07".to_owned()),
            ..Health::default()
        });
        let screen = Size {
            columns: 80,
            lines: 24,
        };
        assert!(!greeting(&facts, screen).contains(&7));
    }
}
