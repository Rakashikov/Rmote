//! Design tokens, the same as in RGit. Its `docs/design.md` has the rules behind them.
//!
//! This is the only file that may contain raw colours, font names and pixel sizes.

use std::{borrow::Cow, cell::Cell, sync::Arc};

use gpui_kit::{
    Anchor, App, Bounds, DisplayId, FontFeatures, Hsla, Pixels, Size, WindowBounds,
    component::{Theme, ThemeMode},
    hsla, point, px, rgb, rgba, size,
};
use rmote_core::{Color, Scheme};
use rmote_terminal::{Colors, Ink};

use serde::{Deserialize, Serialize};

use crate::settings::{Kind, Part};

use crate::{place::WindowPlace, settings::Choices};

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
pub const MENU_BAR_WIDTH: Pixels = px(300.);
pub const TAB_WIDTH: Pixels = px(164.);
/// With many tabs in a small window.
pub const TAB_LEAST: Pixels = px(72.);
/// The line that marks the active tab.
pub const MARK_WIDTH: Pixels = px(2.);
pub const DOT_SIZE: Pixels = px(8.);
/// A small button in something bigger.
pub const SEGMENT_HEIGHT: Pixels = px(22.);
/// The bars at both edges of the window.
pub const EDGE_WIDTH: Pixels = px(38.);
pub const TOOLBAR_HEIGHT: Pixels = px(46.);
/// Buttons and fields in a bar.
pub const CONTROL_HEIGHT: Pixels = px(32.);
pub const SEARCH_WIDTH: Pixels = px(308.);
/// Buttons in a narrower window have no words.
pub const WORDS_WIDTH: Pixels = px(860.);
/// From here on the buttons below the title have words.
pub const TOOLBAR_WORDS: Pixels = px(1180.);
pub const SIDEBAR_WIDTH: Pixels = px(232.);
pub const SIDEBAR_LEAST: Pixels = px(160.);
pub const SIDEBAR_MOST: Pixels = px(420.);
pub const SIDEBAR_HEADER: Pixels = px(36.);
pub const SIDEBAR_FIELD: Pixels = px(26.);
pub const FILES_WIDTH: Pixels = px(470.);
pub const FILES_LEAST: Pixels = px(240.);
pub const FILES_MOST: Pixels = px(720.);
/// In a small window.
pub const FILES_USUAL: Pixels = px(372.);
/// About sixty letters in a line.
pub const MIDDLE_USUAL: Pixels = px(500.);
/// What a panel beside the terminal has to leave of it.
pub const MIDDLE_LEAST: Pixels = px(200.);
/// How far a page goes in a list.
pub const FILES_PAGE: isize = 15;
/// A transfer: its line, and the bar below.
/// How strong the light in the row of a file is that has just arrived.
pub const NEWS: f32 = 0.42;
pub const TRANSFER_HEIGHT: Pixels = px(36.);
/// More of them scroll.
/// Files that are seen on their way to this computer.
pub const COMING_MOST: usize = 3;
pub const TRANSFERS_MOST: usize = 5;
/// So many speeds of a transfer are drawn, in so much room.
pub const SPEEDS: usize = 16;
pub const SPEEDS_WIDTH: Pixels = px(48.);
pub const DATE_WIDTH: Pixels = px(56.);
/// The columns of files on a server, with the gap before them. The name takes the rest.
pub const NAME_LEAST: Pixels = px(184.);
pub const SIZE_COLUMN: Pixels = px(72.);
pub const TYPE_COLUMN: Pixels = px(80.);
pub const CHANGED_COLUMN: Pixels = px(108.);
pub const RIGHTS_COLUMN: Pixels = px(88.);
pub const OWNER_COLUMN: Pixels = px(80.);
pub const COLUMN_GAP: Pixels = px(8.);
pub const PROPERTIES_WIDTH: Pixels = px(480.);
pub const RIGHT_COLUMN: Pixels = px(88.);
/// One of three: read, change, run.
pub const MAY_COLUMN: Pixels = px(56.);
pub const MAY_ROW: Pixels = px(19.);
pub const FACT_LABEL: Pixels = px(76.);
pub const CARD_WIDTH: Pixels = px(201.);
/// A saved password: its row, and the room for the secret.
pub const PASSWORD_ROW: Pixels = px(56.);
pub const SECRET_WIDTH: Pixels = px(112.);
pub const PASSWORD_SEARCH: Pixels = px(220.);
/// Many names to pick from scroll.
pub const CHIPS_HEIGHT: Pixels = px(116.);
/// An answer in two lines.
pub const CHOICE_HEIGHT: Pixels = px(54.);
pub const PROGRESS_HEIGHT: Pixels = px(5.);
pub const SUBJECT_ICON: Pixels = px(36.);
pub const SMALL_ICON: Pixels = px(12.);
/// Between the title bar and a terminal on a server.
pub const WIRE_HEIGHT: Pixels = px(36.);
pub const WIRE_WIDTH: Pixels = px(132.);
/// A broken line has parts of this length, and so much between them.
pub const WIRE_DASH: Pixels = px(6.);
pub const WIRE_GAP: Pixels = px(5.);
/// Says that there is no connection.
pub const LOST_HEIGHT: Pixels = px(46.);
/// Fits a fingerprint in one line.
pub const QUESTION_WIDTH: Pixels = px(520.);
pub const SESSION_WIDTH: Pixels = px(820.);
pub const SESSION_HEIGHT: Pixels = px(470.);
/// The title and the buttons of a dialog, and the air around it.
pub const DIALOG_FRAME: Pixels = px(190.);
/// The settings: sections on the left, one of them on the right.
pub const SETTINGS_WIDTH: Pixels = px(760.);
pub const SETTINGS_HEIGHT: Pixels = px(430.);
pub const SETTINGS_NAV: Pixels = px(148.);
/// What a service has written.
pub const LOG_WIDTH: Pixels = px(860.);
pub const LOG_HEIGHT: Pixels = px(420.);
/// For a number of a port.
pub const PORT_FIELD: Pixels = px(96.);
/// How strong the colour of root is below what belongs to it.
pub const ROOT_GROUND: f32 = 0.09;
/// A part of the statistics bar, in the settings.
pub const PART_HEIGHT: Pixels = px(34.);
pub const SETTING_HEIGHT: Pixels = px(54.);
pub const NUMBER_WIDTH: Pixels = px(48.);
/// Of what lies in a field.
pub const CHIP_RADIUS: Pixels = px(4.);
pub const HAIRLINE: Pixels = px(1.);
/// The grid behind everything.
pub const GRID_POINT: Pixels = px(1.);
pub const GRID_STEP: Pixels = px(20.);
pub const GRID_DOT: Pixels = px(1.4);
/// Where words will stand as soon as they were read.
pub const LOADING_BAR: Pixels = px(8.);
pub const LOADING_WIDTH: Pixels = px(320.);
/// How far new content comes in from the side.
pub const ENTRY: Pixels = px(12.);
/// The lights of the lively animations.
pub const SPARK_RADIUS: Pixels = px(2.1);
pub const COMET_LENGTH: Pixels = px(46.);
pub const EDGE_DEPTH: Pixels = px(90.);
pub const AURORA_RADIUS: Pixels = px(210.);
/// The sign while the window opens, and the light of the wave.
pub const INTRO_LOGO: Pixels = px(150.);
pub const INTRO_LIGHT: Pixels = px(130.);
pub const START_WIDTH: Pixels = px(680.);
/// A wider window has two cards in a row.
pub const CARDS_FROM: Pixels = px(900.);
/// Shells on the start page. The rest is in the list.
pub const QUICK_MOST: usize = 4;
pub const START_LOGO: Pixels = px(64.);
pub const RECENT_HEIGHT: Pixels = px(74.);
pub const PORT_WIDTH: Pixels = px(116.);
/// The servers below the first button of the toolbar.
pub const SERVER_LIST_WIDTH: Pixels = px(400.);
pub const SERVER_LIST_HEIGHT: Pixels = px(420.);
pub const SERVER_ADDRESS: Pixels = px(150.);
pub const SERVER_KIND: Pixels = px(34.);
pub const PALETTE_WIDTH: Pixels = px(620.);
pub const PALETTE_HEIGHT: Pixels = px(420.);
/// The window with the commands of the past.
pub const TUNNELS_WIDTH: Pixels = px(860.);
pub const TUNNELS_LIST: Pixels = px(250.);
pub const TUNNEL_PORT: Pixels = px(110.);
pub const SNIPPETS_WIDTH: Pixels = px(860.);
pub const SNIPPETS_HEIGHT: Pixels = px(480.);
pub const SNIPPETS_LIST: Pixels = px(310.);
pub const SNIPPET_PLACE: Pixels = px(110.);
pub const SNIPPET_FIELD: Pixels = px(110.);
pub const SNIPPET_COMMAND: Pixels = px(96.);
pub const HISTORY_WIDTH: Pixels = px(820.);
pub const HISTORY_LIST: Pixels = px(316.);
pub const HISTORY_ROW: Pixels = px(36.);
pub const HISTORY_NOTE: Pixels = px(200.);
/// The list at the cursor.
pub const COMPLETION_WIDTH: Pixels = px(420.);
pub const COMPLETION_ROW: Pixels = px(27.);
pub const COMPLETION_EDGE: Pixels = px(4.);
/// How far it comes from.
pub const COMPLETION_WAY: Pixels = px(4.);
/// How strong the chosen row is.
pub const COMPLETION_MARK: f32 = 0.18;
/// Between the text of a terminal and the edges beside it.
pub const TERMINAL_EDGE: Pixels = px(16.);
pub const TERMINAL_TOP: Pixels = px(12.);
/// The bar above one of several terminals, and the air around it.
pub const PANE_HEAD: Pixels = px(28.);
/// Under what can be opened.
pub const LINK_LINE: Pixels = px(1.);
/// The longest address that is shown.
pub const LINK_HINT: Pixels = px(560.);
/// Names the servers that hear what is typed.
pub const TOGETHER_HEIGHT: Pixels = px(42.);
pub const PANE_GAP: Pixels = px(3.);
/// What the mouse can take hold of between two of them.
pub const PANE_EDGE: Pixels = px(8.);
/// The least room for one of them, in letters.
pub const PANE_COLUMNS: u16 = 20;
pub const PANE_LINES: u16 = 4;
/// What the edges and heads of two of them take together, in letters.
pub const PANE_SPARE: u16 = 6;
/// The stripe beside a command, and how far it stands from the edge.
pub const BLOCK_STRIPE: Pixels = px(3.);
pub const BLOCK_EDGE: Pixels = px(6.);
/// Between the stripes of two commands.
pub const BLOCK_GAP: Pixels = px(2.);
pub const BLOCK_ICON: Pixels = px(13.);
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

