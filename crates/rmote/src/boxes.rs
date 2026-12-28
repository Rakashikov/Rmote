//! Frames and blocks made of letters. The letters of a font are lower than a line of the terminal, so
//! frames would have gaps. These are drawn from edge to edge instead.

/// A filled part of a cell, in the units of its size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub opacity: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Arm {
    None,
    Light,
    Heavy,
    Double,
}

/// What goes from the middle to the top, right, bottom and left: nothing, one line, a heavy one or two.
const FRAMES: [(&str, [u8; 4]); 58] = [
    ("─", *b"0101"),
    ("━", *b"0202"),
    ("│", *b"1010"),
    ("┃", *b"2020"),
    ("┌╭", *b"0110"),
    ("┐╮", *b"0011"),
    ("└╰", *b"1100"),
    ("┘╯", *b"1001"),
    ("├", *b"1110"),
    ("┤", *b"1011"),
    ("┬", *b"0111"),
    ("┴", *b"1101"),
    ("┼", *b"1111"),
    ("┏", *b"0220"),
    ("┓", *b"0022"),
    ("┗", *b"2200"),
    ("┛", *b"2002"),
    ("┣", *b"2220"),
    ("┫", *b"2022"),
    ("┳", *b"0222"),
    ("┻", *b"2202"),
    ("╋", *b"2222"),
    ("═", *b"0303"),
    ("║", *b"3030"),
    ("╒", *b"0310"),
    ("╓", *b"0130"),
    ("╔", *b"0330"),
    ("╕", *b"0013"),
    ("╖", *b"0031"),
    ("╗", *b"0033"),
    ("╘", *b"1300"),
    ("╙", *b"3100"),
    ("╚", *b"3300"),
    ("╛", *b"1003"),
    ("╜", *b"3001"),
    ("╝", *b"3003"),
    ("╞", *b"1310"),
    ("╟", *b"3130"),
    ("╠", *b"3330"),
    ("╡", *b"1013"),
    ("╢", *b"3031"),
    ("╣", *b"3033"),
    ("╤", *b"0313"),
    ("╥", *b"0131"),
    ("╦", *b"0333"),
    ("╧", *b"1303"),
    ("╨", *b"3101"),
    ("╩", *b"3303"),
    ("╪", *b"1313"),
    ("╫", *b"3131"),
    ("╬", *b"3333"),
    ("╴", *b"0001"),
    ("╵", *b"1000"),
    ("╶", *b"0100"),
    ("╷", *b"0010"),
    ("╸", *b"0002"),
    ("╺", *b"0200"),
    ("╹", *b"2000"),
];

/// `None` when the font has to draw the letter. `line` is how thick a light line is.
pub fn parts(letter: char, width: f32, height: f32, line: f32) -> Option<Vec<Part>> {
    match letter {
        '\u{2500}'..='\u{257f}' => frame(letter, width, height, line),
        '\u{2580}'..='\u{259f}' => block(letter, width, height),
        _ => None,
    }
}

fn frame(letter: char, width: f32, height: f32, line: f32) -> Option<Vec<Part>> {
    let (_, arms) = FRAMES
        .iter()
        .find(|(letters, _)| letters.contains(letter))?;
    let [up, right, down, left] = arms.map(|arm| match arm {
        b'1' => Arm::Light,
        b'2' => Arm::Heavy,
        b'3' => Arm::Double,
        _ => Arm::None,
    });
    let across = (width / 2., height / 2.);
    let mut parts = Vec::new();
    // Every arm goes to the right here, and is turned to its place afterwards.
    let mut arm = |arm, before, after, opposite, length, turn: &dyn Fn(f32, f32) -> (f32, f32)| {
        for (from, side, thickness) in lines(arm, before, after, opposite, line) {
            let half = thickness / 2.;
            let (ax, ay) = turn(from, side - half);
            let (bx, by) = turn(length, side + half);
            parts.push(Part {
                left: ax.min(bx),
                top: ay.min(by),
                right: ax.max(bx),
                bottom: ay.max(by),
                opacity: 1.,
            });
        }
    };
    let (x, y) = across;
    arm(right, up, down, left, x, &|along, side| {
        (x + along, y + side)
    });
    arm(left, up, down, right, x, &|along, side| {
        (x - along, y + side)
    });
    arm(down, left, right, up, y, &|along, side| {
        (x + side, y + along)
    });
    arm(up, left, right, down, y, &|along, side| {
        (x + side, y - along)
    });
    Some(parts)
}

/// The lines of an arm: where each begins, how far beside the middle it lies, and how thick it is.
/// `before` and `after` are the arms across it, on the side of smaller and bigger numbers.
fn lines(arm: Arm, before: Arm, after: Arm, opposite: Arm, line: f32) -> Vec<(f32, f32, f32)> {
    let half = line / 2.;
    let gap = line;
    let is_double = |arm| arm == Arm::Double;
    let single = |thickness| {
        let from = match (is_double(before), is_double(after)) {
            // It ends at the two lines, unless it goes on behind them.
            (true, true) if opposite == Arm::None => gap - half,
            (true, true) => 0.,
            (false, false) if before == Arm::Heavy || after == Arm::Heavy => -line,
            (false, false) => -half,
            // It covers both lines that begin here.
            _ => -gap - half,
        };
        vec![(from, 0., thickness)]
    };
    match arm {
        Arm::None => Vec::new(),
        Arm::Light => single(line),
        Arm::Heavy => single(line * 2.),
        Arm::Double => {
            // Each of the two meets the nearer line on its own side, or else the farther one.
            let from = |near, far| {
                if is_double(near) {
                    gap - half
                } else if is_double(far) {
                    -gap - half
                } else {
                    -half
                }
            };
            vec![
                (from(before, after), -gap, line),
                (from(after, before), gap, line),
            ]
        }
    }
}

