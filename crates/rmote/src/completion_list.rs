//! The list at the cursor with what a command line can go on with.
//!
//! It never comes while somebody types. Once it is there it keeps its place, and while it fades it
//! keeps its rows.

use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, ScrollStrategy, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _,
    UniformListScrollHandle, Window,
    assets::IconName,
    component::{ActiveTheme as _, Icon, h_flex},
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rmote_core::{Done, Helper, Offered};
use rmote_terminal::{Key, Line};

use crate::{
    completing::{Aim, Choice, Edit, Used, aim},
    motion,
    settings::{self, Completes},
    terminal::Terminal,
    theme,
};

/// So many rows are in sight at once.
const ROWS: usize = 8;
const FADE: Duration = Duration::from_millis(160);
/// The server has more than it told.
const CUT: usize = 300;
const ADVICE: &str = "Install bash-completion on this server, and RMote will also suggest its \
                      services, branches and options";

/// Nobody waits longer for what a key was meant to do.
const PATIENCE: Duration = Duration::from_secs(1);

pub(crate) enum ListEvent {
    /// This was done to the line.
    Typed(Edit),
    /// The keys that came meanwhile can go on their way.
    Free,
}

/// What the view knows about the terminal it draws.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Place {
    pub cell: Size<Pixels>,
    pub bounds: Size<Pixels>,
    /// The row with the cursor.
    pub cursor: u16,
}

#[derive(Default)]
enum Knows {
    #[default]
    Nothing,
    /// It takes a moment, and lasts longer than one line.
    Begins(#[expect(dead_code, reason = "it goes on as long as it is held")] Task<()>),
    /// `None` when there is nobody who could help.
    Is(Option<Helper>),
}

/// What waits for the answer of the server.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wish {
    Tab,
    Open,
    /// The chosen one, as soon as every letter is on the line.
    Take,
}

/// For which words the history was read, and what was in it.
#[derive(PartialEq)]
struct Of {
    words: Vec<String>,
    count: usize,
    last: Option<Done>,
}

struct Shown {
    aim: Aim,
    rows: Vec<Choice>,
    /// So many letters of each are on the line already.
    begun: usize,
    chosen: usize,
    /// An arrow went into it, so Enter belongs to it.
    is_entered: bool,
    /// The cell where the word begins.
    row: u16,
    column: u16,
    is_above: bool,
    since: Instant,
    is_leaving: bool,
}

pub(crate) struct CompletionList {
    terminal: Entity<Terminal>,
    place: Place,
    line: Option<Line>,
    aim: Option<Aim>,
    /// Every letter that was typed is on the line.
    is_settled: bool,
    is_rested: bool,
    /// The word for which the user does not want it.
    dismissed: Option<Aim>,
    knows: Knows,
    offered: Vec<Offered>,
    /// The server has said it, so there is nothing else.
    is_sure: bool,
    /// What the server was asked about.
    answered: Option<Aim>,
    used: Option<(Of, Used)>,
    asking: Option<(Aim, Task<()>)>,
    wish: Option<Wish>,
    /// Keys are kept back until it is known what the last one did.
    limit: Option<Task<()>>,
    /// The word about which the user has asked.
    called: Option<Aim>,
    /// A folder was taken, and what is in it comes next.
    walks: bool,
    shown: Option<Shown>,
    fading: Option<Task<()>>,
    is_advised: bool,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<ListEvent> for CompletionList {}

#[expect(clippy::cast_precision_loss, reason = "a few rows")]
fn height(rows: usize) -> Pixels {
    theme::COMPLETION_ROW * rows as f32 + theme::COMPLETION_EDGE * 2.
}

/// Whether the answer for one word is good for the other, which has only more letters.
fn covers(old: &Aim, new: &Aim) -> bool {
    old.is_same_word(new) && new.words[new.at].starts_with(&old.words[old.at])
}

impl CompletionList {
    pub fn new(terminal: Entity<Terminal>) -> Self {
        Self {
            terminal,
            place: Place::default(),
            line: None,
            aim: None,
            is_settled: true,
            is_rested: false,
            dismissed: None,
            knows: Knows::Nothing,
            offered: Vec::new(),
            is_sure: false,
            answered: None,
            used: None,
            asking: None,
            wish: None,
            limit: None,
            called: None,
            walks: false,
            shown: None,
            fading: None,
            is_advised: false,
            scroll: UniformListScrollHandle::new(),
        }
    }

