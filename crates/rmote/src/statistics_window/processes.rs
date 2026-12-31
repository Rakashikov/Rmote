//! Every program of the server, and a way to end one.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::DialogFooter,
        h_flex, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rmote_core::{
    Raised,
    insight::{Ended, Force},
    pulse::{Program, Programs},
};

use super::{
    StatisticsWindow, menus,
    tables::{
        Column, Row,
        Width::{self, Number, Rest, Word},
        cell, column, line, long_table, nothing,
    },
};
use crate::{controls, file_panel::bytes, popup, raise_dialog, statistics_bar::percent, theme};

/// By what they are sorted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Order {
    Name,
    User,
    Number,
    State,
    Processor,
    Memory,
    Threads,
    Worked,
}

const COLUMNS: [Column; 8] = [
    column("Program", Rest),
    column("User", Word),
    column("Number", Number),
    column("State", Number),
    column("CPU", Number),
    column("Memory", Number),
    column("Threads", Number),
    column("Worked", Number),
];

const ORDERS: [Order; 8] = [
    Order::Name,
    Order::User,
    Order::Number,
    Order::State,
    Order::Processor,
    Order::Memory,
    Order::Threads,
    Order::Worked,
];

fn state(letter: char) -> &'static str {
    match letter {
        'R' => "works",
        'S' => "waits",
        'D' => "disk",
        'Z' => "dead",
        'T' | 't' => "stopped",
        'I' => "idle",
        _ => "–",
    }
}

fn sort(programs: &mut [&Program], order: Order) {
    // The figures from the top, the words from the beginning. The same ones do not jump.
    programs.sort_by_key(|one| one.pid);
    match order {
        Order::Name => programs.sort_by_key(|one| one.name.to_lowercase()),
        Order::User => programs.sort_by(|one, other| one.user.cmp(&other.user)),
        Order::Number => {}
        Order::State => {
            const RANKS: &str = "RDZTtSI";
            let rank = |one: &&Program| RANKS.find(one.state).unwrap_or(RANKS.len());
            programs.sort_by_key(rank);
        }
        Order::Processor => {
            let cpu = |one: &Program| one.cpu.unwrap_or_default();
            programs.sort_by(|one, other| cpu(other).total_cmp(&cpu(one)));
        }
        Order::Memory => programs.sort_by_key(|one| std::cmp::Reverse(one.memory)),
        Order::Threads => programs.sort_by_key(|one| std::cmp::Reverse(one.threads)),
        Order::Worked => programs.sort_by_key(|one| std::cmp::Reverse(one.worked)),
    }
}

fn time(time: std::time::Duration) -> String {
    let seconds = time.as_secs();
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        3600..86400 => format!("{} h {} min", seconds / 3600, seconds / 60 % 60),
        _ => format!("{} d {} h", seconds / 86400, seconds / 3600 % 24),
    }
}

/// What is shown of the programs. To seek and to sort thousands of them takes too long for every
/// movement of the mouse.
pub(super) struct Listed {
    of: Rc<Programs>,
    order: Order,
    sought: String,
    /// Only those of this user.
    user: Option<String>,
    shown: Rc<Vec<usize>>,
}

impl Listed {
    fn new(of: Rc<Programs>, order: Order, sought: String, user: Option<String>) -> Self {
        let fits = |one: &&Program| {
            let words = || format!("{} {} {} {}", one.pid, one.name, one.user, one.command);
            user.as_ref().is_none_or(|user| *user == one.user)
                && (sought.is_empty() || words().to_lowercase().contains(&sought))
        };
        let mut shown: Vec<_> = of.all.iter().filter(fits).collect();
        sort(&mut shown, order);
        let places: std::collections::HashMap<_, _> = of
            .all
            .iter()
            .enumerate()
            .map(|(ix, one)| (one.pid, ix))
            .collect();
        let shown = shown.iter().filter_map(|one| places.get(&one.pid).copied());
        let shown = Rc::new(shown.collect());
        Self {
            of,
            order,
            sought,
            user,
            shown,
        }
    }

