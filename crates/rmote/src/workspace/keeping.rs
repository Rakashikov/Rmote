//! Sessions that go on at the server: what is asked before one is left, how the user comes back
//! to it, and the offer to keep them.

use std::{
    collections::HashSet,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EntityId, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogFooter,
        h_flex,
        notification::Notification,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use jiff::tz::TimeZone;
use rmote_core::{Change, KeptSession};

use crate::{
    connection::Connection,
    controls, popup, settings,
    start::ago,
    terminal::{Source, State, Terminal},
    theme,
};

use super::{End, Pane, Tab, Workspace};

/// How long the good news stays in sight.
const NEWS: Duration = Duration::from_secs(8);

#[derive(Default)]
pub(super) struct Keeping {
    /// Servers whose connection broke while RMote was open.
    pub broken: HashSet<u64>,
    /// Those that were asked what waits there.
    looked: HashSet<EntityId>,
    /// Servers of which the user knows that they cannot keep anything.
    told: HashSet<SharedString>,
    /// Who came back, and what is new there.
    back: Option<(WeakEntity<Terminal>, usize)>,
    fading: Option<Task<()>>,
    is_asking: bool,
}

/// Its session ends on the server, if the user wished so.
pub(super) fn end_session(pane: &Pane, window: &Window, cx: &mut App) {
    let word = pane.terminal.read(cx).ending().map(str::to_owned);
    if let Some((word, connection)) = word.zip(pane.connection(cx).cloned()) {
        end_there(&word, connection, window, cx);
    }
}

/// The connection stays until it is done.
fn end_there(word: &str, connection: Entity<Connection>, window: &Window, cx: &mut App) {
    let ending = connection.read(cx).end_kept(word);
    let ending = cx.background_executor().spawn(ending);
    let (there, word) = (window.window_handle(), word.to_owned());
    cx.spawn(async move |cx| {
        if !ending.await {
            let (name, works, left) = cx.update(|cx| {
                let one = connection.read(cx);
                let left = cx.background_executor().spawn(one.left());
                (one.name(), one.works(), left)
            });
            // It may have ended before by itself.
            if !works || left.await.iter().any(|one| one.word == word) {
                let text = format!(
                    "The session on {name} was not ended, and its programs may still run. You \
                     find it in Server > Sessions Left on the Server when the server is connected."
                );
                let _ = there.update(cx, |_, window, cx| {
                    window.push_notification(Notification::warning(text), cx);
                });
            }
        }
        cx.update(|_| drop(connection));
    })
    .detach();
}

impl Workspace {
    /// Asks what becomes of the sessions on servers. `false` while the question is open.
    pub(super) fn may_leave(
        &mut self,
        end: &End,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.stay(end, cx);
        let ended = self.panes().filter(|pane| self.is_ended(end, pane, cx));
        let kept: Vec<_> = ended
            .filter(|pane| {
                let terminal = pane.terminal.read(cx);
                // One that has ended here goes on elsewhere, and is not ours to end.
                terminal.kept().is_some() && !matches!(terminal.state(), State::Ended { .. })
            })
            .map(|pane| {
                let works = pane.connection(cx).is_some_and(|one| one.read(cx).works());
                (pane.terminal.clone(), works)
            })
            .collect();
        if kept.is_empty() {
            return true;
        }
        if std::mem::replace(&mut self.keeping.is_asking, true) {
            return false;
        }
        let can_end = kept.iter().all(|(_, works)| *works);
        let count = kept.len();
        let (view, end) = (cx.entity(), end.clone());
        let main = cx.focus_handle();
        let focus = main.clone();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let answer = |button: Button, ends: Option<bool>| {
                let (view, end, kept) = (view.clone(), end.clone(), kept.clone());
                button.on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    view.update(cx, |this, cx| {
                        this.keeping.is_asking = false;
                        this.focus_active(window, cx);
                        let Some(ends) = ends else {
                            return;
                        };
                        for (terminal, _) in &kept {
                            terminal.update(cx, |terminal, _| terminal.set_ends(ends));
                        }
                        if this.may_end(end.clone(), window, cx) {
                            this.end(end.clone(), window, cx);
                        }
                    });
                })
            };
            let (title, leave, stop) = match count {
                1 => (
                    "Leave this session on the server?".to_owned(),
                    "Leave it on the server",
                    "End it",
                ),
                count => (
                    format!("Leave {count} sessions on the server?"),
                    "Leave them on the server",
                    "End them",
                ),
            };
            let closed = view.clone();
            let colors = cx.theme();
            dialog
                .confirm()
                .width(theme::QUESTION_WIDTH)
                .title(title)
                .child(
                    v_flex()
                        .id("leave or end")
                        .test_support()
                        .gap_2()
                        .child(answer(
                            popup::choice(
                                "leave session",
                                IconName::Check,
                                leave,
                                "Its programs go on. RMote offers it when you connect again",
                                cx,
                            )
                            .track_focus(&main),
                            Some(false),
                        ))
                        .children(can_end.then(|| {
                            answer(
                                popup::choice(
                                    "end session",
                                    IconName::X,
                                    stop,
                                    "Everything that runs in it stops",
                                    cx,
                                ),
                                Some(true),
                            )
                        }))
                        .children((!can_end).then(|| {
                            div()
                                .text_color(colors.muted_foreground)
                                .child("It can be ended only while the server is connected.")
                        })),
                )
                .footer(DialogFooter::new().child(answer(
                    Button::new("stay in session").ghost().label("Cancel"),
                    None,
                )))
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, window, cx| {
                    closed.update(cx, |this, cx| {
                        this.keeping.is_asking = false;
                        this.focus_active(window, cx);
                    });
                    true
                })
        });
        window.focus(&focus, cx);
        false
    }

    /// It was not closed after all.
    pub(super) fn stay(&self, end: &End, cx: &mut Context<Self>) {
        let ended = self.panes().filter(|pane| self.is_ended(end, pane, cx));
        let ended: Vec<_> = ended.map(|pane| pane.terminal.clone()).collect();
        for terminal in ended {
            terminal.update(cx, |terminal, _| terminal.set_ends(false));
        }
    }

    /// Once for every connection: what was left there before?
    pub(super) fn look_for_sessions(
        &mut self,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let one = connection.read(cx);
        let keeps = one.options().keeps.unwrap_or(settings::get(cx).keeps);
        // Files alone have no use for it.
        let has_terminal = self
            .panes()
            .any(|pane| pane.local.is_none() && pane.connection(cx) == Some(connection));
        if one.works()
            && keeps
            && has_terminal
            && self.keeping.looked.insert(connection.entity_id())
        {
            self.offer_sessions(connection.clone(), false, window, cx);
        }
    }

    /// Because the user wants to see them.
    pub(crate) fn show_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connection = self.connection(cx).filter(|_| self.has_tab()).cloned();
        if let Some(connection) = connection.filter(|one| one.read(cx).works()) {
            self.offer_sessions(connection, true, window, cx);
        }
    }

    fn offer_sessions(
        &mut self,
        connection: Entity<Connection>,
        is_asked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let left = connection.read(cx).left();
        let left = cx.background_executor().spawn(left);
        cx.spawn_in(window, async move |this, cx| {
            let mut left = left.await;
            let _ = this.update_in(cx, |this, window, cx| {
                left.retain(|one| {
                    let is_here = this.panes().any(|pane| {
                        let terminal = pane.terminal.read(cx);
                        terminal.kept().or(terminal.ending()) == Some(one.word.as_str())
                    });
                    !one.is_taken && !is_here
                });
                let name = connection.read(cx).name();
                if left.is_empty() {
                    if is_asked {
                        let text = format!("No session waits on {name}.");
                        window.push_notification(Notification::info(text), cx);
                    }
                    return;
                }
                // Another question is more important. The menu has them still.
                if window.has_active_dialog(cx) {
                    return;
                }
                let title = format!("Sessions waiting on {name}");
                let view = cx.weak_entity();
                let main = cx.focus_handle();
                let first = main.clone();
                let list = cx.new(|_| Waiting {
                    workspace: view,
                    connection,
                    left,
                    sure: None,
                    main,
                });
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog
                        .w(theme::HISTORY_WIDTH)
                        .title(title.clone())
                        .child(list.clone())
                        .on_ok(|_, _, _| false)
                });
                window.defer(cx, move |window, cx| window.focus(&first, cx));
            });
        })
        .detach();
    }

    /// In the terminal that has just been opened, or in a tab of its own.
    fn come_back(
        &mut self,
        word: String,
        connection: &Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fresh = self.panes().find(|pane| {
            pane.local.is_none()
                && pane.connection(cx) == Some(connection)
                && pane.terminal.read(cx).is_new(cx)
        });
        if let Some(terminal) = fresh.map(|pane| pane.terminal.clone()) {
            let before = terminal.update(cx, |terminal, cx| terminal.switch_to(word, cx));
            if let Some(before) = before {
                end_there(&before, connection.clone(), window, cx);
            }
            if let Some((ix, pane)) = self.find_pane(&terminal) {
                self.go_to(ix, pane, window, cx);
            }
            return;
        }
        self.add_tab(Source::Server(connection.clone()), None, window, cx);
        let last = self.tabs.len().saturating_sub(1);
        if let Some(tab) = self.tabs.get(last) {
            let terminal = tab.terminal.clone();
            terminal.update(cx, |terminal, _| terminal.come_back_to(word));
        }
        self.activate(last, window, cx);
    }

    pub(super) fn say_back(
        &mut self,
        terminal: &Entity<Terminal>,
        lines: usize,
        cx: &mut Context<Self>,
    ) {
        self.keeping.back = Some((terminal.downgrade(), lines));
        self.keeping.fading = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NEWS).await;
            let _ = this.update(cx, |this, cx| {
                this.keeping.back = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Once for every server.
    pub(super) fn say_not_kept(
        &mut self,
        terminal: &Entity<Terminal>,
        why: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Source::Server(connection) = terminal.read(cx).source() else {
            return;
        };
        let address = connection.read(cx).address().to_string();
        if self.keeping.told.insert(address.into()) {
            window.push_notification(Notification::warning(why.clone()).autohide(false), cx);
        }
    }

    pub(super) fn render_back(
        &self,
        terminal: &Entity<Terminal>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (who, lines) = self.keeping.back.as_ref()?;
        if who.entity_id() != terminal.entity_id() {
            return None;
        }
        let said = match lines {
            0 => "Nothing new while you were away".to_owned(),
            1 => "1 new line while you were away".to_owned(),
            count => format!("{count} new lines while you were away"),
        };
        let bar = self
            .bar("back again", cx)
            .child(
                div()
                    .flex_none()
                    .font_semibold()
                    .text_color(theme::succeeded())
                    .child("Back again"),
            )
            .child(div().flex_1().min_w_0().truncate().child(said));
        Some(bar.into_any_element())
    }

    /// After a loss that has cost the user what was running.
    pub(super) fn render_wish_to_keep(&self, tab: &Tab, cx: &Context<Self>) -> Option<AnyElement> {
        let connection = tab.connection(cx)?.read(cx);
        let id = connection.host()?;
        let is_open = self.host(id, cx)?.options.ssh.keeps.is_none() && !settings::get(cx).keeps;
        if !is_open
            || !connection.works()
            || tab.local.is_some()
            || !self.keeping.broken.contains(&id)
        {
            return None;
        }
        let button = |name: &'static str, label: &'static str, keeps: bool| {
            Button::new(name)
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_keeps(id, keeps, cx);
                    this.focus_active(window, cx);
                }))
        };
        let words = "Keep sessions on this server from now on?";
        let bar = self
            .bar("wish to keep", cx)
            .child(div().flex_none().font_semibold().child(words))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child("Programs in new terminals go on without you. Needs tmux there"),
            )
            .child(button("keep no sessions", "No", false).ghost())
            .child(button("keep sessions", "Keep them", true).primary());
        Some(bar.into_any_element())
    }

    fn set_keeps(&self, id: u64, keeps: bool, cx: &mut Context<Self>) {
        let Some(mut host) = self.host(id, cx).cloned() else {
            return;
        };
        host.options.ssh.keeps = Some(keeps);
        self.library()
            .clone()
            .update(cx, |library, cx| library.change(Change::Put(host), cx));
    }

    fn bar(
        &self,
        id: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement + gpui_kit::ParentElement + use<> {
        let colors = cx.theme();
        h_flex()
            .id(id)
            .test_support()
            .flex_none()
            .h(theme::LOST_HEIGHT)
            .pl(theme::TERMINAL_EDGE)
            .pr(theme::TERMINAL_EDGE)
            .gap_3()
            .bg(colors.muted)
            .border_b_1()
            .border_color(colors.border)
    }
}