    /// Another shell has begun, maybe elsewhere.
    pub fn begin_anew(&mut self, cx: &mut Context<Self>) {
        *self = Self {
            place: self.place,
            ..Self::new(self.terminal.clone())
        };
        cx.notify();
    }

    /// Called while the terminal is drawn, so it asks for no other drawing.
    pub fn set_place(&mut self, place: Place) {
        self.place = place;
    }

    fn live(&self) -> Option<&Shown> {
        self.shown.as_ref().filter(|shown| !shown.is_leaving)
    }

    fn is_wanted(cx: &App) -> bool {
        settings::get(cx).completes != Completes::Never
    }

    /// Whether the line is another one now, so that the pause begins again.
    pub fn follow(&mut self, line: Option<Line>, is_settled: bool, cx: &mut Context<Self>) -> bool {
        let is_other = self.look_at(line, is_settled, cx);
        self.end_waiting(cx);
        is_other
    }

    /// Whether the keys after the last one have to wait.
    pub fn is_waiting(&self) -> bool {
        self.limit.is_some()
    }

    fn wait(&mut self, wish: Wish, cx: &mut Context<Self>) {
        self.wish = Some(wish);
        self.limit = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = this.update(cx, Self::give_up);
        }));
    }

    /// It takes too long, or something comes that cannot wait.
    pub fn give_up(&mut self, cx: &mut Context<Self>) {
        self.walks = false;
        self.give_tab(cx);
        self.end_waiting(cx);
    }

    fn end_waiting(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.wish, Some(Wish::Tab | Wish::Take)) && self.limit.take().is_some() {
            cx.emit(ListEvent::Free);
        }
    }

    fn look_at(&mut self, line: Option<Line>, is_settled: bool, cx: &mut Context<Self>) -> bool {
        self.is_settled = is_settled;
        if self.line == line {
            return false;
        }
        self.is_rested = false;
        self.aim = line.as_ref().filter(|_| Self::is_wanted(cx)).and_then(aim);
        self.line = line;
        let Some(aim) = self.aim.clone() else {
            self.answered = None;
            self.asking = None;
            self.dismissed = None;
            self.leave(cx);
            if self.walks {
                (self.walks, self.wish) = (false, None);
            } else if self.wish == Some(Wish::Tab) && (self.line.is_none() || self.is_settled) {
                self.give_tab(cx);
            }
            return true;
        };
        if self
            .dismissed
            .as_ref()
            .is_some_and(|one| !one.is_same_word(&aim))
        {
            self.dismissed = None;
        }
        if let Some(shown) = self.shown.as_mut().filter(|shown| !shown.is_leaving) {
            let goes_on = self.walks && shown.aim.start() == aim.start();
            if shown.aim.is_same_word(&aim) {
                self.sift(false, cx);
            } else if goes_on {
                // The old rows stay until the server has answered.
                shown.aim = aim;
            } else {
                self.walks = false;
                self.leave(cx);
            }
        }
        self.ask(cx);
        if self.asking.is_none() {
            self.fulfil(cx);
        }
        true
    }

    /// Nothing was typed for a while.
    pub fn rest(&mut self, cx: &mut Context<Self>) {
        self.go_on(cx);
        self.end_waiting(cx);
    }

    fn go_on(&mut self, cx: &mut Context<Self>) {
        (self.is_settled, self.is_rested) = (true, true);
        if self.wish.is_some() {
            if self.aim.is_none() && !self.walks {
                self.give_tab(cx);
            } else if self.asking.is_none() {
                self.fulfil(cx);
            }
            return;
        }
        if settings::get(cx).completes == Completes::AfterPause && self.dismissed.is_none() {
            self.advise(cx);
            self.open(cx);
        }
    }

    /// The shell, or the program that runs now, may know better.
    fn give_tab(&mut self, cx: &mut Context<Self>) {
        if self.wish.take() == Some(Wish::Tab) {
            self.terminal
                .update(cx, |terminal, cx| terminal.send(b"\t".to_vec(), cx));
        }
    }

    /// A key went to the shell. What waited for an answer is no longer wanted.
    pub fn press(&mut self) {
        (self.wish, self.limit) = (None, None);
        (self.is_settled, self.is_rested) = (false, false);
    }

    /// Somebody has clicked elsewhere, or looks at older lines.
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.wish = None;
        self.walks = false;
        self.leave(cx);
        self.end_waiting(cx);
    }

    /// Whether the key was for the list.
    pub fn key(&mut self, key: &Key, cx: &mut Context<Self>) -> bool {
        let is_plain = !key.held.control && !key.held.alt && !key.held.shift;
        let is_call = key.name == "space" && key.held.control && !key.held.alt && !key.held.shift;
        if is_call {
            return self.call(cx);
        }
        if !is_plain {
            return false;
        }
        if key.name == "tab" {
            return self.tab(cx);
        }
        let Some(shown) = self.shown.as_mut().filter(|shown| !shown.is_leaving) else {
            return false;
        };
        let last = shown.rows.len() - 1;
        match key.name {
            "down" => {
                shown.chosen = (shown.chosen + 1).min(last);
                shown.is_entered = true;
            }
            "up" if shown.is_entered => shown.chosen = shown.chosen.saturating_sub(1),
            "enter" if shown.is_entered => {
                self.choose(cx);
                return true;
            }
            "escape" => {
                self.dismissed.clone_from(&self.aim);
                self.hide(cx);
                return true;
            }
            _ => return false,
        }
        self.scroll
            .scroll_to_item(shown.chosen, ScrollStrategy::Nearest);
        cx.notify();
        true
    }

    /// Takes what is lit, once it is known what stands on the line.
    fn choose(&mut self, cx: &mut Context<Self>) {
        if self.is_settled {
            self.take(shown_choice(self.shown.as_ref()), cx);
        } else {
            self.wait(Wish::Take, cx);
        }
    }

    /// Somebody wants to know it, so also what is not asked for by itself.
    fn ask_now(&mut self, cx: &mut Context<Self>) {
        self.called.clone_from(&self.aim);
        self.ask(cx);
    }

    fn call(&mut self, cx: &mut Context<Self>) -> bool {
        if self.aim.is_none() {
            return false;
        }
        self.dismissed = None;
        self.ask_now(cx);
        if self.live().is_none() {
            self.advise(cx);
            if self.asking.is_some() || !self.is_settled {
                self.wish = Some(Wish::Open);
            } else {
                self.open(cx);
            }
        }
        true
    }

    fn tab(&mut self, cx: &mut Context<Self>) -> bool {
        let has_nothing = self.aim.is_none() && !self.walks && self.is_settled;
        if !Self::is_wanted(cx) || self.line.is_none() || has_nothing {
            return false;
        }
        self.advise(cx);
        self.ask_now(cx);
        self.wait(Wish::Tab, cx);
        if self.is_settled && (self.asking.is_none() || self.live().is_some() && !self.walks) {
            self.fulfil(cx);
        }
        self.end_waiting(cx);
        true
    }

    /// The answer is there, and so is every letter.
    fn fulfil(&mut self, cx: &mut Context<Self>) {
        if !self.is_settled {
            return;
        }
        match self.wish.take() {
            Some(Wish::Tab) if self.live().is_some() => {
                self.take(shown_choice(self.shown.as_ref()), cx);
            }
            Some(Wish::Tab) => {
                let mut rows = self.rows(cx);
                match rows.len() {
                    // The way ends here.
                    0 if self.walks || self.is_sure && self.is_path() => {}
                    0 => {
                        self.wish = Some(Wish::Tab);
                        self.give_tab(cx);
                    }
                    1 => self.take(rows.pop(), cx),
                    _ => {
                        self.open(cx);
                    }
                }
            }
            Some(Wish::Open) => self.open(cx),
            // The list may have changed, so that nothing in it is chosen any more.
            Some(Wish::Take) if self.live().is_some_and(|shown| shown.is_entered) => {
                self.take(shown_choice(self.shown.as_ref()), cx);
            }
            Some(Wish::Take) => {}
            None => {}
        }
    }

    fn is_path(&self) -> bool {
        let aim = self.aim.as_ref();
        aim.is_some_and(|aim| aim.words[aim.at].contains('/'))
    }

    fn rows(&mut self, cx: &mut Context<Self>) -> Vec<Choice> {
        let Some(aim) = self.aim.clone() else {
            return Vec::new();
        };
        let remembered = self
            .terminal
            .update(cx, |terminal, cx| terminal.remembered(cx));
        let is_answer = self.answered.as_ref().is_some_and(|it| covers(it, &aim));
        let offered: &[Offered] = if is_answer { &self.offered } else { &[] };
        let history = remembered.read(cx).history();
        // All the commands of years would be read again with every letter.
        let of = Of {
            words: aim.words[..aim.at].to_vec(),
            count: history.done().len(),
            last: history.done().last().cloned(),
        };
        let used = match self.used.take() {
            Some((same, used)) if same == of => used,
            _ => aim.used(history),
        };
        let choices = aim.choices(offered, &used);
        self.used = Some((of, used));
        choices
    }

    /// The same list for what is known now. What the user has chosen stays chosen, and so does
    /// what is lit when only the answer of the server `is_late`.
    fn sift(&mut self, is_late: bool, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let Some(aim) = self.aim.clone().filter(|_| !rows.is_empty()) else {
            // The server may still know something.
            if self.asking.is_none() {
                self.leave(cx);
            }
            return;
        };
        let Some(shown) = &mut self.shown else {
            return;
        };
        let before = shown.rows.get(shown.chosen).map(|row| row.text.as_str());
        let again = rows
            .iter()
            .position(|row| Some(row.text.as_str()) == before);
        let keeps = is_late || shown.is_entered;
        shown.chosen = again.filter(|_| keeps).unwrap_or(0);
        shown.is_entered &= again.is_some();
        shown.begun = aim.begun().chars().count();
        shown.rows = rows;
        shown.aim = aim;
        self.scroll
            .scroll_to_item(shown.chosen, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        if self.live().is_some() {
            return;
        }
        let rows = self.rows(cx);
        let (Some(aim), Some(line)) = (self.aim.clone(), &self.line) else {
            return;
        };
        if rows.is_empty() {
            return;
        }
        let (row, column) = line.place(aim.start());
        let below = line.place(line.cursor).0.saturating_sub(row);
        let row = self.place.cursor.saturating_sub(below);
        // It must have room for all of its rows, also when others come in their place.
        let most = height(ROWS);
        let under = theme::TERMINAL_TOP + self.place.cell.height * f32::from(row + 1);
        let over = under - self.place.cell.height;
        let rest = self.place.bounds.height - under;
        let is_above = rest < most && over > rest;
        self.shown = Some(Shown {
            begun: aim.begun().chars().count(),
            aim,
            rows,
            chosen: 0,
            is_entered: false,
            row,
            column,
            is_above,
            since: cx.background_executor().now(),
            is_leaving: false,
        });
        self.fading = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_mut().filter(|shown| !shown.is_leaving) else {
            return;
        };
        cx.notify();
        if !motion::is_on(cx) {
            self.shown = None;
            return;
        }
        shown.is_leaving = true;
        shown.since = cx.background_executor().now();
        self.fading = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADE).await;
            let _ = this.update(cx, |this, cx| {
                this.shown = None;
                cx.notify();
            });
        }));
    }

    fn take(&mut self, choice: Option<Choice>, cx: &mut Context<Self>) {
        let edit = choice.as_ref().zip(self.aim.as_ref());
        let edit = edit.and_then(|(choice, aim)| aim.edit(choice));
        self.wish = None;
        let Some((choice, edit)) = choice.zip(edit) else {
            self.hide(cx);
            return;
        };
        self.walks = choice.text.ends_with('/') && edit.delete == 0;
        self.is_settled = false;
        self.terminal
            .update(cx, |terminal, cx| terminal.edit(&edit, cx));
        cx.emit(ListEvent::Typed(edit));
        if !self.walks {
            self.leave(cx);
        }
    }

    /// Asks the server about the word, unless its answer is there or on its way.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let Some(aim) = self.aim.clone() else {
            return;
        };
        let is_called = self.called.as_ref();
        let is_called = is_called.is_some_and(|called| called.is_same_word(&aim));
        let is_begun = matches!(self.knows, Knows::Is(_));
        if is_begun && aim.runs_project() && !is_called {
            self.asking = None;
            return;
        }
        let is_known = self.answered.as_ref().is_some_and(|it| covers(it, &aim));
        if is_known && self.offered.len() < CUT {
            self.asking = None;
            return;
        }
        if self.asking.as_ref().is_some_and(|(asked, _)| *asked == aim) {
            return;
        }
        let terminal = self.terminal.read(cx);
        let task = match &self.knows {
            Knows::Nothing => {
                let helper = terminal.helper(cx);
                let beginning = cx.spawn(async move |this, cx| {
                    let helper = helper.await;
                    let _ = this.update(cx, |this, cx| {
                        this.knows = Knows::Is(helper);
                        this.asking = None;
                        this.ask(cx);
                    });
                });
                self.knows = Knows::Begins(beginning);
                Task::ready(())
            }
            // Whoever waits for it asks about whatever is there then.
            Knows::Begins(_) => Task::ready(()),
            Knows::Is(None) => {
                self.hear(aim, None, cx);
                return;
            }
            Knows::Is(Some(helper)) => {
                let answer = helper.complete(aim.asked(terminal.folder()));
                let asked = aim.clone();
                cx.spawn(async move |this, cx| {
                    let offered = answer.await;
                    let _ = this.update(cx, |this, cx| this.hear(asked, offered, cx));
                })
            }
        };
        self.asking = Some((aim, task));
    }

    fn hear(&mut self, asked: Aim, offered: Option<Vec<Offered>>, cx: &mut Context<Self>) {
        self.asking = None;
        self.is_sure = offered.is_some();
        (self.answered, self.offered) = (Some(asked), offered.unwrap_or_default());
        if self.live().is_some() {
            self.sift(!self.walks, cx);
        }
        if self.wish.is_some() {
            self.fulfil(cx);
        } else if self.is_rested && self.live().is_none() {
            self.go_on(cx);
        }
        // The rows of the next folder are there: from now on it is a list like any other.
        if self.is_settled && self.wish.is_none() {
            self.walks = false;
        }
        self.end_waiting(cx);
    }

    /// Says once what the server is missing.
    fn advise(&mut self, cx: &mut Context<Self>) {
        let is_missing = matches!(&self.knows, Knows::Is(Some(helper)) if !helper.has_rules());
        if !is_missing {
            return;
        }
        if !std::mem::replace(&mut self.is_advised, true) {
            self.terminal
                .update(cx, |terminal, cx| terminal.advise(ADVICE.into(), cx));
        }
    }

    /// What is in sight, for tests.
    pub fn sight(&self) -> Option<Sight> {
        let shown = self.shown.as_ref()?;
        Some(Sight {
            rows: shown.rows.iter().map(|row| row.text.clone()).collect(),
            chosen: shown.chosen,
            place: (shown.row, shown.column),
            is_above: shown.is_above,
            is_leaving: shown.is_leaving,
        })
    }

    fn render_row(&self, ix: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let shown = self.shown.as_ref()?;
        let choice = shown.rows.get(ix)?;
        let colors = cx.theme();
        let at = choice.text.char_indices().nth(shown.begun);
        let (begun, rest) = choice
            .text
            .split_at(at.map_or(choice.text.len(), |at| at.0));
        let is_live = !shown.is_leaving;
        Some(
            h_flex()
                .id(("completion", ix))
                .test_support()
                .h(theme::COMPLETION_ROW)
                .w_full()
                .px_2()
                .gap_2()
                .rounded(theme::CHIP_RADIUS)
                .when(ix == shown.chosen, |row| {
                    row.bg(colors.primary.opacity(theme::COMPLETION_MARK))
                })
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font_family(colors.mono_font_family.clone())
                        .font_features(theme::plain_letters())
                        .child(
                            div()
                                .text_color(colors.link)
                                .child(SharedString::from(begun.to_owned())),
                        )
                        .child(SharedString::from(rest.to_owned())),
                )
                .children(choice.why.map(|why| {
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(why)
                }))
                .when(choice.from_history, |row| {
                    row.child(
                        Icon::new(IconName::RotateCcw)
                            .flex_none()
                            .size(theme::SMALL_ICON)
                            .text_color(colors.muted_foreground),
                    )
                })
                .when(is_live, |row| {
                    row.cursor_pointer()
                        .hover(|row| row.bg(colors.list_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(shown) = &mut this.shown {
                                (shown.chosen, shown.is_entered) = (ix, true);
                                this.choose(cx);
                            }
                        }))
                })
                .into_any_element(),
        )
    }
}

