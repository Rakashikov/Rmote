//! What can be done with the tab in sight, or where to go next, below the title bar. As in RGit: one
//! button stands out, and the others are quiet.

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _,
        button::Button,
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder as _,
};

use crate::{
    actions::{NewConnection, UploadFiles, UploadFolder},
    controls::{self, dot},
    session_dialog::Kind,
    theme,
    workspace::Workspace,
};

impl Workspace {
    pub(crate) fn render_toolbar(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        // In a small window the pictures have to do. Every button has a tooltip.
        let has_words = window.viewport_size().width >= theme::TOOLBAR_WORDS;
        let tools = if self.reach().has_tab {
            self.tools_of_tab(has_words, window, cx)
        } else {
            self.tools_of_start(has_words, cx)
        };
        h_flex()
            .id("toolbar")
            .test_support()
            .flex_none()
            .h(theme::TOOLBAR_HEIGHT)
            .px_2p5()
            .gap_1()
            .border_b_1()
            .border_color(colors.border)
            .child(self.render_servers(cx))
            .children(tools)
            .child(div().flex_1())
            .child(
                h_flex()
                    .id("search")
                    .test_support()
                    .w(theme::SEARCH_WIDTH)
                    .min_w_0()
                    .h(theme::CONTROL_HEIGHT)
                    .px_2p5()
                    .gap_2()
                    .rounded(colors.radius)
                    .border_1()
                    .border_color(colors.input)
                    .bg(colors.muted)
                    .text_color(colors.muted_foreground)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.show_palette(window, cx)))
                    .child(Icon::new(IconName::Search))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child("Find a host or run a command"),
                    )
                    .child(div().flex_none().child("Ctrl K")),
            )
            .child(
                controls::icon("settings")
                    .icon(IconName::Settings)
                    .tooltip("Settings (Ctrl+,)")
                    .on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx))),
            )
    }

    /// Where one is, and where one can go.
    fn render_servers(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let connection = self.connection(cx).filter(|_| self.reach().has_tab);
        let here = connection.map(|connection| {
            let connection = connection.read(cx);
            (self.color_of(connection, cx), connection.dot())
        });
        let name = self.name(cx).filter(|_| self.reach().has_tab);
        let hosts = self.library().read(cx).hosts().find("").into_iter();
        let hosts: Vec<_> = hosts
            .map(|host| (host.id, SharedString::from(host.name.clone())))
            .collect();
        let view = cx.entity();
        controls::action("servers")
            .font_semibold()
            .max_w(theme::SIDEBAR_WIDTH)
            .map(|button| match here {
                Some((color, shape)) => button.child(dot(color, shape)),
                None if name.is_some() => button.icon(IconName::SquareTerminal),
                None => button.icon(IconName::Server),
            })
            .label(name.unwrap_or_else(|| "Connect to…".into()))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let menu = hosts
                    .iter()
                    .fold(menu.scrollable(true), |menu, (id, name)| {
                        let (view, id) = (view.clone(), *id);
                        menu.item(PopupMenuItem::new(name.clone()).on_click(
                            move |_, window, cx| {
                                view.update(cx, |this, cx| this.open_host(id, window, cx));
                            },
                        ))
                    });
                let menu = if hosts.is_empty() {
                    menu
                } else {
                    menu.separator()
                };
                menu.menu("New Server…", Box::new(NewConnection))
            })
    }

    fn tools_of_start(&self, has_words: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        let tool = |id: &'static str, label: &'static str, icon: IconName| {
            let tool = controls::tool(id).icon(icon);
            tool.when(has_words, |tool| tool.label(label))
        };
        let programs = self.programs().to_vec();
        let view = cx.entity();
        let terminal = tool("shells", "Terminal", IconName::SquareTerminal)
            .tooltip("A shell of this computer")
            .dropdown_menu(move |menu, _, _| {
                programs
                    .iter()
                    .fold(menu.scrollable(true), |menu, program| {
                        let (view, chosen) = (view.clone(), program.clone());
                        menu.item(PopupMenuItem::new(program.name.clone()).on_click(
                            move |_, window, cx| {
                                view.update(cx, |this, cx| this.open(chosen.clone(), window, cx));
                            },
                        ))
                    })
            });
        let mut tools = vec![
            tool("new connection", "New server", IconName::Plus)
                .tooltip("Add a server and connect to it (Ctrl+N)")
                .on_click(cx.listener(|this, _, window, cx| this.add_host(window, cx)))
                .into_any_element(),
            terminal.into_any_element(),
            tool("new sftp", "SFTP", IconName::FolderOpen)
                .tooltip("Only the files of a server, beside those of this computer")
                .on_click(cx.listener(|this, _, window, cx| this.add_as(Kind::Sftp, window, cx)))
                .into_any_element(),
            tool("new wsl", "WSL", IconName::Monitor)
                .tooltip("Linux on this computer")
                .on_click(cx.listener(|this, _, window, cx| this.add_as(Kind::Wsl, window, cx)))
                .into_any_element(),
            tool("passwords tool", "Passwords", IconName::KeyRound)
                .tooltip("What RMote keeps for you (Ctrl+Shift+P)")
                .on_click(cx.listener(|this, _, window, cx| this.show_passwords(window, cx)))
                .into_any_element(),
        ];
        if self.has_closed_tabs() {
            tools.push(
                tool("reopen tabs", "Reopen last tabs", IconName::RotateCcw)
                    .tooltip("The tabs that were closed last")
                    .on_click(cx.listener(|this, _, window, cx| this.reopen_tabs(window, cx)))
                    .into_any_element(),
            );
        }
        tools
    }

    fn tools_of_tab(
        &self,
        has_words: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let reach = self.reach();
        let tool = |id: &'static str, label: &'static str, icon: IconName| {
            let tool = controls::tool(id).icon(icon);
            tool.when(has_words, |tool| tool.label(label))
        };
        let mut tools = vec![
            tool("duplicate", "Duplicate", IconName::Copy)
                .tooltip("The same in another tab (Ctrl+Shift+D)")
                .on_click(cx.listener(|this, _, window, cx| this.duplicate_active(window, cx))),
        ];
        if reach.is_remote {
            tools.push(
                tool("reconnect", "Reconnect", IconName::RefreshCw)
                    .tooltip("End this connection and begin a new one")
                    .on_click(cx.listener(|this, _, window, cx| this.reconnect_active(window, cx))),
            );
            tools.push(
                tool("disconnect", "Disconnect", IconName::Unplug)
                    .disabled(reach.is_over)
                    .tooltip("End this connection. The tab stays")
                    .on_click(cx.listener(|this, _, window, cx| this.disconnect(window, cx))),
            );
        }
        let mut tools: Vec<_> = tools.into_iter().map(Button::into_any_element).collect();
        // Files alone have buttons of their own between both sides.
        if reach.can_hide_files {
            // The panel needs room beside the terminal.
            let has_room = window.viewport_size().width >= theme::WORDS_WIDTH;
            let is_on = self.shows_files() && has_room;
            tools.push(
                tool("upload tool", "Upload", IconName::Upload)
                    .disabled(!reach.has_files)
                    .tooltip("Into the folder that is in sight")
                    .dropdown_menu(|menu, _, _| {
                        menu.menu("Upload Files…", Box::new(UploadFiles))
                            .menu("Upload Folder…", Box::new(UploadFolder))
                    })
                    .into_any_element(),
            );
            tools.push(
                tool("download picked", "Download", IconName::Download)
                    .disabled(!reach.has_picked)
                    .tooltip("What is picked in the files of the server")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.download_picked(window, cx);
                    }))
                    .into_any_element(),
            );
            tools.push(
                tool("toggle files", "Files", IconName::PanelRight)
                    .disabled(!has_room)
                    .tooltip(if has_room {
                        "Show or hide the files of the server (Ctrl+Shift+E)"
                    } else {
                        "A wider window has room for the files of the server"
                    })
                    .when(is_on, |button| controls::lit(button, cx))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_files(window, cx)))
                    .into_any_element(),
            );
        }
        tools
    }
}
