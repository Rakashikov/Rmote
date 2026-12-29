//! Where the user was, so that the next start goes on there. Nothing that was on a screen is kept.

use std::{collections::BTreeSet, path::PathBuf};

use gpui_kit::{App, Window, WindowBounds};
use rmote_core::{Address, Program, Stored};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub window: Option<WindowPlace>,
    /// The width of the list of servers.
    pub sidebar: Option<f32>,
    pub files_hidden: bool,
    pub servers_hidden: bool,
    /// The width of the files of a server.
    pub files_width: Option<f32>,
    /// Where downloads go.
    pub downloads: Option<PathBuf>,
    pub closed_folders: BTreeSet<String>,
    pub tabs: Vec<TabPlace>,
    pub active: usize,
}

impl Stored for Place {
    const VERSION: u32 = 1;
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabPlace {
    Shell(Program),
    /// Its number in the list.
    Host(u64),
    /// Not in the list.
    Address(Address),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub is_maximized: bool,
}

impl WindowPlace {
    /// `None` when the window is minimized, which is no place to come back to.
    pub fn of(window: &Window, cx: &App) -> Option<Self> {
        // Windows tells of a window at the edge of the screen where it was before.
        let bounds = match window.window_bounds() {
            WindowBounds::Windowed(_) => window.bounds(),
            other => return Some(other.into()),
        };
        let center = bounds.center();
        let displays = cx.displays();
        let is_seen = displays.iter().any(|one| one.bounds().contains(&center));
        (is_seen && !bounds.is_empty()).then(|| WindowBounds::Windowed(bounds).into())
    }
}

impl From<WindowBounds> for WindowPlace {
    fn from(bounds: WindowBounds) -> Self {
        let is_maximized = matches!(bounds, WindowBounds::Maximized(_));
        let bounds = bounds.get_bounds();
        Self {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
            is_maximized,
        }
    }
}
