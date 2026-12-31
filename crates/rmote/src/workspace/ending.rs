//! What has to be asked before something ends, and its end.

use super::*;

/// How often it looks whether the files have arrived.
pub(super) const WAIT_FOR_FILES: Duration = Duration::from_millis(300);

/// What the user wants to be rid of.
#[derive(Clone)]
pub(super) enum End {
    /// The last one ends with its tab.
    Pane(Entity<Terminal>),
    Tab(Entity<Terminal>),
    /// The tabs on it stay.
    Connection(Entity<Connection>),
    Window,
    Program,
}

/// What is not a transfer, and would be lost all the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AtStake {
    /// Files that are open in programs here.
    pub open: usize,
    /// Those of them with something that the server does not have.
    pub unsent: usize,
    /// Folders where the server copies, packs or deletes.
    pub at_work: usize,
}

impl AtStake {
    pub(super) fn of(pane: &Pane, cx: &App) -> Self {
        let Some(files) = &pane.files else {
            return Self::default();
        };
        let files = files.read(cx);
        Self {
            open: files.edited(),
            unsent: files.unsent(),
            at_work: files.is_at_work().into(),
        }
    }
}

impl Workspace {
    /// Asks first when something would be lost.
    pub(super) fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_end(End::Program, window, cx) {
            cx.quit();
        }
    }

    pub(crate) fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // On the start page no tab is in sight.
        if self.is_start {
            self.leave_start(window, cx);
        } else if self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.panes.len() > 1)
        {
            let terminal = self.tabs[self.active].terminal.clone();
            self.close_pane(terminal, window, cx);
        } else {
            self.close(self.active, window, cx);
        }
    }

    /// Ends the program in it, too.
    pub fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        let end = End::Tab(tab.terminal.clone());
        if self.may_leave(&end, window, cx) && self.may_end(end, window, cx) {
            self.close_now(ix, window, cx);
        }
    }

    /// Whether this one goes with it.
    pub(super) fn is_ended(&self, end: &End, pane: &Pane, cx: &App) -> bool {
        match end {
            End::Pane(terminal) => pane.terminal == *terminal,
            End::Tab(terminal) => {
                let tab = self
                    .find_pane(terminal)
                    .and_then(|(ix, _)| self.tabs.get(ix));
                tab.is_some_and(|tab| tab.panes.iter().any(|one| one.id == pane.id))
            }
            End::Connection(connection) => pane.connection(cx) == Some(connection),
            End::Window | End::Program => true,
        }
    }

    /// What of its files would end with it. Panes that stay keep those of their server.
    pub(super) fn held_by(&self, end: &End, cx: &App) -> AtStake {
        let connections = self.ended_by(end, cx);
        let ended = self.panes().filter(|pane| match end {
            End::Pane(_) => {
                let connection = pane.connection(cx);
                self.is_ended(end, pane, cx)
                    && connection.is_some_and(|one| connections.contains(one))
            }
            _ => self.is_ended(end, pane, cx),
        });
        // Panes on one connection show the same files.
        let mut counted = Vec::new();
        ended.fold(AtStake::default(), |all, pane| {
            let files = pane.files.as_ref().map(Entity::entity_id);
            if files.is_some_and(|files| counted.contains(&files)) {
                return all;
            }
            counted.extend(files);
            let one = AtStake::of(pane, cx);
            AtStake {
                open: all.open + one.open,
                unsent: all.unsent + one.unsent,
                at_work: all.at_work + one.at_work,
            }
        })
    }

    /// Whose transfers would stop.
    pub(super) fn ended_by(&self, end: &End, cx: &App) -> Vec<Entity<Connection>> {
        let ended = self.panes().filter(|pane| self.is_ended(end, pane, cx));
        let connections = ended.filter_map(|pane| pane.connection(cx).cloned());
        let mut connections: Vec<_> = connections.collect();
        connections.sort_unstable_by_key(Entity::entity_id);
        connections.dedup();
        if let End::Tab(_) | End::Pane(_) = end {
            // It goes on in another one.
            connections.retain(|connection| {
                let mut others = self.panes().filter(|pane| !self.is_ended(end, pane, cx));
                !others.any(|pane| pane.connection(cx) == Some(connection))
            });
        }
        connections
    }

    /// Whether nothing is lost. Otherwise it asks, and does it later.
    /// Whether the user wants to be asked before this tab goes.
    pub(super) fn is_missed(&self, end: &End, cx: &App) -> bool {
        if !matches!(end, End::Tab(_) | End::Pane(_)) {
            return false;
        }
        let works = |terminal: &Terminal| match terminal.source() {
            Source::Program(_) => false,
            // It has just been asked about, or lives on.
            Source::Server(_) if terminal.kept().or(terminal.ending()).is_some() => false,
            Source::Server(connection) => connection.read(cx).works(),
        };
        let mut ended = self.panes().filter(|pane| self.is_ended(end, pane, cx));
        settings::get(cx).asks_before_closing && ended.any(|pane| works(pane.terminal.read(cx)))
    }

    pub(super) fn may_end(
        &mut self,
        end: End,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let connections = self.ended_by(&end, cx);
        let count = unfinished(&connections, cx);
        let held = self.held_by(&end, cx);
        if count == 0 && held == AtStake::default() && !self.is_missed(&end, cx) {
            return true;
        }
        if std::mem::replace(&mut self.is_asking_to_stop, true) {
            return false;
        }
        let view = cx.entity();
        let then = move |stop: Stop, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.is_asking_to_stop = false;
                this.focus_active(window, cx);
                this.ending = None;
                match stop {
                    Stop::Now => this.end(end.clone(), window, cx),
                    Stop::WhenDone => this.end_when_done(end.clone(), window, cx),
                    Stop::Not => this.stay(&end, cx),
                }
            });
        };
        file_questions::stop(connections, held, then, window, cx);
        false
    }

    /// Waits for the files on their way. Something that fails keeps it open, so that it is seen.
    pub(super) fn end_when_done(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) {
        let connections = self.ended_by(&end, cx);
        let before = connections
            .iter()
            .flat_map(|connection| connection.read(cx).transfers());
        let before = before.filter(|one| matches!(one.state, rmote_core::State::Failed(_)));
        let before: Vec<_> = before.map(|one| one.id).collect();
        window.push_notification(
            Notification::info("It closes as soon as the files have arrived."),
            cx,
        );
        self.ending = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(WAIT_FOR_FILES).await;
                let is_over = this.update_in(cx, |this, window, cx| {
                    let connections = this.ended_by(&end, cx);
                    let held = this.held_by(&end, cx);
                    if unfinished(&connections, cx) + held.at_work > 0 {
                        return false;
                    }
                    let transfers = connections
                        .iter()
                        .flat_map(|connection| connection.read(cx).transfers());
                    let mut failed = transfers.filter(|one| {
                        matches!(one.state, rmote_core::State::Failed(_))
                            && !before.contains(&one.id)
                    });
                    if held.unsent > 0 {
                        this.stay(&end, cx);
                        let why =
                            "What you have edited is not on the server yet, so nothing was closed.";
                        window.push_notification(Notification::warning(why), cx);
                    } else if let Some(one) = failed.next() {
                        let why = format!("{} did not arrive, so nothing was closed.", one.name);
                        this.stay(&end, cx);
                        window.push_notification(Notification::warning(why), cx);
                    } else {
                        this.end(end.clone(), window, cx);
                    }
                    true
                });
                if is_over.unwrap_or(true) {
                    return;
                }
            }
        }));
    }

    pub(super) fn end(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) {
        let connections = self.ended_by(&end, cx);
        let stopping = connections.iter().filter_map(|connection| {
            let stopping = connection.read(cx).queue()?.stop();
            Some(cx.background_executor().spawn(stopping))
        });
        let stopping: Vec<_> = stopping.collect();
        if let End::Tab(terminal) = &end
            && let Some((ix, _)) = self.find_pane(terminal)
        {
            self.close_now(ix, window, cx);
        }
        if let End::Pane(terminal) = &end {
            self.close_pane_now(terminal, window, cx);
        }
        cx.spawn_in(window, async move |_, cx| {
            for one in stopping {
                one.await;
            }
            // Until now they were needed to clean up.
            let _ = cx.update(|window, cx| {
                drop(connections);
                match end {
                    End::Tab(_) | End::Pane(_) => {}
                    End::Connection(connection) => {
                        connection.update(cx, Connection::disconnect);
                    }
                    End::Window => window.remove_window(),
                    End::Program => cx.quit(),
                }
            });
        })
        .detach();
    }

    pub(super) fn close_now(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let closed = self.tabs.get(ix).map(|tab| self.whole_place_of(tab, cx));
        for pane in self.tabs.remove(ix).panes {
            keeping::end_session(&pane, window, cx);
        }
        self.follow_together(window, cx);
        if let Some(closed) = closed {
            self.keep_closed(closed);
        }
        // The neighbour comes into sight, or the same tab stays there.
        let is_before = ix < self.active;
        let active = self.active - usize::from(is_before);
        self.activate(active.min(self.tabs.len().saturating_sub(1)), window, cx);
    }
}
