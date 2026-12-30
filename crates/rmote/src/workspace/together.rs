//! What is typed goes to several terminals at once. The window always says to which.

use std::collections::VecDeque;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _,
        checkbox::Checkbox, dialog::DialogFooter, h_flex, notification::Notification, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_terminal::paste_starts_commands;

use super::{Pane, Workspace};
use crate::{
    controls::{self, dot},
    terminal::{State, Terminal},
    terminal_view::{Put, Typed},
    theme,
};

#[derive(Default)]
pub(super) struct Together {
    /// Empty, or at least two.
    members: Vec<Entity<Terminal>>,
    /// What the user has said yes to. It holds until the reason is gone.
    allowed: Option<Doubt>,
    /// Waits for an answer, in its order.
    waiting: VecDeque<Typed>,
    is_asking: bool,
}

/// Why it is better to ask before something goes to all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Doubt {
    /// This one waits for a password.
    Secret(SharedString),
    /// This one runs a program where others wait for a command.
    Program(SharedString),
    Lines(usize),
}

impl Doubt {
    fn is_like(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    fn title(&self, count: usize) -> String {
        match self {
            Self::Secret(name) => format!("{name} asks for a password"),
            Self::Program(name) => format!("{name} runs a program, and others do not"),
            Self::Lines(lines) => format!("Send {lines} lines to {count} servers?"),
        }
    }
}

impl Workspace {
    fn pane_of(&self, terminal: &Entity<Terminal>) -> Option<&Pane> {
        let (ix, pane) = self.find_pane(terminal)?;
        self.tabs[ix].panes.get(pane)
    }

    pub(super) fn is_together(&self, terminal: &Entity<Terminal>) -> bool {
        self.together.members.contains(terminal)
    }

    pub(super) fn is_typing_together(&self) -> bool {
        !self.together.members.is_empty()
    }

    /// The names of those that hear what is typed.
    pub fn together(&self, cx: &App) -> Vec<SharedString> {
        let members = self.together.members.iter();
        let panes = members.filter_map(|terminal| self.pane_of(terminal));
        panes.map(|pane| pane.title(cx)).collect()
    }

    pub(crate) fn toggle_together(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_typing_together() {
            self.stop_together(cx);
        } else {
            self.choose_together(window, cx);
        }
    }

    pub(crate) fn begin_together(
        &mut self,
        members: Vec<Entity<Terminal>>,
        cx: &mut Context<Self>,
    ) {
        self.stop_together(cx);
        let runs = |one: &Entity<Terminal>| *one.read(cx).state() == State::Runs;
        let members: Vec<_> = members.into_iter().filter(runs).collect();
        if members.len() < 2 {
            return;
        }
        for one in &members {
            self.tell_view(one, true, cx);
        }
        self.together.members = members;
        cx.notify();
    }

    pub(crate) fn stop_together(&mut self, cx: &mut Context<Self>) {
        for one in std::mem::take(&mut self.together).members {
            self.tell_view(&one, false, cx);
        }
        cx.notify();
    }

    fn tell_view(&self, terminal: &Entity<Terminal>, is_on: bool, cx: &mut Context<Self>) {
        if let Some(view) = self.pane_of(terminal).map(|pane| pane.view.clone()) {
            view.update(cx, |view, cx| view.set_together(is_on, cx));
        }
    }

    pub(super) fn leave_together(
        &mut self,
        terminal: &Entity<Terminal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.together.members.retain(|one| one != terminal);
        self.tell_view(terminal, false, cx);
        self.end_with_one(window, cx);
        cx.notify();
    }

    pub(super) fn join_together(&mut self, terminal: &Entity<Terminal>, cx: &mut Context<Self>) {
        let runs = *terminal.read(cx).state() == State::Runs;
        if runs && self.is_typing_together() && !self.is_together(terminal) {
            self.together.members.push(terminal.clone());
            self.tell_view(terminal, true, cx);
            cx.notify();
        }
    }

    /// Whoever has ended or was closed falls out, and does not come back by itself.
    pub(super) fn follow_together(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let runs = |one: &Entity<Terminal>| {
            self.find_pane(one).is_some() && *one.read(cx).state() == State::Runs
        };
        let gone: Vec<_> = self
            .together
            .members
            .iter()
            .filter(|one| !runs(one))
            .cloned()
            .collect();
        for one in gone {
            self.leave_together(&one, window, cx);
        }
    }

