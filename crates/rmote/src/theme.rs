//! Design tokens, the same as in RGit. Its `docs/design.md` has the rules behind them.
//!
//! This is the only file that may contain raw colours, font names and pixel sizes.

use std::{borrow::Cow, sync::Arc};

use gpui_kit::{
    Anchor, App, Bounds, DisplayId, FontFeatures, Hsla, Pixels, Size, WindowBounds,
    component::{Theme, ThemeMode},
    point, px, rgb, rgba, size,
};
use rmote_core::{Color, Scheme};
use rmote_terminal::{Colors, Ink};

use crate::place::WindowPlace;

const FONT: &str = "Geist";
const FONT_MONO: &str = "Geist Mono";

pub const TITLE_BAR_HEIGHT: Pixels = px(38.);
/// What the title bar itself takes: its edge, also of a full screen, and the buttons of the window.
pub const TITLE_BAR_SIDES: Pixels = px(126.);
pub const STATUS_BAR_HEIGHT: Pixels = px(26.);
pub const LOGO_SIZE: Pixels = px(18.);
/// Notes beside the text. The text itself is `text_sm`.
pub const SMALL_TEXT: Pixels = px(12.);
/// Fits the menus of `actions::init`. The menu bar scrolls, so it has no width of its own.
pub const MENU_BAR_WIDTH: Pixels = px(52.);
pub const TAB_WIDTH: Pixels = px(164.);
/// With many tabs in a small window.
pub const TAB_LEAST: Pixels = px(72.);
/// The line that marks the active tab.
pub const MARK_WIDTH: Pixels = px(2.);
pub const DOT_SIZE: Pixels = px(8.);
/// A small button in something bigger.
pub const SEGMENT_HEIGHT: Pixels = px(22.);
pub const TOOLBAR_HEIGHT: Pixels = px(46.);
/// Buttons and fields in a bar.
pub const CONTROL_HEIGHT: Pixels = px(32.);
pub const SEARCH_WIDTH: Pixels = px(308.);
/// Buttons in a narrower window have no words.
pub const WORDS_WIDTH: Pixels = px(860.);
pub const SIDEBAR_WIDTH: Pixels = px(232.);
pub const SIDEBAR_LEAST: Pixels = px(160.);
pub const SIDEBAR_MOST: Pixels = px(420.);
pub const SIDEBAR_HEADER: Pixels = px(36.);
pub const SIDEBAR_FIELD: Pixels = px(26.);
pub const FILES_WIDTH: Pixels = px(372.);
pub const FILES_LEAST: Pixels = px(240.);
pub const FILES_MOST: Pixels = px(720.);
/// What a panel beside the terminal has to leave of it.
pub const MIDDLE_LEAST: Pixels = px(200.);
/// How far a page goes in a list.
pub const FILES_PAGE: isize = 15;
pub const DROP_HEIGHT: Pixels = px(56.);
/// A transfer: its line, and the bar below.
pub const TRANSFER_HEIGHT: Pixels = px(36.);
/// More of them scroll.
pub const TRANSFERS_MOST: usize = 5;
pub const DATE_WIDTH: Pixels = px(56.);
/// A line of a list.
pub const ROW_HEIGHT: Pixels = px(28.);
pub const SMALL_ICON: Pixels = px(12.);
/// Between the title bar and a terminal on a server.
pub const WIRE_HEIGHT: Pixels = px(36.);
pub const WIRE_WIDTH: Pixels = px(132.);
/// A broken line has so many parts, and so much between them.
pub const WIRE_DASHES: usize = 12;
pub const WIRE_GAP: Pixels = px(5.);
/// Says that there is no connection.
pub const LOST_HEIGHT: Pixels = px(46.);
/// Fits a fingerprint in one line.
pub const QUESTION_WIDTH: Pixels = px(520.);
/// The smallest window is a little wider.
pub const SESSION_WIDTH: Pixels = px(600.);
pub const START_WIDTH: Pixels = px(440.);
pub const START_LOGO: Pixels = px(84.);
pub const RECENT_HEIGHT: Pixels = px(50.);
pub const PORT_WIDTH: Pixels = px(116.);
pub const PALETTE_WIDTH: Pixels = px(620.);
pub const PALETTE_HEIGHT: Pixels = px(420.);
/// Between the text of a terminal and the edges beside it.
pub const TERMINAL_EDGE: Pixels = px(16.);
pub const TERMINAL_TOP: Pixels = px(12.);
/// Of frames, and under and through letters.
pub const TERMINAL_LINE: Pixels = px(1.);
/// A cursor that is no block.
pub const TERMINAL_CURSOR: Pixels = px(2.);
pub const ICON_BUTTON: Pixels = px(28.);
pub const FIND_WIDTH: Pixels = px(360.);
pub const FIND_EDGE: Pixels = px(8.);
/// The text that is about to be pasted scrolls when it is longer.
pub const PASTE_HEIGHT: Pixels = px(200.);
/// How much is left of letters that a program wants faint.
pub const FAINT: f32 = 0.6;

