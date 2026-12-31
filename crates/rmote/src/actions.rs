//! What the user can ask for, shared by menu, button and shortcut.

use gpui_kit::{
    Action, App, KeyBinding, Menu, MenuItem, NoAction, actions, component::GlobalState,
};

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

/// The key context of the lists in the statistics.
pub const STATISTICS: &str = "Statistics";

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
        PreviousCommand,
        NextCommand,
        CopyOutput,
        CopyCommand,
        RepeatCommand,
        FoldOutput,
        HookHere,
        ShowHistory,
        ShowSnippets,
        SaveCommand,
        NewTab,
        QuickConnect,
        NewConnection,
        CloseStart,
        TypeTogether,
        SplitRight,
        SplitDown,
        SplitRightWith,
        SplitDownWith,
        PaneLeft,
        PaneRight,
        PaneUp,
        PaneDown,
        ToggleWholeTab,
        ClosePane,
        ShowPalette,
        ShowPasswords,
        ShowSettings,
        LineUp,
        LineDown,
        LinePageUp,
        LinePageDown,
        LineFirst,
        LineLast,
        LineOpen,
        LineEnd,
        LineLeave,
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
        FileEdit,
        FileCut,
        FileCopy,
        FilePaste,
        FileProperties,
        FilesLeave,
        Duplicate,
        CloseTab,
        NextTab,
        PreviousTab,
        SelectAll,
        ToggleServers,
        ToggleSides,
        LargerText,
        SmallerText,
        ToggleFullScreen,
        Connect,
        Reconnect,
        Disconnect,
        OpenFiles,
        ShowSessions,
        ShowTunnels,
        ShowStatistics,
        EditServer,
        CopyAddress,
        MakeShortcut,
        UploadFiles,
        UploadFolder,
        DownloadFiles,
        NewFile,
        NewFolder,
        ToggleHidden,
        ShowShortcuts,
        OpenSettingsFolder,
        About
    ]
);

