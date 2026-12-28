//! What the user can ask for, shared by menu, button and shortcut.

use gpui_kit::{App, Menu, MenuItem, actions, component::GlobalState};

/// The key context of the whole window.
pub const CONTEXT: &str = "RMote";

actions!(rmote, [Quit]);

pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    // The menu bar inside the window reads the first list, a system menu bar the second.
    let owned = menus().into_iter().map(Menu::owned).collect();
    GlobalState::global_mut(cx).set_app_menus(owned);
    cx.set_menus(menus());
}

fn menus() -> [Menu; 1] {
    [Menu::new("File").items([MenuItem::action("Quit", Quit)])]
}