    fn end_with_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let [last] = &self.together.members[..] {
            let name = self.pane_of(last).map(|pane| pane.title(cx));
            let name = name.unwrap_or_default();
            self.stop_together(cx);
            let text = format!("Only {name} is left. What you type goes to one server again.");
            window.push_notification(Notification::info(text), cx);
        }
    }

    /// Something was typed in one of them.
    pub(super) fn hand_on(
        &mut self,
        from: &Entity<Terminal>,
        typed: Typed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_together(window, cx);
        if !self.is_together(from) {
            // It was sent on its way when it still was one of them.
            self.deliver(std::slice::from_ref(from), &typed, window, cx);
        } else if self.together.is_asking {
            self.together.waiting.push_back(typed);
        } else {
            self.weigh(typed, false, window, cx);
        }
    }

    fn weigh(
        &mut self,
        typed: Typed,
        may_have_lines: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = self.lines_of(&typed, cx).filter(|_| !may_have_lines);
        if let Some(lines) = lines {
            self.ask_about(Doubt::Lines(lines), typed, window, cx);
            return;
        }
        let doubt = self.doubt(cx);
        let is_allowed = |doubt: &Doubt| {
            let allowed = self.together.allowed.as_ref();
            allowed.is_some_and(|allowed| allowed.is_like(doubt))
        };
        match doubt {
            Some(doubt) if !is_allowed(&doubt) => self.ask_about(doubt, typed, window, cx),
            doubt => {
                self.together.allowed = doubt;
                let members = self.together.members.clone();
                self.deliver(&members, &typed, window, cx);
            }
        }
    }