fn shown_choice(shown: Option<&Shown>) -> Option<Choice> {
    let shown = shown?;
    shown.rows.get(shown.chosen).cloned()
}

/// What a test can see of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sight {
    pub rows: Vec<String>,
    pub chosen: usize,
    pub place: (u16, u16),
    pub is_above: bool,
    pub is_leaving: bool,
}

impl Render for CompletionList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return div();
        };
        let passed = cx
            .background_executor()
            .now()
            .saturating_duration_since(shown.since);
        let part = if motion::is_on(cx) {
            motion::part(passed, FADE)
        } else {
            1.
        };
        if part < 1. {
            window.request_animation_frame();
        }
        let part = motion::settle(part);
        let is_there = if shown.is_leaving { 1. - part } else { part };
        let way = theme::COMPLETION_WAY * (1. - is_there);
        let colors = cx.theme();
        let count = shown.rows.len();
        let list = uniform_list(
            "completions",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let rows = range.filter_map(|ix| this.render_row(ix, cx));
                rows.collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let place = &self.place;
        let left = theme::TERMINAL_EDGE + place.cell.width * f32::from(shown.column)
            - theme::COMPLETION_EDGE * 2.;
        let width = theme::COMPLETION_WIDTH.min(place.bounds.width);
        let left = left.min(place.bounds.width - width).max(Pixels::ZERO);
        let top = theme::TERMINAL_TOP + place.cell.height * f32::from(shown.row);
        let under = top + place.cell.height;
        let room = if shown.is_above {
            top
        } else {
            place.bounds.height - under
        };
        let high = height(count.min(ROWS));
        let list = div()
            .id("completions")
            .test_support()
            .absolute()
            .left(left)
            .w(width)
            .h(high.min(room))
            .p(theme::COMPLETION_EDGE)
            .bg(colors.popover)
            .border_1()
            .border_color(colors.input)
            .rounded(colors.radius)
            .shadow_lg()
            .opacity(is_there)
            .when(!shown.is_leaving, |list| {
                list.occlude()
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            })
            .child(list);
        let list = if shown.is_above {
            list.bottom(place.bounds.height - top + way)
        } else {
            list.top(under - way)
        };
        div().absolute().top_0().left_0().size_full().child(list)
    }
}
