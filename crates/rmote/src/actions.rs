//! What the user can ask for, shared by menu, button and shortcut.

use gpui_kit::{App, KeyBinding, Menu, MenuItem, NoAction, actions, component::GlobalState};

/// The key context of the whole window.
pub const CONTEXT: &str = "RMote";
/// The key context of a terminal, where nearly every key belongs to the program.
pub const TERMINAL: &str = "Terminal";

/// The key context of the bar that looks for text.
pub const FIND: &str = "FindBar";

/// The key context of the page where something new begins.
pub const START: &str = "Start";

/// The key context of the list of servers.
pub const HOSTS: &str = "Hosts";

/// The key context of the files of a server.
pub const FILES: &str = "Files";

/// The key context of the bar with their folder.
pub const FILE_PATH: &str = "FilePath";

actions!(
    rmote,
    [
        Quit,
        Copy,
        Paste,
        ScrollPageUp,
        ScrollPageDown,
        Find,
        CloseFind,
        NewTab,
        QuickConnect,
        NewConnection,
        CloseStart,
        ShowPalette,
        ShowPasswords,
        ShowSettings,
        HostUp,
        HostDown,
        HostFold,
        HostUnfold,
        HostLeave,
        ToggleFiles,
        FileUp,
        FileDown,
        FilePickUp,
        FilePickDown,
        FilePageUp,
        FilePageDown,
        FileFirst,
        FileLast,
        FileAll,
        FileEnter,
        FileParent,
        FileRefresh,
        FileRename,
        FileDelete,
        FilesLeave,
        Duplicate,
        CloseTab,
        NextTab,
        PreviousTab
    ]
);

pub fn init(cx: &mut App) {
    // The window would move the focus with these, copy, or search.
    cx.bind_keys(
        ["tab", "shift-tab", "ctrl-c", "ctrl-k"]
            .map(|keys| KeyBinding::new(keys, NoAction, Some(TERMINAL))),
    );
    let here = Some(TERMINAL);
    // Ctrl with a letter belongs to the program.
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-c", Copy, here),
        KeyBinding::new("ctrl-insert", Copy, here),
        KeyBinding::new("ctrl-shift-v", Paste, here),
        KeyBinding::new("shift-insert", Paste, here),
        KeyBinding::new("ctrl-shift-f", Find, here),
        KeyBinding::new("ctrl-shift-f", Find, Some(FIND)),
        KeyBinding::new("escape", CloseFind, Some(FIND)),
        KeyBinding::new("shift-pageup", ScrollPageUp, here),
        KeyBinding::new("shift-pagedown", ScrollPageDown, here),
    ]);
    let window = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-k", ShowPalette, window),
        KeyBinding::new("ctrl-shift-k", ShowPalette, window),
        KeyBinding::new("ctrl-shift-p", ShowPasswords, window),
        KeyBinding::new("ctrl-,", ShowSettings, window),
        KeyBinding::new("ctrl-shift-t", NewTab, window),
        KeyBinding::new("ctrl-shift-n", QuickConnect, window),
        KeyBinding::new("escape", CloseStart, Some(START)),
        KeyBinding::new("ctrl-shift-d", Duplicate, window),
        KeyBinding::new("ctrl-shift-e", ToggleFiles, window),
        KeyBinding::new("ctrl-shift-w", CloseTab, window),
        KeyBinding::new("ctrl-tab", NextTab, window),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, window),
    ]);
    // The field above the list has the keys, and would use them for itself.
    let hosts = Some("Hosts > Input");
    cx.bind_keys([
        KeyBinding::new("up", HostUp, hosts),
        KeyBinding::new("down", HostDown, hosts),
        KeyBinding::new("left", HostFold, hosts),
        KeyBinding::new("right", HostUnfold, hosts),
        KeyBinding::new("escape", HostLeave, hosts),
    ]);
    let files = Some(FILES);
    cx.bind_keys([
        KeyBinding::new("up", FileUp, files),
        KeyBinding::new("down", FileDown, files),
        KeyBinding::new("shift-up", FilePickUp, files),
        KeyBinding::new("shift-down", FilePickDown, files),
        KeyBinding::new("pageup", FilePageUp, files),
        KeyBinding::new("pagedown", FilePageDown, files),
        KeyBinding::new("home", FileFirst, files),
        KeyBinding::new("end", FileLast, files),
        KeyBinding::new("ctrl-a", FileAll, files),
        KeyBinding::new("enter", FileEnter, files),
        KeyBinding::new("backspace", FileParent, files),
        KeyBinding::new("f5", FileRefresh, files),
        KeyBinding::new("f2", FileRename, files),
        KeyBinding::new("delete", FileDelete, files),
        KeyBinding::new("escape", FilesLeave, files),
        KeyBinding::new("f5", FileRefresh, Some("FilePath > Input")),
        KeyBinding::new("escape", FilesLeave, Some("FilePath > Input")),
    ]);
    // The menu bar inside the window reads the first list, a system menu bar the second.
    let owned = menus().into_iter().map(Menu::owned).collect();
    GlobalState::global_mut(cx).set_app_menus(owned);
    cx.set_menus(menus());
}

fn menus() -> [Menu; 1] {
    [Menu::new("File").items([
        MenuItem::action("New Tab", NewTab),
        MenuItem::action("Quick Connect", QuickConnect),
        MenuItem::action("New Connection…", NewConnection),
        MenuItem::action("Find Host or Command", ShowPalette),
        MenuItem::action("Passwords…", ShowPasswords),
        MenuItem::action("Settings…", ShowSettings),
        MenuItem::separator(),
        MenuItem::action("Duplicate Tab", Duplicate),
        MenuItem::action("Close Tab", CloseTab),
        MenuItem::separator(),
        MenuItem::action("Quit", Quit),
    ])]
}