const BACKGROUND: u32 = 0x07080a;
const RAISED: u32 = 0x14161b;
/// Somebody waits for the user.
const AMBER: u32 = 0xf0c274;
const FIELD: u32 = 0x0e1014;
const TEXT: u32 = 0xeceff4;
const TEXT_DIM: u32 = 0x939aa8;
const LINE: u32 = 0xdfe8ff17;
const LINE_STRONG: u32 = 0xdfe8ff2b;
const TRANSPARENT: u32 = 0x0000_0000;
const HOVER: u32 = 0xdfe8ff0f;
const SELECTED: u32 = 0xdfe8ff24;
const ACCENT: u32 = 0x6fd6ff;
const ROSE: u32 = 0xe39be8;
const REMOVED: u32 = 0xff8b7d;
const ADDED: u32 = 0x7ee2a8;
const CODE_SIZE: Pixels = px(13.);

/// The colours of a terminal, in the shades of the design: black, red, green, yellow, blue,
/// magenta, cyan and white, and the same once more, brighter.
const INKS: [u32; 16] = [
    0x6b7280, REMOVED, ADDED, AMBER, 0x7f9dff, ROSE, ACCENT, 0xc5cbd6, 0x8a93a3, 0xffaba0,
    0xa4f0c4, 0xffdca0, 0xa3b9ff, 0xf0bcf4, 0xa3e6ff, TEXT,
];

/// Of a terminal.
struct Paint {
    paper: u32,
    text: u32,
    inks: [u32; 16],
    is_light: bool,
}

const SOLARIZED: [u32; 16] = [
    0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x586e75,
    0xcb4b16, 0x859900, 0xb58900, 0x268bd2, 0x6c71c4, 0x2aa198, 0xfdf6e3,
];

const fn paint(scheme: Scheme) -> Paint {
    match scheme {
        Scheme::Rmote => Paint {
            paper: BACKGROUND,
            text: TEXT,
            inks: INKS,
            is_light: false,
        },
        Scheme::Light => Paint {
            paper: 0xfafbfc,
            text: 0x1b1f27,
            inks: [
                0x1b1f27, 0xc4392b, 0x1f8a4c, 0x9a6700, 0x3457d5, 0xa03fa8, 0x0b7a9e, 0x6b7280,
                0x4b5261, 0xd9483a, 0x2a9d5c, 0xb07a00, 0x4a6cf0, 0xb555bd, 0x1590b8, 0x8a93a3,
            ],
            is_light: true,
        },
        Scheme::SolarizedDark => Paint {
            paper: 0x002b36,
            text: 0x93a1a1,
            inks: SOLARIZED,
            is_light: false,
        },
        Scheme::SolarizedLight => Paint {
            paper: 0xfdf6e3,
            text: 0x586e75,
            inks: SOLARIZED,
            is_light: true,
        },
    }
}

/// What programs hear when they ask for the colours.
pub fn terminal_colors(scheme: Scheme) -> Colors {
    let paint = paint(scheme);
    let parts = |color: u32| {
        let [_, red, green, blue] = color.to_be_bytes();
        [red, green, blue]
    };
    Colors {
        foreground: parts(paint.text),
        background: parts(paint.paper),
        palette: paint.inks.map(parts),
    }
}

