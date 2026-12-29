//! How fast output becomes a screen, and how long the window waits for a picture: `just measure`.
#![allow(clippy::print_stdout, reason = "the numbers are what it is for")]

use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use rmote_terminal::{Colors, Extent, Screen, Size, Spot, Way};

const PIECE: usize = 64 * 1024;
const ALL: usize = 100 * 1024 * 1024;

fn speed(screen: &mut Screen, text: &str) -> f64 {
    let start = Instant::now();
    let mut fed = 0;
    while fed < ALL {
        for piece in text.as_bytes().chunks(PIECE) {
            black_box(screen.feed(piece));
            fed += piece.len();
        }
    }
    fed as f64 / 1024. / 1024. / start.elapsed().as_secs_f64()
}

fn main() {
    let mut text = String::new();
    for line in 0u32.. {
        if text.len() >= PIECE * 16 {
            break;
        }
        let (color, shade) = (31 + line % 7, line % 256);
        text += &format!(
            "\x1b[{color}m{line:>8}\x1b[0m drwxr-xr-x \x1b[1;38;5;{shade}mfolder-{line}\x1b[0m \
             \x1b[48;2;20;{shade};90mсервер {line}\x1b[0m some more plain words to fill the line\r\n"
        );
    }
    // The same as the answers of commands with a hundred lines each.
    let mut commands = String::new();
    for (ix, line) in text.split_inclusive('\n').enumerate() {
        if ix % 100 == 0 {
            commands += "\x1b]133;D;0;word\x07\x1b]133;A;word\x07$ \x1b]133;B;word\x07ls\r\n\x1b]133;C;word\x07";
        }
        commands += line;
    }
    let mut screen = Screen::new(Size::new(200, 60), Colors::default());
    screen.listen_for("word".to_owned());
    for _ in 0..3 {
        println!("feed      {:>8.0} MB/s", speed(&mut screen, &text));
        println!("commands  {:>8.0} MB/s", speed(&mut screen, &commands));
    }

    let mut times: Vec<Duration> = (0..1000)
        .map(|_| {
            let start = Instant::now();
            black_box(screen.snapshot());
            start.elapsed()
        })
        .collect();
    times.sort();
    println!(
        "snapshot  {:>8.2?} median, {:.2?} 99%",
        times[500], times[990]
    );

    // The whole past, for a text that is not there.
    let start = Instant::now();
    assert!(!screen.find("no such text", Way::Older));
    println!("find      {:>8.2?}", start.elapsed());

    let spot = |line| Spot {
        line,
        column: 0,
        is_right_half: false,
    };
    screen.scroll_to(usize::MAX);
    screen.select(spot(0), Extent::Letters);
    screen.scroll_to_end();
    screen.select_to(spot(59));
    let start = Instant::now();
    let length = screen.selected_text().map_or(0, |text| text.len());
    println!("copy all  {:>8.2?} for {length} bytes", start.elapsed());
}