    fn deliver(
        &self,
        members: &[Entity<Terminal>],
        typed: &Typed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mut typed_only, mut busy) = (Vec::new(), Vec::new());
        for one in members {
            let pane = self.pane_of(one);
            let Some((view, name)) = pane.map(|pane| (pane.view.clone(), pane.title(cx))) else {
                continue;
            };
            match view.update(cx, |view, cx| view.receive(typed, window, cx)) {
                Put::Done => {}
                Put::Typed => typed_only.push(name),
                Put::Busy => busy.push(name),
            }
        }
        // The others have run it.
        for (mut names, what) in [
            (
                typed_only,
                "Only typed, not run: RMote does not see commands begin and end here. Press Enter or \
                 clear the line",
            ),
            (busy, "Got nothing, because a program runs here"),
        ] {
            names.dedup();
            if !names.is_empty() {
                window.push_notification(format!("{}: {what}", names.join(", ")), cx);
            }
        }
    }

    /// How many lines would run.
    fn lines_of(&self, typed: &Typed, cx: &App) -> Option<usize> {
        let text = match typed {
            Typed::Pasted(text) | Typed::Command(text, _) => text,
            Typed::Key(_) | Typed::Letters(_) => return None,
        };
        let mut members = self.together.members.iter();
        let runs = match typed {
            Typed::Command(text, _) => text.trim_end().contains(['\n', '\r']),
            _ => members.any(|one| paste_starts_commands(text, one.read(cx).modes())),
        };
        runs.then(|| text.lines().count())
    }

    fn doubt(&self, cx: &App) -> Option<Doubt> {
        let members = || self.together.members.iter();
        let name = |one: &Entity<Terminal>| {
            let pane = self.pane_of(one);
            pane.map(|pane| pane.title(cx)).unwrap_or_default()
        };
        if let Some(one) = members().find(|one| one.read(cx).asks_for_secret()) {
            return Some(Doubt::Secret(name(one)));
        }
        let mut full = members().filter(|one| one.read(cx).modes().alt_screen);
        let one = full.next()?;
        (full.count() + 1 < self.together.members.len()).then(|| Doubt::Program(name(one)))
    }

    fn ask_about(
        &mut self,
        doubt: Doubt,
        typed: Typed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.together.is_asking = true;
        let shown = match (&doubt, &typed) {
            (Doubt::Lines(_), Typed::Pasted(text) | Typed::Command(text, _)) => {
                Some(SharedString::from(text.clone()))
            }
            _ => None,
        };
        self.together.waiting.push_back(typed);
        let names = self.together(cx);
        let count = names.len();
        let title = doubt.title(count);
        let said = format!("What you type goes to all of them: {}.", names.join(", "));
        let view = cx.entity();
        // Enter and Escape belong to the answer that sends nothing.
        let safe = cx.focus_handle();
        let focus = safe.clone();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let answer = |is_yes: bool| {
                let (view, doubt) = (view.clone(), doubt.clone());
                move |window: &mut Window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.decide(is_yes.then(|| doubt.clone()), window, cx);
                    });
                }
            };
            let (yes, no, enter, escape) =
                (answer(true), answer(false), answer(false), answer(false));
            let text = shown.clone().map(|text| {
                div()
                    .id("lines for all")
                    .max_h(theme::PASTE_HEIGHT)
                    .overflow_y_scroll()
                    .font_family(cx.theme().mono_font_family.clone())
                    .font_features(theme::plain_letters())
                    .child(text)
            });
            dialog
                .confirm()
                .width(theme::QUESTION_WIDTH)
                .title(title.clone())
                .child(
                    v_flex()
                        .id("typing together")
                        .test_support()
                        .gap_3()
                        .child(said.clone())
                        .children(text),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            controls::action("stop together")
                                .track_focus(&safe)
                                .label("Stop typing into all")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    no(window, cx);
                                }),
                        )
                        .child(
                            controls::main_action("type into all")
                                .label(format!("Type into all {count}"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    yes(window, cx);
                                }),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    enter(window, cx);
                    true
                })
                .on_cancel(move |_, window, cx| {
                    escape(window, cx);
                    true
                })
        });
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    /// `None` is a no: what waits is thrown away.
    fn decide(&mut self, yes: Option<Doubt>, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_active(window, cx);
        self.together.is_asking = false;
        let mut waiting = std::mem::take(&mut self.together.waiting);
        let Some(doubt) = yes else {
            self.stop_together(cx);
            return;
        };
        self.follow_together(window, cx);
        let mut may_have_lines = matches!(doubt, Doubt::Lines(_));
        if !may_have_lines {
            self.together.allowed = Some(doubt);
        }
        // Nobody is left who was asked about.
        if !self.is_typing_together() {
            return;
        }
        while let Some(typed) = waiting.pop_front() {
            if self.together.is_asking {
                self.together.waiting.push_back(typed);
            } else {
                self.weigh(typed, may_have_lines, window, cx);
            }
            may_have_lines = false;
        }
    }

    fn choose_together(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) || !self.reach().has_terminal {
            return;
        }
        let tab = self.tabs.get(self.active);
        let has_panes = tab.is_some_and(|tab| tab.panes.len() > 1);
        let mut rows = Vec::new();
        for (ix, tab) in self.tabs.iter().enumerate() {
            for pane in tab.in_order().filter(|pane| pane.local.is_none()) {
                let terminal = pane.terminal.read(cx);
                if *terminal.state() != State::Runs {
                    continue;
                }
                let folder = terminal.folder();
                let folder = folder.map(|path| String::from_utf8_lossy(&path).into_owned());
                rows.push(Choice {
                    terminal: pane.terminal.clone(),
                    name: pane.title(cx),
                    note: match (folder, ix == self.active) {
                        (Some(folder), _) => folder.into(),
                        (None, true) => "this tab".into(),
                        (None, false) => format!("tab {}", ix + 1).into(),
                    },
                    color: self.dot_of(pane, cx).0,
                    // The panes one sees, or everything when there is only one.
                    is_in: ix == self.active || !has_panes && pane.connection(cx).is_some(),
                });
            }
        }
        let choosing = cx.new(|_| Choosing { rows });
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let count = choosing.read(cx).chosen().len();
            let begin = {
                let (view, choosing) = (view.clone(), choosing.clone());
                move |window: &mut Window, cx: &mut App| {
                    let chosen = choosing.read(cx).chosen();
                    view.update(cx, |this, cx| {
                        this.begin_together(chosen, cx);
                        this.focus_active(window, cx);
                    });
                }
            };
            let (enter, back, escape) = (begin.clone(), view.clone(), view.clone());
            dialog
                .confirm()
                .width(theme::QUESTION_WIDTH)
                .title("Type into several servers")
                .child(choosing.clone())
                .footer(
                    DialogFooter::new()
                        .child(controls::action("not together").label("Cancel").on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                back.update(cx, |this, cx| this.focus_active(window, cx));
                            },
                        ))
                        .child(
                            controls::main_action("begin together")
                                .label(match count {
                                    0 | 1 => "Pick at least two".to_owned(),
                                    count => format!("Type into {count}"),
                                })
                                .disabled(count < 2)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    begin(window, cx);
                                }),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    enter(window, cx);
                    true
                })
                .on_cancel(move |_, window, cx| {
                    escape.update(cx, |this, cx| this.focus_active(window, cx));
                    true
                })
        });
    }

    /// The bar that names all of them.
    pub(super) fn render_together(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let names = self.together(cx);
        let ink = theme::on_warning();
        (!names.is_empty()).then(|| {
            h_flex()
                .id("together")
                .test_support()
                .flex_none()
                .h(theme::TOGETHER_HEIGHT)
                .px_3p5()
                .gap_3()
                .bg(cx.theme().warning)
                .text_color(ink)
                .child(Icon::new(IconName::RadioTower))
                .child(
                    div()
                        .flex_none()
                        .font_semibold()
                        .child(format!("Typing into {} servers", names.len())),
                )
                .child(div().flex_1().min_w_0().truncate().child(names.join(", ")))
                .child(
                    h_flex()
                        .id("stop typing together")
                        .test_support()
                        .flex_none()
                        .h(theme::SEGMENT_HEIGHT)
                        .px_3()
                        .rounded(theme::CHIP_RADIUS)
                        .bg(ink)
                        .text_color(cx.theme().warning)
                        .cursor_pointer()
                        .child("Stop")
                        .tooltip(|window, cx| {
                            controls::hint("Type into one again (Ctrl+Shift+I)", window, cx)
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.stop_together(cx);
                            this.focus_active(window, cx);
                        })),
                )
                .into_any_element()
        })
    }

    /// In the head of a pane: whether it hears what is typed, and how to change that.
    pub(super) fn render_part(
        &self,
        pane: &Pane,
        place: usize,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.is_typing_together() || pane.local.is_some() {
            return None;
        }
        let terminal = pane.terminal.clone();
        let is_in = self.is_together(&terminal);
        let button = if is_in {
            controls::tool(("leave together", place))
                .label("Leave out")
                .tooltip("Do not type into this one")
        } else {
            controls::tool(("join together", place))
                .label("Not included")
                .tooltip("Type into this one, too")
                .disabled(*terminal.read(cx).state() != State::Runs)
        };
        let button =
            button
                .h(theme::SEGMENT_HEIGHT)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if is_in {
                        this.leave_together(&terminal, window, cx);
                    } else {
                        this.join_together(&terminal, cx);
                    }
                    this.focus_active(window, cx);
                }));
        Some(button.into_any_element())
    }
}