/// `is_on_window` is for letters without a paper of their own: dark ones would drown in the dark
/// background, so they are lifted. Papers, and letters on them, stay as the program wants them.
pub fn ink(ink: Ink, is_on_window: bool, scheme: Scheme) -> Hsla {
    let paint = paint(scheme);
    let color = match ink {
        Ink::Foreground => return rgb(paint.text).into(),
        Ink::Background => return rgb(paint.paper).into(),
        Ink::Rgb(red, green, blue) => u32::from_be_bytes([0, red, green, blue]),
        // Black letters are grey on the window, but black paper is black.
        Ink::Palette(0) if !is_on_window && scheme == Scheme::Rmote => FIELD,
        Ink::Palette(ix @ 0..=15) => paint.inks[usize::from(ix)],
        // A cube of six shades each.
        Ink::Palette(ix @ 16..=231) => {
            let ix = u32::from(ix) - 16;
            let shade = |part: u32| if part == 0 { 0 } else { 55 + part * 40 };
            shade(ix / 36) << 16 | shade(ix / 6 % 6) << 8 | shade(ix % 6)
        }
        Ink::Palette(ix) => (8 + (u32::from(ix) - 232) * 10) * 0x01_01_01,
    };
    let color: Hsla = rgb(color).into();
    if !is_on_window {
        return color;
    }
    // The same for light ones on a light window.
    let l = if paint.is_light {
        color.l.min(0.5)
    } else {
        color.l.max(0.42)
    };
    Hsla { l, ..color }
}

/// A line of the terminal, a little airier than code.
pub fn terminal_row_height(letters: Pixels) -> Pixels {
    px((f32::from(letters) * 11. / 6.).round())
}

/// Of the letters of a terminal. Very small and very large ones would leave nothing to see.
pub fn letter_size(wanted: Option<u16>) -> Pixels {
    wanted.map_or(CODE_SIZE, |size| px(f32::from(size.clamp(6, 72))))
}

/// Behind selected text.
pub fn selection() -> Hsla {
    Hsla::from(rgb(ACCENT)).opacity(0.3)
}

/// How many whole cells there are.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "too small and too big numbers end at the limits"
)]
pub fn whole(cells: f32) -> u16 {
    cells as u16
}

/// `--` and `->` stay what was typed: joined letters swallow the space beside them.
pub fn plain_letters() -> FontFeatures {
    FontFeatures(Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)]))
}

/// Tells the servers of a folder from others at a glance. Coral is not among them: it means that
/// something is lost.
pub fn folder(color: Option<Color>) -> Hsla {
    rgb(match color {
        Some(Color::Amber) => AMBER,
        Some(Color::Violet) => 0xa897ff,
        Some(Color::Blue) => 0x7f9dff,
        Some(Color::Green) => ADDED,
        Some(Color::Rose) => ROSE,
        Some(Color::Ice) | None => ACCENT,
    })
    .into()
}

pub fn this_computer() -> Hsla {
    rgb(0xc5cbd6).into()
}

/// The two lines of the sign.
pub fn sign() -> [Hsla; 2] {
    [rgb(ACCENT).into(), rgb(ROSE).into()]
}

/// A long history does not survive a very narrow window: its lines become too many.
pub fn window_least() -> Size<Pixels> {
    size(px(640.), px(400.))
}

/// The table of passwords needs room for four columns.
pub fn passwords_size() -> Size<Pixels> {
    size(px(860.), px(620.))
}

/// Where the window opens, and on which screen: where it was, if that screen is still there.
pub fn window_bounds(place: Option<WindowPlace>, cx: &App) -> (WindowBounds, Option<DisplayId>) {
    let known = place.and_then(|place| {
        let least = window_least();
        let bounds = Bounds {
            origin: point(px(place.x), px(place.y)),
            size: size(
                px(place.width).max(least.width),
                px(place.height).max(least.height),
            ),
        };
        let mut displays = cx.displays().into_iter();
        let display = displays.find(|display| display.bounds().contains(&bounds.center()))?;
        let bounds = if place.is_maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        };
        Some((bounds, Some(display.id())))
    });
    known.unwrap_or_else(|| {
        let size = size(px(1280.), px(800.));
        (WindowBounds::centered(None, size, cx), None)
    })
}

/// How wide the list of servers begins.
pub fn sidebar_width(remembered: Option<f32>) -> Pixels {
    remembered.map_or(SIDEBAR_WIDTH, |width| {
        px(width).clamp(SIDEBAR_LEAST, SIDEBAR_MOST)
    })
}

pub fn files_width(remembered: Option<f32>) -> Pixels {
    remembered.map_or(FILES_WIDTH, |width| {
        px(width).clamp(FILES_LEAST, FILES_MOST)
    })
}