    fn is_of(&self, of: &Rc<Programs>, order: Order, sought: &str, user: Option<&str>) -> bool {
        Rc::ptr_eq(&self.of, of)
            && self.order == order
            && self.sought == sought
            && self.user.as_deref() == user
    }
}

fn cells(one: &Program) -> [String; 8] {
    [
        one.name.clone(),
        one.user.clone(),
        one.pid.to_string(),
        state(one.state).to_owned(),
        one.cpu
            .map_or_else(|| "–".to_owned(), |cpu| percent(cpu.into())),
        bytes(one.memory),
        one.threads.to_string(),
        time(one.worked),
    ]
}

impl StatisticsWindow {
    /// The chosen one, while it is there.
    pub(super) fn chosen<'a>(&self, cx: &'a App) -> Option<&'a Program> {
        let (pid, started) = self.chosen?;
        let all = &self.known(cx).programs()?.all;
        all.iter()
            .find(|one| (one.pid, one.started) == (pid, started))
    }

    fn render_order(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let titles = COLUMNS.iter().zip(ORDERS).map(|(column, order)| {
            let is_chosen = self.order == order;
            let place: gpui_kit::Div = cell(match column.width {
                Width::Rest => Rest,
                Width::Number => Number,
                Width::Word => Word,
            });
            place
                .id(SharedString::from(format!("by {}", column.title)))
                .test_support()
                .cursor_pointer()
                .when(is_chosen, |title| {
                    title.text_color(colors.foreground).font_semibold()
                })
                .hover(|title| title.text_color(colors.foreground))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.order = order;
                    cx.notify();
                }))
                .child(column.title)
        });
        line()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .children(titles.collect::<Vec<_>>())
    }

    /// The programs that fit, and where they stand among all.
    pub(super) fn list(&mut self, cx: &App) -> Option<(Rc<Programs>, Rc<Vec<usize>>)> {
        let statistics = self.known(cx);
        let programs = statistics.programs()?;
        let me = statistics.rooms().and_then(|rooms| rooms.me.as_deref());
        let user = self.only_mine.then(|| me.unwrap_or_default());
        let (order, sought) = (self.order, self.sought(cx));
        let known = self.listed.take();
        let known = known.filter(|one| one.is_of(programs, order, &sought, user));
        let listed = known.unwrap_or_else(|| {
            Listed::new(programs.clone(), order, sought, user.map(str::to_owned))
        });
        let shown = listed.shown.clone();
        self.listed = Some(listed);
        Some((programs.clone(), shown))
    }

    pub(super) fn render_processes(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some((programs, shown)) = self.list(cx) else {
            return nothing("no processes", "Looking…", cx);
        };
        let colors = cx.theme();
        let count_of = |letter| {
            let all = programs.all.iter();
            all.filter(|one| one.state == letter).count()
        };
        let mut summary = format!(
            "{} of {}, {} work now",
            shown.len(),
            programs.all.len(),
            count_of('R')
        );
        if count_of('Z') > 0 {
            summary += &format!(", {} dead", count_of('Z'));
        }
        let (view, chosen, count) = (cx.entity(), self.chosen, shown.len());
        let is_empty = count == 0;
        let make = move |ix: usize| {
            let one = programs.all.get(*shown.get(ix)?)?;
            let key = (one.pid, one.started);
            let (view, view_of_menu) = (view.clone(), view.clone());
            Some(Row {
                is_chosen: chosen == Some(key),
                click: Some(Rc::new(move |_, cx| {
                    view.update(cx, |this, cx| this.choose(key, cx));
                })),
                menu: Some(menus::of_program(&view_of_menu, one)),
                ..Row::new(format!("process {}", one.pid), cells(one))
            })
        };
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .gap_4()
                    .child(self.render_search())
                    .child(
                        Checkbox::new("only mine")
                            .label("Only mine")
                            .checked(self.only_mine)
                            .on_click(cx.listener(|this, is_on: &bool, _, cx| {
                                this.only_mine = *is_on;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("process count")
                            .test_support()
                            .text_color(colors.muted_foreground)
                            .child(summary),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_order(cx))
                    .when(is_empty, |list| {
                        list.child(nothing("nothing fits", "Nothing fits.", cx))
                    })
                    .when(!is_empty, |list| {
                        list.child(long_table("processes", &COLUMNS, count, make, &self.scroll))
                    }),
            )
            .child(self.render_chosen(cx))
            .into_any_element()
    }

    fn render_chosen(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let statistics = self.known(cx);
        let quiet = |text: SharedString| {
            div()
                .id(if self.notice.is_some() {
                    "process notice"
                } else {
                    "about process"
                })
                .test_support()
                .flex_1()
                .min_w_0()
                .text_color(colors.muted_foreground)
                .child(text)
        };
        let field = popup::card(cx).flex_none();
        let Some(one) = self.chosen(cx) else {
            let text = match (&self.notice, self.chosen) {
                (Some(notice), _) => notice.clone(),
                (None, Some(_)) => "It is not there any more.".into(),
                (None, None) => "Click a program to see more of it, or to end it.".into(),
            };
            return field.child(quiet(text));
        };
        let may_end = statistics.may_end(one);
        let is_there = statistics.works(cx);
        let parent = statistics.programs().and_then(|programs| {
            let mut all = programs.all.iter();
            all.find(|other| other.pid == one.parent)
        });
        let parent = parent.map_or_else(|| one.parent.to_string(), |it| it.name.clone());
        let about = format!(
            "Number {}, runs for {}, began by {parent}, priority {}",
            one.pid,
            time(one.age),
            one.nice
        );
        let about = match (&self.notice, may_end) {
            (Some(notice), _) => notice.clone(),
            (None, true) => about.into(),
            (None, false) => format!(
                "{about}. It belongs to {}, so RMote ends it only as root",
                one.user
            )
            .into(),
        };
        field.child(
            h_flex()
                .gap_4()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_semibold().child(one.command.clone()))
                        .child(quiet(about)),
                )
                .child(
                    controls::action("end process")
                        .label("End…")
                        .disabled(!is_there)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_to_end(None, window, cx);
                        })),
                ),
        )
    }

    /// `only` one way to do it, or both.
    pub(super) fn ask_to_end(
        &self,
        only: Option<Force>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(one) = self.chosen(cx).cloned() else {
            return;
        };
        let safe = cx.focus_handle();
        let focus = safe.clone();
        let view = cx.entity().downgrade();
        let server = self.known(cx).name(cx);
        let is_mine = self.known(cx).may_end(&one);
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let answer = |id: &'static str, label: &'static str, force: Force| {
                let (view, one) = (view.clone(), one.clone());
                Button::new(id).label(label).on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    let _ = view.update(cx, |this, cx| this.end(&one, force, window, cx));
                })
            };
            let place = format!("Number {} of {} on {server}", one.pid, one.user);
            dialog
                .width(theme::QUESTION_WIDTH)
                .title(format!("End {}?", one.name))
                .child(
                    v_flex()
                        .gap_3()
                        .child(controls::subject(
                            IconName::Cpu,
                            cx.theme().danger,
                            one.command.clone().into(),
                            place.into(),
                            cx,
                        ))
                        .child(
                            "End lets it save its work and close. Kill stops it at once: what it \
                             has not saved is lost.",
                        )
                        .when(!is_mine, |text| {
                            text.child("It is not yours, so RMote does it as root, through sudo.")
                        }),
                )
                .footer(
                    DialogFooter::new()
                        .when(only != Some(Force::Term), |foot| {
                            foot.child(answer("kill process", "Kill", Force::Kill).danger())
                        })
                        .when(only != Some(Force::Kill), |foot| {
                            foot.child(answer("term process", "End", Force::Term))
                        })
                        .child(
                            Button::new("leave process")
                                .primary()
                                .track_focus(&safe)
                                .label("Leave it")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                )
                // Enter leaves it as well.
                .on_ok(|_, _, _| true)
        });
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    fn end(&mut self, one: &Program, force: Force, window: &mut Window, cx: &mut Context<Self>) {
        let statistics = self.statistics.read(cx);
        if !statistics.may_end(one) {
            self.end_as_root(one.clone(), force, window, cx);
            return;
        }
        let ending = statistics.end_program(one.pid, one.started, force, None, cx);
        let name = one.name.clone();
        cx.spawn(async move |this, cx| {
            let ended = ending.await;
            let _ = this.update(cx, |this, cx| this.hear_of_end(&name, &ended, force, cx));
        })
        .detach();
    }

    fn end_as_root(&self, one: Program, force: Force, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection) = self.known(cx).connection() else {
            return;
        };
        let statistics = self.statistics.clone();
        let view = cx.entity().downgrade();
        let attempt = move |raised: Raised, cx: &mut App| {
            let known = statistics.read(cx);
            let ending = known.end_program(one.pid, one.started, force, Some(&raised), cx);
            let (view, name) = (view.clone(), one.name.clone());
            cx.spawn(async move |cx| {
                let ended = ending.await;
                if let Ended::Unraised(why) = ended {
                    return Err(why);
                }
                if let Some(why) = raise_dialog::unproven(&raised) {
                    return Err(why);
                }
                let _ = view.update(cx, |this, cx| {
                    this.knows_root(raised, cx);
                    this.hear_of_end(&name, &ended, force, cx);
                });
                Ok(())
            })
        };
        let why = "RMote ends only this program as root, through sudo.";
        raise_dialog::raise(&connection, why, Rc::new(attempt), window, cx);
    }

    fn hear_of_end(&mut self, name: &str, ended: &Ended, force: Force, cx: &mut Context<Self>) {
        let notice = match (ended, force) {
            (Ended::Told, Force::Term) => {
                format!("{name} was told to end. If it stays, kill it.")
            }
            (Ended::Told, Force::Kill) => format!("{name} was killed."),
            (Ended::Gone, _) => format!("{name} had ended before."),
            (Ended::Refused(why), _) => format!("{name} was not ended: {why}"),
            (Ended::Unraised(why), _) => format!("{name} was not ended: {why}"),
            (Ended::Unknown, _) => {
                format!("The server did not answer. {name} may still run.")
            }
        };
        self.tell(notice, matches!(ended, Ended::Told | Ended::Gone), cx);
        self.statistics.update(cx, |this, cx| this.look_now(cx));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn programs_in_every_order() {
        let program = |pid: u32, name: &str, cpu: f32, memory: u64, state: char| Program {
            pid,
            parent: 1,
            name: name.to_owned(),
            command: name.to_owned(),
            user: "me".to_owned(),
            state,
            nice: 0,
            threads: pid,
            cpu: Some(cpu),
            memory,
            worked: Duration::ZERO,
            age: Duration::ZERO,
            started: 0,
        };
        let all = [
            program(3, "web", 5., 10, 'S'),
            program(1, "Base", 5., 90, 'Z'),
            program(2, "cron", 80., 20, 'R'),
        ];
        let pids = |order| {
            let mut all: Vec<_> = all.iter().collect();
            sort(&mut all, order);
            all.iter().map(|one| one.pid).collect::<Vec<_>>()
        };
        assert_eq!(pids(Order::Name), [1, 2, 3]);
        assert_eq!(pids(Order::Processor), [2, 1, 3]);
        assert_eq!(pids(Order::Memory), [1, 2, 3]);
        assert_eq!(pids(Order::State), [2, 1, 3]);
        assert_eq!(pids(Order::Threads), [3, 2, 1]);
        assert_eq!(time(Duration::from_secs(90_000)), "1 d 1 h");
    }
}
