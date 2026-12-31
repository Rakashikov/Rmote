//! Every server and every command, one search away.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    AppContext as _, Context, Entity, Hsla, ParentElement as _, SharedString, Styled as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, WindowExt as _,
        command::{Command, CommandGroup, CommandItem, CommandState},
        dialog::DialogEntrance,
        h_flex,
    },
    div,
};
use rmote_core::Program;

use crate::{
    actions::{Find, ShowHistory, ShowSnippets},
    controls, session_dialog, theme,
    workspace::Workspace,
};

#[derive(Clone)]
enum Act {
    Host(u64),
    Shell(Program),
    /// The same in a pane to the right, or below.
    HostBeside(u64, bool),
    ShellBeside(Program, bool),
    Split(bool),
    QuickConnect,
    NewConnection,
    Passwords,
    Duplicate,
    Reconnect,
    Tunnels,
    Statistics,
    Files,
    CloseTab,
    Find,
    History,
    Snippets,
    Settings,
}

struct Entry {
    icon: IconName,
    /// That of a server.
    color: Option<Hsla>,
    label: String,
    /// At the right edge.
    note: String,
    act: Act,
}

impl Workspace {
    pub(crate) fn show_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search(None, window, cx);
    }

    /// Asks what shall be in the new pane.
    pub(crate) fn choose_pane(
        &mut self,
        is_beside: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reach().can_split {
            self.search(Some(is_beside), window, cx);
        }
    }

    /// `pane` is where something is wanted, when not everything is.
    fn search(&mut self, pane: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let state = cx.new(|cx| CommandState::new(window, cx));
        let (shown, view) = (state.clone(), cx.entity());
        let query = Rc::new(RefCell::new(String::new()));
        window.open_dialog(cx, move |dialog, _, cx| {
            let entries = match pane {
                Some(is_beside) => view.read(cx).fit_for_a_pane(is_beside, &query.borrow(), cx),
                None => view.read(cx).entries(&query.borrow(), cx),
            };
            let acts: Vec<Vec<Act>> = entries
                .iter()
                .map(|(_, entries)| entries.iter().map(|one| one.act.clone()).collect())
                .collect();
            let command = Command::new(&shown)
                .placeholder(match pane {
                    Some(true) => "What to open to the right",
                    Some(false) => "What to open below",
                    None => "Server, address or command",
                })
                .bordered(false)
                // The same search as in the list of servers.
                .filterable(false)
                .max_h(theme::PALETTE_HEIGHT);
            let command = entries
                .into_iter()
                .fold(command, |command, (label, entries)| {
                    let items = entries.into_iter().map(|entry| {
                        let (icon, color) = (entry.icon, entry.color);
                        let (label, note) = (
                            SharedString::from(entry.label),
                            SharedString::from(entry.note),
                        );
                        CommandItem::new().label(label.clone()).child(move |_, cx| {
                            h_flex()
                                .w_full()
                                .gap_3()
                                .child(
                                    Icon::new(icon)
                                        .flex_none()
                                        .text_color(color.unwrap_or(cx.theme().muted_foreground)),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(theme::SMALL_TEXT)
                                        .text_color(cx.theme().muted_foreground)
                                        .child(note.clone()),
                                )
                        })
                    });
                    command.group(CommandGroup::new().label(label).items(items))
                });
            let (typed, chosen) = (query.clone(), view.clone());
            dialog
                .close_button(false)
                .entrance(DialogEntrance::default())
                .w(theme::PALETTE_WIDTH)
                .p_0()
                .child(
                    command
                        .on_query(move |text, window, _| {
                            text.clone_into(&mut typed.borrow_mut());
                            window.refresh();
                        })
                        .on_confirm(move |ix, window, cx| {
                            window.close_dialog(cx);
                            let act = acts.get(ix.section).and_then(|acts| acts.get(ix.row));
                            if let Some(act) = act.cloned() {
                                perform(act, &chosen, window, cx);
                            }
                        }),
                )
        });
        state.update(cx, |state, cx| state.focus(window, cx));
        // The menu bar gives the keys back to the terminal when it closes, after this.
        window.defer(cx, move |window, cx| {
            state.update(cx, |state, cx| state.focus(window, cx));
        });
    }

    fn fit_for_a_pane(
        &self,
        is_beside: bool,
        query: &str,
        cx: &gpui_kit::App,
    ) -> Vec<(&'static str, Vec<Entry>)> {
        let mut groups = self.entries(query, cx);
        let hosts = self.library().read(cx).hosts();
        let has_terminal = |id: u64| {
            hosts
                .host(id)
                .is_some_and(|host| matches!(host.what, rmote_core::What::Ssh))
        };
        for (_, entries) in &mut groups {
            let found = std::mem::take(entries).into_iter();
            let fitting = found.filter_map(|entry| {
                let act = match entry.act {
                    Act::Host(id) if has_terminal(id) => Act::HostBeside(id, is_beside),
                    Act::Shell(program) => Act::ShellBeside(program, is_beside),
                    _ => return None,
                };
                Some(Entry { act, ..entry })
            });
            *entries = fitting.collect();
        }
        groups.retain(|(_, entries)| !entries.is_empty());
        groups
    }

    /// Only what is possible now.
    fn entries(&self, query: &str, cx: &gpui_kit::App) -> Vec<(&'static str, Vec<Entry>)> {
        let all = self.library().read(cx).hosts();
        let hosts = all.find(query).into_iter().map(|host| Entry {
            icon: controls::kind_icon(&host.what).unwrap_or(IconName::Server),
            color: Some(theme::folder(all.color(host))),
            label: host.name.clone(),
            note: host.place(),
            act: Act::Host(host.id),
        });
        let shells = self.programs().iter().map(|program| Entry {
            icon: IconName::SquareTerminal,
            color: None,
            label: program.name.clone(),
            note: "This computer".to_owned(),
            act: Act::Shell(program.clone()),
        });
        let (has_tab, is_remote) = (self.has_tab(), self.is_remote(cx));
        let speaks_ssh = is_remote && self.reach().speaks_ssh;
        let commands = [
            (IconName::Zap, "Quick connect", Act::QuickConnect, true),
            (IconName::Plus, "New connection", Act::NewConnection, true),
            (IconName::KeyRound, "Passwords", Act::Passwords, true),
            (IconName::Copy, "Duplicate tab", Act::Duplicate, has_tab),
            (
                IconName::SquareSplitHorizontal,
                "Split right",
                Act::Split(true),
                self.reach().can_split,
            ),
            (
                IconName::SquareSplitVertical,
                "Split down",
                Act::Split(false),
                self.reach().can_split,
            ),
            (IconName::RefreshCw, "Reconnect", Act::Reconnect, is_remote),
            (IconName::Route, "Tunnels", Act::Tunnels, speaks_ssh),
            (
                IconName::Activity,
                "Statistics",
                Act::Statistics,
                speaks_ssh,
            ),
            (
                IconName::FolderOpen,
                "Show or hide files",
                Act::Files,
                is_remote,
            ),
            (IconName::Search, "Find in the terminal", Act::Find, has_tab),
            (
                IconName::RotateCcw,
                "Command history",
                Act::History,
                self.reach().has_terminal,
            ),
            (IconName::SquareCode, "Snippets", Act::Snippets, true),
            (IconName::Settings, "Settings", Act::Settings, true),
            (IconName::X, "Close tab", Act::CloseTab, has_tab),
        ];
        let commands = commands
            .into_iter()
            .filter(|(_, _, _, is_possible)| *is_possible);
        let commands = commands.map(|(icon, label, act, _)| Entry {
            icon,
            color: None,
            label: label.to_owned(),
            note: "Command".to_owned(),
            act,
        });
        let query = query.to_lowercase();
        let fits = |entry: &Entry| {
            let label = entry.label.to_lowercase();
            query.split_whitespace().all(|word| label.contains(word))
        };
        let groups = [
            ("Servers", hosts.collect::<Vec<_>>()),
            ("This computer", shells.filter(&fits).collect()),
            ("Commands", commands.filter(&fits).collect()),
        ];
        let has_any = |group: &(&str, Vec<Entry>)| !group.1.is_empty();
        groups.into_iter().filter(has_any).collect()
    }
}