pub fn init(cx: &mut App) {
    // The window would move the focus with these, copy, or search.
    cx.bind_keys(
        ["tab", "shift-tab", "ctrl-c", "ctrl-k", "ctrl-n"]
            .map(|keys| KeyBinding::new(keys, NoAction, Some(TERMINAL))),
    );
    let here = Some(TERMINAL);
    // Ctrl with a letter belongs to the program.
    cx.bind_keys([
        // Also below, for the whole window. A build for tests has a key of the library in between.
        KeyBinding::new("ctrl-shift-i", TypeTogether, here),
        KeyBinding::new("ctrl-shift-c", Copy, here),
        KeyBinding::new("ctrl-insert", Copy, here),
        KeyBinding::new("ctrl-shift-v", Paste, here),
        KeyBinding::new("shift-insert", Paste, here),
        KeyBinding::new("ctrl-shift-f", Find, here),
        KeyBinding::new("ctrl-shift-f", Find, Some(FIND)),
        KeyBinding::new("escape", CloseFind, Some(FIND)),
        KeyBinding::new("ctrl-shift-r", ShowHistory, here),
        KeyBinding::new("ctrl-shift-up", PreviousCommand, here),
        KeyBinding::new("ctrl-shift-down", NextCommand, here),
        KeyBinding::new("shift-pageup", ScrollPageUp, here),
        KeyBinding::new("shift-pagedown", ScrollPageDown, here),
    ]);
    let window = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-k", ShowPalette, window),
        KeyBinding::new("ctrl-shift-k", ShowPalette, window),
        KeyBinding::new("ctrl-n", NewConnection, window),
        KeyBinding::new("ctrl-shift-b", ToggleServers, window),
        KeyBinding::new("ctrl-shift-m", ToggleSides, window),
        KeyBinding::new("ctrl-=", LargerText, window),
        KeyBinding::new("ctrl-+", LargerText, window),
        KeyBinding::new("ctrl--", SmallerText, window),
        KeyBinding::new("f11", ToggleFullScreen, window),
        KeyBinding::new("ctrl-shift-p", ShowPasswords, window),
        KeyBinding::new("ctrl-,", ShowSettings, window),
        KeyBinding::new("ctrl-shift-t", NewTab, window),
        KeyBinding::new("ctrl-shift-n", QuickConnect, window),
        KeyBinding::new("escape", CloseStart, Some(START)),
        KeyBinding::new("ctrl-shift-d", Duplicate, window),
        KeyBinding::new("ctrl-shift-e", ToggleFiles, window),
        KeyBinding::new("ctrl-shift-w", ClosePane, window),
        // The same two keys, as different keyboards name them.
        // The menus show the last one.
        KeyBinding::new("alt-shift-=", SplitRight, window),
        KeyBinding::new("alt-+", SplitRight, window),
        KeyBinding::new("alt-shift-+", SplitRight, window),
        KeyBinding::new("alt-shift-_", SplitDown, window),
        KeyBinding::new("alt-_", SplitDown, window),
        KeyBinding::new("alt-shift--", SplitDown, window),
        KeyBinding::new("ctrl-alt-left", PaneLeft, window),
        KeyBinding::new("ctrl-alt-right", PaneRight, window),
        KeyBinding::new("ctrl-alt-up", PaneUp, window),
        KeyBinding::new("ctrl-alt-down", PaneDown, window),
        KeyBinding::new("ctrl-shift-i", TypeTogether, window),
        KeyBinding::new("ctrl-shift-s", ShowSnippets, window),
        KeyBinding::new("ctrl-shift-l", ShowTunnels, window),
        KeyBinding::new("ctrl-shift-y", ShowStatistics, window),
        KeyBinding::new("ctrl-shift-enter", ToggleWholeTab, window),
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
    let lines = Some(STATISTICS);
    let seeking = Some("Statistics > Input");
    cx.bind_keys([
        KeyBinding::new("up", LineUp, lines),
        KeyBinding::new("down", LineDown, lines),
        KeyBinding::new("pageup", LinePageUp, lines),
        KeyBinding::new("pagedown", LinePageDown, lines),
        KeyBinding::new("home", LineFirst, lines),
        KeyBinding::new("end", LineLast, lines),
        KeyBinding::new("enter", LineOpen, lines),
        KeyBinding::new("delete", LineEnd, lines),
        KeyBinding::new("escape", LineLeave, lines),
        KeyBinding::new("up", LineUp, seeking),
        KeyBinding::new("down", LineDown, seeking),
        KeyBinding::new("escape", LineLeave, seeking),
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
        KeyBinding::new("f4", FileEdit, files),
        KeyBinding::new("ctrl-d", DownloadFiles, files),
        KeyBinding::new("ctrl-x", FileCut, files),
        KeyBinding::new("ctrl-c", FileCopy, files),
        KeyBinding::new("ctrl-v", FilePaste, files),
        KeyBinding::new("alt-enter", FileProperties, files),
        KeyBinding::new("escape", FilesLeave, files),
        KeyBinding::new("f5", FileRefresh, Some("FilePath > Input")),
        KeyBinding::new("escape", FilesLeave, Some("FilePath > Input")),
    ]);
    set_menus(&Reach::default(), cx);
}

/// What there is to do something with. The entries of menus that would do nothing are grey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reach {
    pub has_tab: bool,
    /// Files alone have none.
    pub has_terminal: bool,
    pub is_remote: bool,
    /// More than files can be had there.
    pub speaks_ssh: bool,
    /// Nobody is connected, and nobody tries.
    pub is_over: bool,
    /// The server is in the list.
    pub is_listed: bool,
    /// The files of the server can be used now.
    pub has_files: bool,
    pub has_picked: bool,
    /// There is another pane beside it.
    pub has_panes: bool,
    pub is_together: bool,
    pub can_split: bool,
    pub is_whole: bool,
    pub shows_servers: bool,
    pub can_hide_files: bool,
    pub shows_files: bool,
    pub shows_hidden: bool,
    pub is_full: bool,
}

impl Default for Reach {
    /// The start page.
    fn default() -> Self {
        Self {
            has_tab: false,
            has_terminal: false,
            is_remote: false,
            speaks_ssh: false,
            is_over: false,
            is_listed: false,
            has_files: false,
            has_picked: false,
            has_panes: false,
            is_together: false,
            can_split: false,
            is_whole: false,
            shows_servers: true,
            can_hide_files: false,
            shows_files: true,
            shows_hidden: true,
            is_full: false,
        }
    }
}

pub fn set_menus(reach: &Reach, cx: &mut App) {
    // The menu bar inside the window reads the first list, a system menu bar the second.
    let owned = menus(reach).into_iter().map(Menu::owned).collect();
    GlobalState::global_mut(cx).set_app_menus(owned);
    cx.set_menus(menus(reach));
}

