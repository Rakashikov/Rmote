//! What the menus and the bar with buttons ask of the window.

use gpui_kit::{ClipboardItem, Context, InteractiveElement, Window};
use rmote_core::{Host, What};
use rmote_terminal::Way;

use super::{End, Workspace, panes::WholeTab};
use crate::{
    actions::{
        self, About, Connect, Copy, CopyAddress, CopyCommand, CopyOutput, Disconnect,
        DownloadFiles, EditServer, FileRefresh, Find, FoldOutput, HookHere, LargerText,
        MakeShortcut, NewConnection, NewFile, NewFolder, NextCommand, OpenFiles,
        OpenSettingsFolder, Paste, PreviousCommand, Reach, Reconnect, RepeatCommand, SaveCommand,
        SelectAll, ShowHistory, ShowSessions, ShowShortcuts, ShowSnippets, ShowStatistics,
        ShowTunnels, SmallerText, ToggleFullScreen, ToggleHidden, ToggleServers, ToggleSides,
        UploadFiles, UploadFolder,
    },
    file_panel::FilePanel,
    help,
    session_dialog::{self, Kind},
    settings,
    terminal_view::BlockAct,
    theme,
};

/// So many closed tabs can come back.
const CLOSED_TABS: usize = 10;

impl Workspace {
    /// What there is to do something with, as it was drawn the last time.
    pub fn reach(&self) -> Reach {
        self.reach
    }

    pub(super) fn look_around(&self, window: &Window, cx: &Context<Self>) -> Reach {
        let tab = self.tabs.get(self.active).filter(|_| !self.is_start);
        let connection = tab.and_then(|tab| tab.connection(cx));
        let is_over = connection.is_some_and(|one| one.read(cx).is_over());
        let id = tab.and_then(|tab| tab.host(cx));
        let files = self.file_panel(cx).map(|panel| panel.read(cx));
        let files = files.filter(|panel| panel.is_ready(cx));
        Reach {
            has_tab: tab.is_some(),
            has_terminal: tab.is_some_and(|tab| tab.local.is_none()),
            is_remote: connection.is_some(),
            speaks_ssh: connection.is_some_and(|one| one.read(cx).ftp().is_none()),
            is_over,
            is_listed: id.is_some_and(|id| self.library.read(cx).hosts().host(id).is_some()),
            has_files: files.is_some(),
            has_panes: tab.is_some_and(|tab| tab.panes.len() > 1),
            can_split: tab.is_some_and(|tab| {
                [true, false]
                    .iter()
                    .any(|way| tab.refusal(*way, cx).is_none())
            }),
            is_together: self.is_typing_together(),
            is_whole: tab.is_some_and(|tab| tab.is_whole),
            has_picked: files.is_some_and(|panel| !panel.picked().is_empty()),
            shows_servers: !self.servers_hidden,
            can_hide_files: self.can_hide_files(cx),
            shows_files: self.shows_files(),
            shows_hidden: settings::get(cx).shows_hidden,
            is_full: window.is_fullscreen(),
        }
    }

    /// Greys out in the menus what has become useless.
    pub(super) fn follow_reach(&mut self, window: &Window, cx: &mut Context<Self>) {
        let reach = self.look_around(window, cx);
        if self.reach != reach {
            self.reach = reach;
            let bar = self.menu_bar.clone();
            cx.defer(move |cx| {
                actions::set_menus(&reach, cx);
                bar.update(cx, |bar, cx| bar.reload(cx));
            });
        }
    }

