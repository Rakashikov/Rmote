//! The keyboard in the lists of the statistics.

use gpui_kit::{
    App, Context, Div, Focusable as _, InteractiveElement as _, ScrollStrategy, Stateful, Window,
};
use rmote_core::Act;

use super::{StatisticsWindow, menus::Subject};
use crate::{
    actions::{
        LineDown, LineEnd, LineFirst, LineLast, LineLeave, LineOpen, LinePageDown, LinePageUp,
        LineUp,
    },
    statistics::Page,
};

/// So many lines at once.
const LEAP: isize = 15;

impl StatisticsWindow {
    pub(super) fn listen(window: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        window
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.walk(-1, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.walk(1, cx)))
            .on_action(cx.listener(|this, _: &LinePageUp, _, cx| this.walk(-LEAP, cx)))
            .on_action(cx.listener(|this, _: &LinePageDown, _, cx| this.walk(LEAP, cx)))
            .on_action(cx.listener(|this, _: &LineFirst, _, cx| this.walk(isize::MIN, cx)))
            .on_action(cx.listener(|this, _: &LineLast, _, cx| this.walk(isize::MAX, cx)))
            .on_action(cx.listener(|this, _: &LineOpen, window, cx| {
                if let Some(one) = this.picked(cx) {
                    this.show_log(one.thing, one.name.into(), None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &LineEnd, window, cx| {
                if this.page == Page::Processes {
                    this.ask_to_end(None, window, cx);
                } else if let Some(one) = this.picked(cx).filter(|one| one.runs) {
                    this.begin(&one.order(Act::Stop), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &LineLeave, window, cx| this.leave(window, cx)))
    }

    /// Those in the list, in their order.
    fn subjects(&self, cx: &App) -> Vec<Subject> {
        match self.page {
            Page::Services => self.services(cx),
            Page::Containers => self.containers(cx),
            _ => Vec::new(),
        }
    }

    /// The chosen one, while it is in the list.
    pub(super) fn picked(&self, cx: &App) -> Option<Subject> {
        let name = self.picked.as_ref()?;
        self.subjects(cx).into_iter().find(|one| one.name == *name)
    }

    fn walk(&mut self, by: isize, cx: &mut Context<Self>) {
        let to = |now: Option<usize>, count: usize| {
            let last = count.checked_sub(1)?;
            let to = match (now, by) {
                (Some(now), _) => now.saturating_add_signed(by),
                (None, isize::MAX) => last,
                (None, _) => 0,
            };
            Some(to.min(last))
        };
        let place = if self.page == Page::Processes {
            let chosen = self.chosen;
            let Some((programs, shown)) = self.list(cx) else {
                return;
            };
            let key = |ix: usize| {
                let one = programs.all.get(*shown.get(ix)?)?;
                Some((one.pid, one.started))
            };
            let now = chosen.and_then(|_| (0..shown.len()).find(|ix| key(*ix) == chosen));
            let place = to(now, shown.len());
            if let Some(key) = place.and_then(key) {
                self.choose(key, cx);
            }
            place
        } else {
            let all = self.subjects(cx);
            let now = self.picked.as_ref();
            let now = now.and_then(|name| all.iter().position(|one| one.name == *name));
            let place = to(now, all.len());
            if let Some(one) = place.and_then(|ix| all.get(ix)) {
                self.picked = Some(one.name.clone());
                cx.notify();
            }
            place
        };
        if let Some(place) = place {
            self.scroll.scroll_to_item(place, ScrollStrategy::Nearest);
        }
    }

    /// First what is sought, then what is chosen.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_seeking = self.search.focus_handle(cx).is_focused(window);
        if is_seeking && !self.search.read(cx).value().is_empty() {
            let search = self.search.clone();
            search.update(cx, |search, cx| search.set_value("", window, cx));
        } else {
            (self.chosen, self.picked) = (None, None);
            self.forget_notice();
            self.focus.focus(window, cx);
        }
        cx.notify();
    }
}
