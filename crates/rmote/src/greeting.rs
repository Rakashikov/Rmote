//! What a terminal says first on a server: where one is, on which way, and what is at hand.

use rmote_core::{Address, ProxyKind, Route};

/// Everything in it is known, nothing is guessed.
pub(crate) struct Facts<'a> {
    pub address: &'a Address,
    /// Who signed in, when the address does not say it.
    pub user: Option<&'a str>,
    pub route: &'a Route,
    pub compression: bool,
    pub has_files: bool,
    /// Everything is written into this file.
    pub record: Option<String>,
}

const FRAME: u8 = 33;
const NAME: u8 = 32;
const PLACE: u8 = 35;
const KEYS: u8 = 36;
const QUIET: u8 = 90;

/// A piece of a line and its colour. 0 is the usual one.
type Piece = (u8, String);

fn piece(color: u8, text: impl Into<String>) -> Piece {
    // A name must not be able to say something to the terminal.
    let text: String = text.into();
    (color, text.chars().filter(|it| !it.is_control()).collect())
}

fn width(line: &[Piece]) -> usize {
    line.iter().map(|(_, text)| text.chars().count()).sum()
}

fn lines(facts: &Facts) -> Vec<Vec<Piece>> {
    let address = facts.address;
    let mut place = address.host.clone();
    if let Some(user) = address.user.as_deref().or(facts.user) {
        place = format!("{user}@{place}");
    }
    if address.port != 22 {
        place = format!("{place}, port {}", address.port);
    }
    let yes = || piece(NAME, "\u{2713} ");
    let no = || piece(QUIET, "- ");
    let fact = |name: &str, is_on: bool, text: String| {
        let sign = if is_on { yes() } else { no() };
        let color = if is_on { 0 } else { QUIET };
        vec![piece(0, format!("  {name:<13}")), sign, piece(color, text)]
    };
    let proxy = facts.route.proxy.as_ref().map(|proxy| {
        let kind = match proxy.kind {
            ProxyKind::Socks5 => "SOCKS5",
            ProxyKind::Http => "HTTP",
        };
        format!("{kind} proxy {}", proxy.address.host)
    });
    let hops = facts.route.hops.iter().map(|hop| hop.name.clone());
    let between: Vec<_> = proxy.into_iter().chain(hops).collect();
    let way = if between.is_empty() {
        "Straight from this computer".to_owned()
    } else {
        format!("Through {}", between.join(", then "))
    };
    let mut lines = vec![
        vec![piece(0, "SSH session to "), piece(PLACE, place)],
        fact("Way", true, way),
        fact("Server key", true, "The one that you trust".to_owned()),
        if facts.compression {
            fact("Compression", true, "Asked for".to_owned())
        } else {
            fact("Compression", false, "Off".to_owned())
        },
        if facts.has_files {
            fact("Files", true, "Beside the terminal".to_owned())
        } else {
            fact("Files", false, "Not shown".to_owned())
        },
    ];
    if let Some(record) = &facts.record {
        lines.push(fact("Record", true, record.clone()));
    }
    lines.push(Vec::new());
    lines.push(vec![
        piece(KEYS, "Ctrl+K"),
        piece(0, " finds servers and commands, "),
        piece(KEYS, "Ctrl+Shift+E"),
        piece(0, " the files"),
    ]);
    lines
}

/// For a terminal of so many columns.
pub(crate) fn greeting(facts: &Facts, columns: usize) -> Vec<u8> {
    let title = concat!("RMote ", env!("CARGO_PKG_VERSION"));
    let lines = lines(facts);
    let inside = lines.iter().map(|line| width(line)).max().unwrap_or(0) + 4;
    let paint = |line: &[Piece]| {
        let pieces = line.iter().map(|(color, text)| match color {
            0 => text.clone(),
            color => format!("\x1b[{color}m{text}\x1b[0m"),
        });
        pieces.collect::<String>()
    };
    let mut said = String::new();
    // A frame that does not fit would only be a heap of lines.
    if inside + 4 > columns {
        for line in std::iter::once(vec![piece(NAME, title)]).chain(lines) {
            said += &paint(&line);
            said += "\r\n";
        }
        return (said + "\r\n").into_bytes();
    }
    let side = format!("\x1b[{FRAME}m\u{2502}\x1b[0m");
    let edge = |from: char, to: char| {
        let line = "\u{2500}".repeat(inside);
        format!("  \x1b[{FRAME}m{from}{line}{to}\x1b[0m\r\n")
    };
    let mut row = |line: &[Piece], before: usize| {
        let after = inside.saturating_sub(before + width(line));
        let (before, after) = (" ".repeat(before), " ".repeat(after));
        said += &format!("  {side}{before}{}{after}{side}\r\n", paint(line));
    };
    let title = [piece(NAME, title)];
    row(&title, (inside - width(&title)) / 2);
    row(&[], 0);
    for line in &lines {
        row(line, 2);
    }
    let (above, below) = (edge('\u{250c}', '\u{2510}'), edge('\u{2514}', '\u{2518}'));
    format!("{above}{said}{below}\r\n").into_bytes()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

    use rmote_core::{Hop, Way};

    use super::*;

    /// As it is read, without its colours.
    fn read(facts: &Facts, columns: usize) -> Vec<String> {
        let text = String::from_utf8(greeting(facts, columns)).unwrap();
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

    fn facts<'a>(address: &'a Address, route: &'a Route) -> Facts<'a> {
        Facts {
            address,
            user: None,
            route,
            compression: false,
            has_files: true,
            record: None,
        }
    }

    #[test]
    fn it_tells_where_one_is_in_an_even_frame() {
        let (address, route) = ("me@web:2222".parse().unwrap(), Route::default());
        let rows = read(&facts(&address, &route), 80);
        let framed: Vec<_> = rows.iter().filter(|row| !row.is_empty()).collect();
        let wide = framed[0].chars().count();
        assert!(
            framed.iter().all(|row| row.chars().count() == wide),
            "{rows:#?}"
        );
        let text = rows.join("\n");
        assert!(text.contains("SSH session to me@web, port 2222"), "{text}");
        assert!(text.contains("Straight from this computer"), "{text}");
        assert!(text.contains("Beside the terminal"), "{text}");
    }

    #[test]
    fn it_tells_who_and_which_way() {
        let address = "web".parse().unwrap();
        let route = Route {
            hops: vec![Hop {
                name: "bastion".to_owned(),
                address: "me@jump".parse().unwrap(),
                way: Way::Any,
                credential: None,
            }],
            ..Route::default()
        };
        let facts = Facts {
            user: Some("deploy"),
            ..facts(&address, &route)
        };
        let text = read(&facts, 80).join("\n");
        assert!(text.contains("SSH session to deploy@web"), "{text}");
        assert!(text.contains("Through bastion"), "{text}");
    }

    #[test]
    fn a_narrow_terminal_gets_no_frame() {
        let (address, route) = ("me@web".parse().unwrap(), Route::default());
        let text = read(&facts(&address, &route), 40).join("\n");
        assert!(
            text.contains("me@web") && !text.contains('\u{2502}'),
            "{text}"
        );
    }

    #[test]
    fn a_name_cannot_command_the_terminal() {
        let (address, route) = ("web".parse().unwrap(), Route::default());
        let facts = Facts {
            user: Some("a\x1b]0;x\x07b"),
            ..facts(&address, &route)
        };
        let bytes = greeting(&facts, 80);
        assert!(!bytes.contains(&7));
    }
}
