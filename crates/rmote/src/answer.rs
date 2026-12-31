//! Buttons that show what became of a click.

use std::time::Duration;

use gpui_kit::{
    App, ClickEvent, IntoElement, RenderOnce, SharedString, Styled as _, Task, Window,
    assets::IconName,
    component::{ActiveTheme as _, Icon, button::Button},
};

/// A server on the same table answers at once, and nobody would see that anything has happened.
const LEAST: Duration = Duration::from_millis(400);
/// How long the outcome stays.
const TOLD: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Quiet,
    /// The picture turns, at least for a moment.
    Begun,
    /// Now it depends on the work.
    Going,
    Over {
        is_good: bool,
    },
}

/// What a button remembers from one picture to the next.
#[derive(Default)]
struct Memory {
    phase: Phase,
    timer: Option<Task<()>>,
}

impl Memory {
    /// Goes on by itself after `time`.
    fn go(
        memory: &gpui_kit::Entity<Self>,
        phase: Phase,
        time: Duration,
        next: Phase,
        cx: &mut App,
    ) {
        memory.update(cx, |this, cx| {
            this.phase = phase;
            this.timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(time).await;
                let _ = this.update(cx, |this: &mut Self, cx| {
                    this.phase = next;
                    cx.notify();
                });
            }));
            cx.notify();
        });
    }
}

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Tells that the click has arrived, that the work goes on, and how it ended. Only work that a click
/// has begun: what happens by itself does not move the button.
#[derive(IntoElement)]
pub struct Answering {
    id: SharedString,
    button: Button,
    icon: IconName,
    is_busy: bool,
    is_good: Option<bool>,
    act: Option<Handler>,
}

/// `button` needs neither an icon nor something to do yet. `id` is its own once more.
pub fn answering(id: impl Into<SharedString>, icon: IconName, button: Button) -> Answering {
    Answering {
        id: id.into(),
        button,
        icon,
        is_busy: false,
        is_good: Some(true),
        act: None,
    }
}

impl Answering {
    /// The work is not over yet.
    pub fn busy(mut self, is_busy: bool) -> Self {
        self.is_busy = is_busy;
        self
    }

    /// Counts when the work is over. `None` when that is not clear yet, and nothing is told then.
    pub fn good(mut self, is_good: Option<bool>) -> Self {
        self.is_good = is_good;
        self
    }

    pub fn on_click(mut self, act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.act = Some(Box::new(act));
        self
    }
}

impl RenderOnce for Answering {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("answer of {}", self.id));
        let memory = window.use_keyed_state(key, cx, |_, _| Memory::default());
        let mut phase = memory.read(cx).phase;
        if phase == Phase::Going && !self.is_busy {
            phase = match self.is_good {
                Some(is_good) => Phase::Over { is_good },
                None => Phase::Quiet,
            };
            Memory::go(&memory, phase, TOLD, Phase::Quiet, cx);
        }
        let colors = cx.theme();
        let button = match phase {
            Phase::Quiet => self.button.icon(self.icon),
            // Clicks do not arrive meanwhile.
            Phase::Begun | Phase::Going => self.button.icon(self.icon).loading(true),
            Phase::Over { is_good: true } => self
                .button
                .icon(Icon::new(IconName::Check).text_color(colors.success)),
            Phase::Over { is_good: false } => self
                .button
                .icon(Icon::new(IconName::TriangleAlert).text_color(colors.danger)),
        };
        let act = self.act;
        button.on_click(move |event, window, cx| {
            if matches!(memory.read(cx).phase, Phase::Begun | Phase::Going) {
                return;
            }
            Memory::go(&memory, Phase::Begun, LEAST, Phase::Going, cx);
            if let Some(act) = &act {
                act(event, window, cx);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui_kit::{
        AppContext as _, Context, ParentElement as _, Render, TestAppContext, VisualTestContext,
        component::Root, div, test::TestWindowExt as _,
    };

    use super::*;
    use crate::controls;

    struct Page {
        clicks: Rc<Cell<usize>>,
        is_busy: Rc<Cell<bool>>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.clicks.clone();
            div().size_full().child(
                answering("try", IconName::RefreshCw, controls::icon("try"))
                    .busy(self.is_busy.get())
                    .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
            )
        }
    }

    #[gpui_kit::test]
    fn a_second_click_waits_for_the_end_of_the_first(cx: &mut TestAppContext) {
        cx.update(gpui_kit::component::init);
        let (clicks, is_busy) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(true)));
        let page = Page {
            clicks: clicks.clone(),
            is_busy: is_busy.clone(),
        };
        let window = cx.add_window(|window, cx| {
            let page = cx.new(|_| page);
            Root::new(page, window, cx)
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        let click = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.click("try", cx);
            });
            cx.run_until_parked();
        };
        click(cx);
        click(cx);
        assert_eq!(clicks.get(), 1);
        // Longer than the shortest time, and still at work.
        cx.executor().advance_clock(LEAST * 2);
        click(cx);
        assert_eq!(clicks.get(), 1);
        is_busy.set(false);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        click(cx);
        assert_eq!(clicks.get(), 2);
    }
}
