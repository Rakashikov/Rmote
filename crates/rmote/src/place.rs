//! Where the user was, so that the next start goes on there. Nothing that was on a screen is kept.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use gpui_kit::{App, Window, WindowBounds};
use rmote_core::{Address, Encryption, Program, Stored};
use serde::{Deserialize, Serialize};

use crate::panes::Tree;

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
    /// Of a tab with several terminals this is the active one, which is all that an older RMote
    /// knows of it.
    pub tabs: Vec<TabPlace>,
    /// Those tabs that have several, by their place among all.
    pub splits: BTreeMap<usize, SplitPlace>,
    /// The sessions on servers in which those of `tabs` go on.
    pub kept: BTreeMap<usize, String>,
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
    /// The same, over FTP.
    Ftp(Address, Encryption),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SplitPlace {
    pub panes: Vec<TabPlace>,
    /// A pane is its place in `panes` there.
    pub tree: Tree,
    pub active: usize,
    /// The same for `panes`.
    #[serde(default)]
    pub kept: BTreeMap<usize, String>,
}

impl SplitPlace {
    /// Whether RMote has written it.
    pub fn is_sound(&self) -> bool {
        self.active < self.panes.len() && self.tree.is_sound(self.panes.len())
    }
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