struct Choice {
    terminal: Entity<Terminal>,
    name: SharedString,
    note: SharedString,
    color: gpui_kit::Hsla,
    is_in: bool,
}

/// Which of the open terminals shall hear what is typed.
struct Choosing {
    rows: Vec<Choice>,
}

impl Choosing {
    fn chosen(&self) -> Vec<Entity<Terminal>> {
        let chosen = self.rows.iter().filter(|row| row.is_in);
        chosen.map(|row| row.terminal.clone()).collect()
    }
}

impl Render for Choosing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let rows = self.rows.iter().enumerate().map(|(ix, row)| {
            h_flex()
                .id(("together with", ix))
                .test_support()
                .h(theme::HISTORY_ROW)
                .px_2()
                .gap_3()
                .rounded(colors.radius)
                .cursor_pointer()
                .hover(|line| line.bg(colors.list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(row) = this.rows.get_mut(ix) {
                        row.is_in = !row.is_in;
                    }
                    // The button below counts them.
                    window.refresh();
                    cx.notify();
                }))
                .child(Checkbox::new(("is together", ix)).checked(row.is_in))
                .child(dot(row.color, controls::Dot::Full))
                .child(div().flex_none().font_medium().child(row.name.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(row.note.clone()),
                )
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .gap_3()
            .child("Every key and every paste goes to all you pick, until you stop it.")
            .child(
                v_flex()
                    .id("who is together")
                    .max_h(theme::HISTORY_LIST)
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |list| list.child("No terminal is open."))
                    .children(rows),
            )
    }
}
