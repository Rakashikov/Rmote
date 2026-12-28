//! Design tokens, the same as in RGit. Its `docs/design.md` has the rules behind them.
//!
//! This is the only file that may contain raw colours, font names and pixel sizes.

use std::borrow::Cow;

use gpui_kit::{
    Anchor, App, Hsla, Pixels, WindowBounds,
    component::{Theme, ThemeMode},
    px, rgb, rgba, size,
};

const FONT: &str = "Geist";
const FONT_MONO: &str = "Geist Mono";

pub const TITLE_BAR_HEIGHT: Pixels = px(38.);
pub const STATUS_BAR_HEIGHT: Pixels = px(26.);
pub const LOGO_SIZE: Pixels = px(18.);
/// Notes beside the text. The text itself is `text_sm`.
pub const SMALL_TEXT: Pixels = px(12.);
/// Fits the menus of `actions::init`. The menu bar scrolls, so it has no width of its own.
pub const MENU_BAR_WIDTH: Pixels = px(150.);

const BACKGROUND: u32 = 0x07080a;
const RAISED: u32 = 0x14161b;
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

/// The two lines of the sign.
pub fn sign() -> [Hsla; 2] {
    [rgb(ACCENT).into(), rgb(ROSE).into()]
}

/// Where the window opens.
pub fn window_bounds(cx: &App) -> WindowBounds {
    WindowBounds::centered(None, size(px(1280.), px(800.)), cx)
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
    });
}