pub fn menus(reach: &Reach) -> [Menu; 7] {
    fn when(is_possible: bool, name: &'static str, action: impl Action) -> MenuItem {
        MenuItem::action(name, action).disabled(!is_possible)
    }
    let line = MenuItem::separator;
    let (tab, terminal, remote) = (reach.has_tab, reach.has_terminal, reach.is_remote);
    [
        Menu::new("File").items([
            MenuItem::action("New Connection…", NewConnection),
            MenuItem::action("New Terminal Here", NewTab),
            MenuItem::action("Start Page", QuickConnect),
            line(),
            MenuItem::action("Passwords…", ShowPasswords),
            MenuItem::action("Settings…", ShowSettings),
            line(),
            when(reach.has_panes, "Close Pane", ClosePane),
            when(tab, "Close Tab", CloseTab),
            MenuItem::action("Quit", Quit),
        ]),
        Menu::new("Edit").items([
            when(terminal, "Copy", Copy),
            when(terminal, "Paste", Paste),
            when(terminal, "Select All", SelectAll),
            line(),
            when(terminal, "Find in Terminal", Find),
            MenuItem::action("Find Server or Command", ShowPalette),
        ]),
        Menu::new("View").items([
            MenuItem::action("Servers", ToggleServers).checked(reach.shows_servers),
            when(reach.can_hide_files, "Files", ToggleFiles)
                .checked(reach.can_hide_files && reach.shows_files),
            MenuItem::action("Hide or Show Both Sides", ToggleSides),
            line(),
            MenuItem::action("Larger Text", LargerText),
            MenuItem::action("Smaller Text", SmallerText),
            MenuItem::action("Full Screen", ToggleFullScreen).checked(reach.is_full),
            line(),
            when(reach.can_split, "Split Right", SplitRight),
            when(reach.can_split, "Split Down", SplitDown),
            when(reach.can_split, "Split Right With…", SplitRightWith),
            when(reach.can_split, "Split Down With…", SplitDownWith),
            when(reach.has_panes, "One Pane in the Whole Tab", ToggleWholeTab)
                .checked(reach.is_whole),
            line(),
            when(tab, "Next Tab", NextTab),
            when(tab, "Previous Tab", PreviousTab),
        ]),
        Menu::new("Terminal").items([
            when(terminal, "Command History…", ShowHistory),
            MenuItem::action("Snippets…", ShowSnippets),
            line(),
            when(terminal, "Previous Command", PreviousCommand),
            when(terminal, "Next Command", NextCommand),
            line(),
            when(terminal, "Copy Output of a Command", CopyOutput),
            when(terminal, "Copy Command", CopyCommand),
            when(terminal, "Type It Again", RepeatCommand),
            when(terminal, "Save as Snippet…", SaveCommand),
            when(terminal, "Hide or Show Its Output", FoldOutput),
            line(),
            when(terminal, "Type into Several Servers…", TypeTogether).checked(reach.is_together),
            when(terminal, "Mark Commands Here", HookHere),
        ]),
        Menu::new("Server").items([
            when(remote && reach.is_over, "Connect", Connect),
            when(remote, "Reconnect", Reconnect),
            when(remote && !reach.is_over, "Disconnect", Disconnect),
            line(),
            when(tab, "Duplicate Tab", Duplicate),
            when(remote && terminal, "Open Its Files Only (SFTP)", OpenFiles),
            when(reach.speaks_ssh, "Tunnels…", ShowTunnels),
            when(reach.speaks_ssh, "Statistics…", ShowStatistics),
            when(
                remote && terminal && !reach.is_over,
                "Sessions Left on the Server…",
                ShowSessions,
            ),
            line(),
            when(reach.is_listed, "Edit…", EditServer),
            when(remote, "Copy Address", CopyAddress),
            when(reach.is_listed, "Create Desktop Shortcut", MakeShortcut),
        ]),
        Menu::new("Files").items([
            when(reach.has_files, "Upload Files…", UploadFiles),
            when(reach.has_files, "Upload Folder…", UploadFolder),
            when(reach.has_picked, "Download", DownloadFiles),
            line(),
            when(reach.has_files, "New File…", NewFile),
            when(reach.has_files, "New Folder…", NewFolder),
            line(),
            when(reach.has_files, "Refresh", FileRefresh),
            when(reach.has_files, "Hidden Files", ToggleHidden).checked(reach.shows_hidden),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Keyboard Shortcuts", ShowShortcuts),
            MenuItem::action("Open the Settings Folder", OpenSettingsFolder),
            line(),
            MenuItem::action("About RMote", About),
        ]),
    ]
}