/// Somebody waits for the user.
const AMBER: u32 = 0xf0c274;
const TEXT: u32 = 0xeceff4;
const TEXT_DIM: u32 = 0x939aa8;
const LINE: u32 = 0xdfe8ff17;
const LINE_STRONG: u32 = 0xdfe8ff2b;
const TRANSPARENT: u32 = 0x0000_0000;
const HOVER: u32 = 0xdfe8ff0f;
const SELECTED: u32 = 0xdfe8ff24;
const ACCENT: u32 = 0x6fd6ff;
const VIOLET: u32 = 0xa897ff;
const BLUE: u32 = 0x7f9dff;
const SILVER: u32 = 0xc5cbd6;
const ROSE: u32 = 0xe39be8;
const REMOVED: u32 = 0xff8b7d;
const ADDED: u32 = 0x7ee2a8;

/// The states of a command.
pub fn runs() -> Hsla {
    rgb(ACCENT).into()
}

pub fn succeeded() -> Hsla {
    rgb(ADDED).into()
}

pub fn failed() -> Hsla {
    rgb(REMOVED).into()
}

/// Letters on the amber of a warning.
pub fn on_warning() -> Hsla {
    rgb(0x0020_1503).into()
}

/// The colour of the main action, of marks and of links.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Accent {
    Ice,
    Amber,
    Violet,
    Rose,
    Blue,
    Silver,
}