fn block(letter: char, width: f32, height: f32) -> Option<Vec<Part>> {
    let part = |left: f32, top: f32, right: f32, bottom: f32| Part {
        left: width * left,
        top: height * top,
        right: width * right,
        bottom: height * bottom,
        opacity: 1.,
    };
    let shade = |opacity| {
        vec![Part {
            opacity,
            ..part(0., 0., 1., 1.)
        }]
    };
    // From the top left to the bottom right one.
    let quarters = |filled: [bool; 4]| {
        [(0., 0.), (0.5, 0.), (0., 0.5), (0.5, 0.5)]
            .into_iter()
            .zip(filled)
            .filter(|(_, is_filled)| *is_filled)
            .map(|((left, top), _)| part(left, top, left + 0.5, top + 0.5))
            .collect()
    };
    const NO: bool = false;
    const YES: bool = true;
    Some(match letter {
        '▀' => vec![part(0., 0., 1., 0.5)],
        '▁' => vec![part(0., 7. / 8., 1., 1.)],
        '▂' => vec![part(0., 6. / 8., 1., 1.)],
        '▃' => vec![part(0., 5. / 8., 1., 1.)],
        '▄' => vec![part(0., 4. / 8., 1., 1.)],
        '▅' => vec![part(0., 3. / 8., 1., 1.)],
        '▆' => vec![part(0., 2. / 8., 1., 1.)],
        '▇' => vec![part(0., 1. / 8., 1., 1.)],
        '█' => vec![part(0., 0., 1., 1.)],
        '▉' => vec![part(0., 0., 7. / 8., 1.)],
        '▊' => vec![part(0., 0., 6. / 8., 1.)],
        '▋' => vec![part(0., 0., 5. / 8., 1.)],
        '▌' => vec![part(0., 0., 4. / 8., 1.)],
        '▍' => vec![part(0., 0., 3. / 8., 1.)],
        '▎' => vec![part(0., 0., 2. / 8., 1.)],
        '▏' => vec![part(0., 0., 1. / 8., 1.)],
        '▐' => vec![part(0.5, 0., 1., 1.)],
        '░' => shade(0.25),
        '▒' => shade(0.5),
        '▓' => shade(0.75),
        '▔' => vec![part(0., 0., 1., 1. / 8.)],
        '▕' => vec![part(7. / 8., 0., 1., 1.)],
        '▖' => quarters([NO, NO, YES, NO]),
        '▗' => quarters([NO, NO, NO, YES]),
        '▘' => quarters([YES, NO, NO, NO]),
        '▙' => quarters([YES, NO, YES, YES]),
        '▚' => quarters([YES, NO, NO, YES]),
        '▛' => quarters([YES, YES, YES, NO]),
        '▜' => quarters([YES, YES, NO, YES]),
        '▝' => quarters([NO, YES, NO, NO]),
        '▞' => quarters([NO, YES, YES, NO]),
        '▟' => quarters([NO, YES, YES, YES]),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_filled(letter: char, x: f32, y: f32) -> bool {
        parts(letter, 8., 24., 1.)
            .unwrap_or_default()
            .iter()
            .any(|part| part.left <= x && x < part.right && part.top <= y && y < part.bottom)
    }

    /// Whether the letter touches its top, right, bottom and left edge in the middle.
    fn edges(letter: char) -> [bool; 4] {
        [(4., 0.), (7.9, 12.), (4., 23.9), (0., 12.)].map(|(x, y)| is_filled(letter, x, y))
    }

    #[test]
    fn frames_reach_the_cells_beside_them() {
        assert_eq!(edges('─'), [false, true, false, true]);
        assert_eq!(edges('│'), [true, false, true, false]);
        assert_eq!(edges('┌'), [false, true, true, false]);
        assert_eq!(edges('╯'), [true, false, false, true]);
        assert_eq!(edges('┼'), [true; 4]);
        assert_eq!(edges('┻'), [true, true, false, true]);
    }

    #[test]
    fn a_double_corner_is_closed_and_hollow() {
        // Lines at 2.5..3.5 and 4.5..5.5 across, at 10.5..11.5 and 12.5..13.5 down.
        assert!(is_filled('╔', 3., 11.));
        assert!(is_filled('╔', 5., 13.));
        assert!(!is_filled('╔', 4., 12.));
        assert!(!is_filled('╔', 3., 5.));
        assert!(is_filled('╔', 7.9, 11.) && is_filled('╔', 7.9, 13.));
        assert!(is_filled('╔', 3., 23.) && is_filled('╔', 5., 23.));
    }

    #[test]
    fn a_line_ends_at_a_double_one() {
        assert!(!is_filled('╟', 4., 12.));
        assert!(is_filled('╟', 6., 12.));
        assert!(is_filled('╫', 4., 12.));
    }

    #[test]
    fn blocks_fill_their_share() {
        assert!(is_filled('█', 0., 0.) && is_filled('█', 7.9, 23.9));
        assert!(is_filled('▀', 4., 11.) && !is_filled('▀', 4., 12.));
        assert!(is_filled('▂', 4., 18.) && !is_filled('▂', 4., 17.));
        assert!(is_filled('▍', 2.9, 1.) && !is_filled('▍', 3., 1.));
        assert!(is_filled('▚', 1., 1.) && is_filled('▚', 7., 20.) && !is_filled('▚', 7., 1.));
        assert_eq!(
            parts('░', 8., 24., 1.).map(|parts| parts[0].opacity),
            Some(0.25)
        );
    }

    #[test]
    fn everything_else_belongs_to_the_font() {
        assert_eq!(parts('a', 8., 24., 1.), None);
        assert_eq!(parts('┄', 8., 24., 1.), None);
    }
}