    pub(super) fn listen<E: InteractiveElement>(&self, root: E, cx: &Context<Self>) -> E {
        let root = self.listen_for_panes(root, cx);
        root.on_action(cx.listener(|this, _: &NewConnection, window, cx| {
            this.add_host(window, cx);
        }))
        .on_action(cx.listener(|this, _: &Copy, window, cx| {
            this.with_terminal(cx, |view, cx| view.copy(&Copy, window, cx));
        }))
        .on_action(cx.listener(|this, _: &Paste, window, cx| {
            this.with_terminal(cx, |view, cx| view.paste(&Paste, window, cx));
        }))
        .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
            this.with_terminal(cx, |view, cx| view.select_all(cx));
        }))
        .on_action(cx.listener(|this, _: &Find, window, cx| {
            this.with_terminal(cx, |view, cx| view.find(&Find, window, cx));
        }))
        .on_action(cx.listener(|this, _: &ShowHistory, window, cx| {
            this.show_history(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowSnippets, window, cx| {
            this.show_snippets(None, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SaveCommand, window, cx| {
            this.with_terminal(cx, |view, cx| {
                view.act_on_block(BlockAct::Save, None, window, cx)
            });
        }))
        .on_action(cx.listener(|this, _: &PreviousCommand, _, cx| {
            this.with_terminal(cx, |view, cx| view.go_to_command(Way::Older, cx));
        }))
        .on_action(cx.listener(|this, _: &NextCommand, _, cx| {
            this.with_terminal(cx, |view, cx| view.go_to_command(Way::Newer, cx));
        }))
        .on_action(cx.listener(|this, _: &CopyOutput, window, cx| {
            this.with_terminal(cx, |view, cx| {
                view.act_on_block(BlockAct::CopyOutput, None, window, cx)
            });
        }))
        .on_action(cx.listener(|this, _: &CopyCommand, window, cx| {
            this.with_terminal(cx, |view, cx| {
                view.act_on_block(BlockAct::CopyCommand, None, window, cx)
            });
        }))
        .on_action(cx.listener(|this, _: &RepeatCommand, window, cx| {
            this.with_terminal(cx, |view, cx| {
                view.act_on_block(BlockAct::Repeat, None, window, cx)
            });
        }))
        .on_action(cx.listener(|this, _: &FoldOutput, window, cx| {
            this.with_terminal(cx, |view, cx| {
                view.act_on_block(BlockAct::Fold, None, window, cx)
            });
        }))
        .on_action(cx.listener(|this, _: &HookHere, _, cx| {
            this.with_terminal(cx, |view, cx| view.terminal().read(cx).hook_here());
        }))
        .on_action(cx.listener(|this, _: &ToggleServers, window, cx| {
            this.toggle_servers(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleSides, window, cx| {
            this.toggle_sides(window, cx);
        }))
        .on_action(cx.listener(|this, _: &LargerText, _, cx| this.grow_letters(true, cx)))
        .on_action(cx.listener(|this, _: &SmallerText, _, cx| this.grow_letters(false, cx)))
        .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
        .on_action(cx.listener(|this, _: &Connect, window, cx| {
            if let Some(connection) = this.connection(cx).cloned() {
                connection.update(cx, crate::connection::Connection::reconnect);
                this.focus_active(window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &Reconnect, window, cx| {
            this.reconnect_active(window, cx);
        }))
        .on_action(cx.listener(|this, _: &Disconnect, window, cx| this.disconnect(window, cx)))
        .on_action(cx.listener(|this, _: &OpenFiles, window, cx| this.open_files(window, cx)))
        .on_action(cx.listener(|this, _: &ShowStatistics, window, cx| {
            this.show_statistics(None, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowTunnels, window, cx| {
            this.show_tunnels(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowSessions, window, cx| {
            this.show_sessions(window, cx);
        }))
        .on_action(cx.listener(|this, _: &EditServer, window, cx| {
            if let Some(host) = this.host_of_tab(cx) {
                session_dialog::edit(host, &cx.entity(), window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &CopyAddress, _, cx| {
            if let Some(connection) = this.connection(cx) {
                let address = connection.read(cx).place();
                cx.write_to_clipboard(ClipboardItem::new_string(address));
            }
        }))
        .on_action(cx.listener(|this, _: &MakeShortcut, window, cx| {
            if let Some(host) = this.host_of_tab(cx) {
                this.make_shortcut(&host, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &UploadFiles, window, cx| {
            this.with_files(cx, |files, cx| files.choose_uploads(false, window, cx));
        }))
        .on_action(cx.listener(|this, _: &UploadFolder, window, cx| {
            this.with_files(cx, |files, cx| files.choose_uploads(true, window, cx));
        }))
        .on_action(cx.listener(|this, _: &DownloadFiles, window, cx| {
            this.download_picked(window, cx);
        }))
        .on_action(|_: &ToggleHidden, _, cx| {
            settings::change(cx, |choices| choices.shows_hidden = !choices.shows_hidden);
        })
        .on_action(cx.listener(|this, _: &NewFile, window, cx| {
            this.with_files(cx, |files, cx| files.make_file(window, cx));
        }))
        .on_action(cx.listener(|this, _: &NewFolder, window, cx| {
            this.with_files(cx, |files, cx| files.make_folder(window, cx));
        }))
        .on_action(cx.listener(|this, _: &FileRefresh, window, cx| {
            this.with_files(cx, |files, cx| files.refresh(window, cx));
        }))
        .on_action(|_: &ShowShortcuts, window, cx| help::shortcuts(window, cx))
        .on_action(|_: &About, window, cx| help::about(window, cx))
        .on_action(cx.listener(|this, _: &OpenSettingsFolder, _, cx| {
            if let Some(folder) = &this.folder {
                cx.open_with_system(folder);
            }
        }))
    }

    pub(crate) fn shows_servers(&self) -> bool {
        !self.servers_hidden
    }

    pub(crate) fn toggle_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.servers_hidden = !self.servers_hidden;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Nothing beside the terminal that could be hidden is in sight.
    pub(crate) fn is_bare(&self, cx: &Context<Self>) -> bool {
        self.servers_hidden && (self.files_hidden || !self.can_hide_files(cx))
    }

    /// Hides both sides, or brings back those that were there.
    pub(crate) fn toggle_sides(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_bare = self.is_bare(cx);
        let before = self.sides.take();
        (self.servers_hidden, self.files_hidden) = if is_bare {
            before.unwrap_or_default()
        } else {
            self.sides = Some((self.servers_hidden, self.files_hidden));
            (true, true)
        };
        self.show_files(window, cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    fn with_terminal(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(
            &mut crate::terminal_view::TerminalView,
            &mut Context<crate::terminal_view::TerminalView>,
        ),
    ) {
        if self.reach.has_terminal
            && let Some(tab) = self.tabs.get(self.active)
        {
            tab.view.clone().update(cx, act);
        }
    }

    fn with_files(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut FilePanel, &mut Context<FilePanel>),
    ) {
        let ready = self.file_panel(cx).cloned();
        if let Some(files) = ready.filter(|files| files.read(cx).is_ready(cx)) {
            files.update(cx, act);
        }
    }

    pub(crate) fn download_picked(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_files(cx, |files, cx| files.download(false, window, cx));
    }

    /// Of the terminal in sight, when it has a size of its own. Of all others otherwise.
    fn grow_letters(&self, is_larger: bool, cx: &mut Context<Self>) {
        let step = |size: u16| {
            let size = if is_larger {
                size + 1
            } else {
                size.saturating_sub(1)
            };
            size.clamp(*theme::LETTERS.start(), *theme::LETTERS.end())
        };
        let terminal = self.terminal().filter(|_| self.reach.has_terminal).cloned();
        let own = terminal
            .as_ref()
            .and_then(|one| one.read(cx).options().size);
        if let (Some(terminal), Some(size)) = (terminal, own) {
            terminal.update(cx, |terminal, cx| {
                let mut options = terminal.options().clone();
                options.size = Some(step(size));
                terminal.set_options(options, cx);
            });
        } else {
            let size = step(settings::get(cx).letters);
            settings::change(cx, move |choices| choices.letters = size);
        }
    }

    pub(crate) fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connection = self.connection(cx).filter(|_| self.has_tab()).cloned();
        if let Some(connection) = connection {
            self.disconnect_from(connection, window, cx);
        }
    }

    pub(crate) fn disconnect_from(
        &mut self,
        connection: gpui_kit::Entity<crate::connection::Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !connection.read(cx).is_over() {
            let end = End::Connection(connection);
            if self.may_end(end.clone(), window, cx) {
                self.end(end, window, cx);
            }
        }
    }

    /// The server of the tab in sight, if the list has it.
    fn host_of_tab(&self, cx: &Context<Self>) -> Option<Host> {
        let id = self.host_in_sight(cx)?;
        self.library.read(cx).hosts().host(id).cloned()
    }

    /// The files of this server alone, in a tab of their own.
    fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection) = self.connection(cx).filter(|_| self.has_tab()) else {
            return;
        };
        let connection = connection.read(cx);
        let known = connection.host().and_then(|id| self.host(id, cx)).cloned();
        let address = connection.address().clone();
        let host = known.unwrap_or_else(|| Host::new(address.host.clone(), address));
        let what = match host.what {
            What::Ftp(encryption) => What::Ftp(encryption),
            _ => What::Sftp,
        };
        let host = Host { what, ..host };
        self.open_new(host, window, cx);
    }

    pub(crate) fn add_as(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        session_dialog::add_as(kind, &cx.entity(), window, cx);
    }

    pub(super) fn keep_closed(&mut self, tab: WholeTab) {
        self.closed.push(tab);
        let too_many = self.closed.len().saturating_sub(CLOSED_TABS);
        self.closed.drain(..too_many);
    }

    pub(crate) fn has_closed_tabs(&self) -> bool {
        !self.closed.is_empty()
    }

    /// Servers wait for a click again.
    pub(crate) fn reopen_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.tabs.len();
        for tab in std::mem::take(&mut self.closed) {
            self.reopen(tab, window, cx);
        }
        if first < self.tabs.len() {
            self.activate(first, window, cx);
        }
    }
}