/// Loads the fonts and turns the component theme into RMote's.
pub fn init(cx: &mut App) {
    let fonts: [&'static [u8]; 6] = [
        include_bytes!("../assets/fonts/Geist-Regular.ttf"),
        include_bytes!("../assets/fonts/Geist-Medium.ttf"),
        include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
        include_bytes!("../assets/fonts/GeistMono-Regular.ttf"),
        include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
        include_bytes!("../assets/fonts/GeistMono-SemiBold.ttf"),
    ];
    if let Err(error) = cx
        .text_system()
        .add_fonts(fonts.into_iter().map(Cow::Borrowed).collect())
    {
        tracing::warn!(%error, "could not load the bundled fonts");
    }

    let accent: Hsla = rgb(ACCENT).into();
    // A little lighter, so that thin letters are as bright as the areas.
    let accent_text = Hsla {
        l: accent.l + (1. - accent.l) * 0.18,
        ..accent
    };
    let on_accent = Hsla {
        s: accent.s.min(0.6),
        l: 0.06,
        ..accent
    };
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.font_family = FONT.into();
        theme.mono_font_family = FONT_MONO.into();
        theme.font_size = px(15.);
        theme.mono_font_size = CODE_SIZE;
        theme.notification.placement = Anchor::BottomRight;
        theme.notification.margins.bottom = STATUS_BAR_HEIGHT + px(16.);
        theme.notification.margins.right = px(20.);
        theme.radius = px(6.);
        theme.radius_lg = px(6.);
        theme.shadow = false;

        let colors = &mut theme.colors;
        colors.background = rgb(BACKGROUND).into();
        colors.foreground = rgb(TEXT).into();
        colors.muted = rgb(FIELD).into();
        colors.muted_foreground = rgb(TEXT_DIM).into();
        colors.popover = rgb(RAISED).into();
        colors.popover_foreground = rgb(TEXT).into();
        colors.title_bar = rgb(BACKGROUND).into();
        colors.title_bar_border = rgba(LINE).into();
        colors.status_bar = rgb(BACKGROUND).into();
        colors.status_bar_border = rgba(LINE).into();
        colors.border = rgba(LINE).into();
        colors.input = rgba(LINE_STRONG).into();
        colors.list_hover = rgba(HOVER).into();
        colors.list_active = rgba(SELECTED).into();
        colors.list_active_border = rgb(TEXT).into();
        colors.primary = accent;
        colors.primary_foreground = on_accent;
        colors.button_primary = accent;
        colors.button_primary_hover = accent_text;
        colors.button_primary_active = accent;
        colors.button_primary_foreground = on_accent;
        colors.secondary = rgba(HOVER).into();
        colors.secondary_hover = rgba(SELECTED).into();
        colors.secondary_active = rgba(SELECTED).into();
        colors.secondary_foreground = rgb(TEXT).into();
        colors.button_secondary = rgba(HOVER).into();
        colors.button_secondary_hover = rgba(SELECTED).into();
        colors.button_secondary_active = rgba(SELECTED).into();
        colors.button_secondary_foreground = rgb(TEXT).into();
        colors.accent = rgba(SELECTED).into();
        colors.accent_foreground = rgb(TEXT).into();
        colors.scrollbar = rgba(TRANSPARENT).into();
        colors.scrollbar_thumb = rgba(LINE_STRONG).into();
        colors.scrollbar_thumb_hover = rgb(TEXT_DIM).into();
        colors.link = accent_text;
        colors.ring = accent;
        // The edge of a panel while it is pulled.
        colors.drag_border = accent;
        colors.danger = rgb(REMOVED).into();
        colors.success = rgb(ADDED).into();
        colors.warning = rgb(AMBER).into();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_letters_can_be_read() {
        assert!(ink(Ink::Rgb(0, 0, 80), true, Scheme::Rmote).l >= 0.42);
        assert!(ink(Ink::Palette(16), true, Scheme::Rmote).l >= 0.42);
    }

    #[test]
    fn papers_and_letters_on_them_stay_dark() {
        assert!(ink(Ink::Rgb(0, 0, 80), false, Scheme::Rmote).l < 0.2);
        assert!(ink(Ink::Palette(0), false, Scheme::Rmote).l < 0.1);
        assert_eq!(
            ink(Ink::Background, true, Scheme::Rmote),
            rgb(BACKGROUND).into()
        );
    }
}