/// What waits on a server.
struct Waiting {
    workspace: WeakEntity<Workspace>,
    connection: Entity<Connection>,
    left: Vec<KeptSession>,
    /// The one that ends with the next click.
    sure: Option<String>,
    /// The way back to the first one has the keys, and not the bin.
    main: FocusHandle,
}

impl Waiting {
    fn come_back(&mut self, word: String, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        let connection = self.connection.clone();
        let _ = self.workspace.update(cx, |this, cx| {
            this.come_back(word, &connection, window, cx);
        });
    }

    fn end(&mut self, word: &str, window: &mut Window, cx: &mut Context<Self>) {
        end_there(word, self.connection.clone(), window, cx);
        self.left.retain(|one| one.word != word);
        self.sure = None;
        if self.left.is_empty() {
            self.leave(window, cx);
        }
        cx.notify();
    }

    fn leave(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        let _ = self
            .workspace
            .update(cx, |this, cx| this.focus_active(window, cx));
    }

    fn render_row(&self, ix: usize, one: &KeptSession, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let (now, zone) = (now.unwrap_or_default().as_secs(), TimeZone::system());
        let begun = ago(now.saturating_sub(one.age.as_secs()), now, &zone);
        let folder = String::from_utf8_lossy(&one.folder);
        let is_sure = self.sure.as_ref() == Some(&one.word);
        let button =
            |button: Button, act: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
                let word = one.word.clone();
                button.on_click(cx.listener(move |this, _, window, cx| {
                    act(this, word.clone(), window, cx);
                }))
            };
        let answers = if is_sure {
            h_flex()
                .gap_2()
                .child(button(
                    Button::new(("keep waiting", ix)).ghost().label("Keep it"),
                    |this, _, _, cx| {
                        this.sure = None;
                        cx.notify();
                    },
                ))
                .child(button(
                    Button::new(("end waiting", ix))
                        .danger()
                        .outline()
                        .label("End its programs"),
                    |this, word, window, cx| this.end(&word, window, cx),
                ))
        } else {
            h_flex()
                .gap_2()
                .child(button(
                    controls::icon(("trash waiting", ix))
                        .icon(IconName::Trash)
                        .tooltip("End it"),
                    |this, word, _, cx| {
                        this.sure = Some(word);
                        cx.notify();
                    },
                ))
                .child(button(
                    Button::new(("come back", ix))
                        .label("Come back to it")
                        .when(ix == 0, |button| button.primary().track_focus(&self.main)),
                    Self::come_back,
                ))
        };
        popup::card(cx)
            .id(("waiting", ix))
            .test_support()
            .child(
                h_flex()
                    .gap_3()
                    .child(popup::tile(IconName::SquareTerminal, colors.link))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_family(colors.mono_font_family.clone())
                                    .child(one.command.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(colors.muted_foreground)
                                    .child(format!("{folder}, begun {begun}")),
                            ),
                    )
                    .child(answers.flex_none()),
            )
            .into_any_element()
    }
}

impl Render for Waiting {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.left.iter().enumerate();
        let rows: Vec<_> = rows.map(|(ix, one)| self.render_row(ix, one, cx)).collect();
        v_flex()
            .id("sessions waiting")
            .test_support()
            .gap_3()
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("They went on without you."),
            )
            .child(
                v_flex()
                    .id("waiting list")
                    .max_h(theme::HISTORY_LIST)
                    .overflow_y_scroll()
                    .gap_2()
                    .children(rows),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("new shell")
                        .ghost()
                        .label("New shell")
                        .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
                ),
            )
    }
}