const ACCENTS: [u32; 6] = [ACCENT, AMBER, VIOLET, ROSE, BLUE, SILVER];

impl Accent {
    /// In the order of `ACCENTS`.
    pub const ALL: [Self; 6] = [
        Self::Ice,
        Self::Amber,
        Self::Violet,
        Self::Rose,
        Self::Blue,
        Self::Silver,
    ];

    pub fn color(self) -> Hsla {
        rgb(ACCENTS[self as usize]).into()
    }
}

/// How dark the background is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tone {
    Black,
    Graphite,
    Midnight,
}

impl Tone {
    pub const ALL: [Self; 3] = [Self::Black, Self::Graphite, Self::Midnight];

    /// The background, what lies on it, and fields.
    const fn colors(self) -> [u32; 3] {
        match self {
            Self::Black => [0x07080a, 0x14161b, 0x0e1014],
            Self::Graphite => [0x131417, 0x212328, 0x1b1c20],
            Self::Midnight => [0x080d18, 0x151d2e, 0x0f1624],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextSize {
    Small,
    Normal,
    Large,
}

impl TextSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Normal, Self::Large];
}

/// The sizes of letters in a terminal that the settings offer.
pub const LETTERS: std::ops::RangeInclusive<u16> = 10..=18;

/// What is on the screen. Everything is drawn on one thread, and painting asks for a colour or a
/// height many times a frame.
#[derive(Clone, Copy)]
struct Look {
    accent: Accent,
    tone: Tone,
    has_glow: bool,
    has_grid: bool,
    is_compact: bool,
}

thread_local! {
    static LOOK: Cell<Look> = const {
        Cell::new(Look {
            accent: Accent::Ice,
            tone: Tone::Black,
            has_glow: true,
            has_grid: true,
            is_compact: false,
        })
    };
}

/// A line of a list.
pub fn row_height() -> Pixels {
    px(if LOOK.get().is_compact { 24. } else { 28. })
}

pub fn accent() -> Hsla {
    LOOK.get().accent.color()
}

/// The colours of a terminal, in the shades of the design: black, red, green, yellow, blue,
/// magenta, cyan and white, and the same once more, brighter.
const INKS: [u32; 16] = [
    0x6b7280, REMOVED, ADDED, AMBER, BLUE, ROSE, ACCENT, SILVER, 0x8a93a3, 0xffaba0, 0xa4f0c4,
    0xffdca0, 0xa3b9ff, 0xf0bcf4, 0xa3e6ff, TEXT,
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

fn paint(scheme: Scheme) -> Paint {
    match scheme {
        Scheme::Rmote => Paint {
            paper: LOOK.get().tone.colors()[0],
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
        Ink::Palette(0) if !is_on_window && scheme == Scheme::Rmote => LOOK.get().tone.colors()[2],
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
pub fn letter_size(wanted: u16) -> Pixels {
    px(f32::from(wanted.clamp(6, 72)))
}

/// Behind selected text.
pub fn selection() -> Hsla {
    accent().opacity(0.3)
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
    let Some(color) = color else {
        return accent();
    };
    rgb(match color {
        Color::Amber => AMBER,
        Color::Violet => VIOLET,
        Color::Blue => BLUE,
        Color::Green => ADDED,
        Color::Rose => ROSE,
        Color::Ice => ACCENT,
    })
    .into()
}

/// The accent and its shades. `part` goes round from 0 to 1.
pub fn light(part: f32) -> Hsla {
    let accent = accent();
    let (sin, cos) = (part * std::f32::consts::TAU).sin_cos();
    hsla(
        (accent.h + 0.045 * sin).rem_euclid(1.),
        accent.s,
        accent.l + 0.14 * cos.max(0.) - 0.08 * (-cos).max(0.),
        1.,
    )
}

/// Of the grid behind everything. The same as in RGit.
pub fn dot() -> Hsla {
    rgba(LINE).into()
}

pub fn has_glow() -> bool {
    LOOK.get().has_glow
}

pub fn has_grid() -> bool {
    LOOK.get().has_grid
}

/// The brightest of all: where something is drawn just now.
pub fn bright() -> Hsla {
    rgb(TEXT).into()
}

pub fn this_computer() -> Hsla {
    rgb(SILVER).into()
}

/// The two lines of the sign.
pub fn sign() -> [Hsla; 2] {
    let accent = LOOK.get().accent;
    // Two colours, also with the accent of the second one.
    let second = if accent == Accent::Rose {
        Accent::Ice
    } else {
        Accent::Rose
    };
    [accent.color(), second.color()]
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

/// Loads the fonts. The look comes with the settings: see [`apply`].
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
    Theme::change(ThemeMode::Dark, None, cx);
    apply(&Choices::default(), cx);
}

/// Turns the component theme into RMote's, as the user wants it.
pub fn apply(choices: &Choices, cx: &mut App) {
    LOOK.set(Look {
        accent: choices.accent,
        tone: choices.tone,
        has_glow: choices.has_glow,
        has_grid: choices.has_grid,
        is_compact: choices.is_compact,
    });
    // One that is gone keeps its place in the settings: it may come back.
    let font = choices.font.clone().filter(|font| {
        let installed = cx.text_system().all_font_names();
        installed.contains(font)
    });
    let [background, raised, field] = choices.tone.colors();
    let text_size = match choices.text {
        TextSize::Small => px(14.),
        TextSize::Normal => px(15.),
        TextSize::Large => px(16.5),
    };
    let accent = accent();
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
    Theme::update(cx, |theme| {
        theme.font_family = FONT.into();
        theme.mono_font_family = font.map_or_else(|| FONT_MONO.into(), Into::into);
        theme.font_size = text_size;
        theme.mono_font_size = letter_size(choices.letters);
        theme.notification.placement = Anchor::BottomRight;
        theme.notification.margins.bottom = STATUS_BAR_HEIGHT + px(16.);
        theme.notification.margins.right = px(20.);
        theme.radius = px(6.);
        theme.radius_lg = px(6.);
        theme.shadow = false;

        let colors = &mut theme.colors;
        colors.background = rgb(background).into();
        colors.foreground = rgb(TEXT).into();
        colors.muted = rgb(field).into();
        colors.muted_foreground = rgb(TEXT_DIM).into();
        colors.popover = rgb(raised).into();
        colors.popover_foreground = rgb(TEXT).into();
        colors.title_bar = rgb(background).into();
        colors.title_bar_border = rgba(LINE).into();
        colors.status_bar = rgb(background).into();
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

/// Two lines of one graph. Also those who tell few colours apart tell these.
pub fn comes_in() -> Hsla {
    rgb(0x003a_9fd4).into()
}

pub fn goes_out() -> Hsla {
    rgb(0x00d0_559a).into()
}

/// The second subject beside the accent: memory.
pub fn of_memory() -> Hsla {
    rgb(0x00a8_97ff).into()
}

/// Nothing to hear for longer than this leaves a gap in a graph.
pub const GRAPH_GAP: f64 = 38.;
pub const GRAPH_LINE: Pixels = px(1.6);
pub const GRAPH_HEIGHT: Pixels = px(120.);
pub const GRAPH_SMALL: Pixels = px(44.);
pub const SPARK_WIDTH: Pixels = px(64.);
pub const SPARK_HEIGHT: Pixels = px(16.);
pub const STATISTICS_BAR: Pixels = px(44.);
/// Of the button at the end of the bar.
pub const STATISTICS_MORE: Pixels = px(36.);
/// The words when there are no figures.
pub const STATISTICS_NAME: Pixels = px(120.);
pub const STATISTICS_CARD: Pixels = px(330.);
pub const STATISTICS_CORE: Pixels = px(150.);
pub const STATISTICS_TILE: Pixels = px(172.);
pub const STATISTICS_NUMBER: Pixels = px(84.);
pub const STATISTICS_WORD: Pixels = px(128.);
pub const STATISTICS_LABEL: Pixels = px(190.);
pub const METER_HEIGHT: Pixels = px(6.);

/// How wide a part of the bar is. It never depends on the figures, so nothing jumps.
pub fn part_width(part: Part, kind: Kind) -> Pixels {
    px(match (part, kind) {
        (Part::Processor, Kind::Graph) => 124.,
        (Part::Processor, _) => 104.,
        (Part::Memory, _) => 176.,
        (Part::Network, _) => 190.,
        (Part::Disks, _) => 112.,
        (Part::Uptime, _) => 100.,
        (Part::People, _) => 104.,
    })
}

pub fn statistics_size() -> Size<Pixels> {
    size(px(1120.), px(760.))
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
            rgb(Tone::Black.colors()[0]).into()
        );
    }
}