fn perform(act: Act, view: &Entity<Workspace>, window: &mut Window, cx: &mut gpui_kit::App) {
    if let Act::NewConnection = act {
        session_dialog::add(None, view, window, cx);
        return;
    }
    view.update(cx, |this, cx| {
        this.focus_active(window, cx);
        match act {
            Act::Host(id) => this.open_host(id, window, cx),
            Act::Shell(program) => this.open(program, window, cx),
            Act::HostBeside(id, is_beside) => this.split_with_host(id, is_beside, window, cx),
            Act::ShellBeside(program, is_beside) => {
                this.split_with_program(program, is_beside, window, cx);
            }
            Act::Split(is_beside) => this.split(is_beside, window, cx),
            Act::QuickConnect => this.show_start(window, cx),
            Act::Passwords => this.show_passwords(window, cx),
            Act::Duplicate => this.duplicate_active(window, cx),
            Act::Reconnect => this.reconnect_active(window, cx),
            // After the list has gone.
            Act::Statistics => view.update(cx, |this, cx| this.show_statistics(None, window, cx)),
            Act::Tunnels => {
                cx.defer_in(window, |this, window, cx| this.show_tunnels(window, cx));
            }
            Act::Files => this.toggle_files(window, cx),
            Act::CloseTab => this.close_active(window, cx),
            Act::Find => window.dispatch_action(Box::new(Find), cx),
            Act::History => window.dispatch_action(Box::new(ShowHistory), cx),
            Act::Snippets => window.dispatch_action(Box::new(ShowSnippets), cx),
            // After the list has gone.
            Act::Settings => {
                cx.defer_in(window, |this, window, cx| this.show_settings(window, cx));
            }
            Act::NewConnection => {}
        }
    });
}
