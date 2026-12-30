//! Finds a command that was used before, on this server or on any other.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, HighlightStyle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, TestSupportExt as _,
    UniformListScrollHandle, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, WindowExt as _,
        dialog::DialogEntrance,
        h_flex,
        input::{Delete, Input, InputEvent, InputState, MoveDown, MoveUp},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use jiff::tz::TimeZone;
use rmote_core::Done;

use crate::{
    block_view::{ended_with, lasts},
    controls::{self, Segment, segments},
    remembering::{self, Remembered, Whose},
    start::ago,
    terminal_view::TerminalView,
    theme,
    workspace::Workspace,
};

/// The commands of one server.
struct Source {
    name: SharedString,
    remembered: Entity<Remembered>,
}

struct Found {
    done: Done,
    source: usize,
}

pub(crate) struct HistoryWindow {
    workspace: WeakEntity<Workspace>,
    view: Entity<TerminalView>,
    input: Entity<InputState>,
    own: Source,
    /// Everybody's. Read as soon as somebody wants them.
    all: Option<Vec<Source>>,
    /// Their names, and whose they are.
    servers: Vec<(SharedString, Whose)>,
    only_good: bool,
    found: Vec<Found>,
    chosen: usize,
    scroll: UniformListScrollHandle,
    subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub(crate) fn show_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let Some(view) = self.active_view() else {
            return;
        };
        let name = self.name_of_tab(cx);
        let hosts = self.library().read(cx).hosts().hosts().iter();
        let servers = hosts.map(|host| (host.name.clone().into(), Whose::Server(host.id)));
        let servers = servers.collect();
        let workspace = cx.weak_entity();
        let history = cx.new(|cx| HistoryWindow::new(workspace, view, name, servers, window, cx));
        let shown = history.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .close_button(false)
                .entrance(DialogEntrance::default())
                .w(theme::HISTORY_WIDTH)
                .p_0()
                .child(shown.clone())
        });
        history.update(cx, |history, cx| {
            history
                .input
                .update(cx, |input, cx| input.focus(window, cx));
        });
    }
}

impl HistoryWindow {
    fn new(
        workspace: WeakEntity<Workspace>,
        view: Entity<TerminalView>,
        name: SharedString,
        servers: Vec<(SharedString, Whose)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let terminal = view.read(cx).terminal().clone();
        let begun = terminal.read(cx).line().filter(|line| line.is_at_end());
        let begun = begun.map(|line| line.text).unwrap_or_default();
        let remembered = terminal.update(cx, |terminal, cx| terminal.remembered(cx));
        let input = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("Part of a command");
            input.default_value(begun)
        });
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.chosen = 0;
                    this.look(cx);
                }
                InputEvent::PressEnter { secondary, .. } => {
                    this.finish(this.chosen, *secondary, window, cx);
                }
                _ => {}
            }),
            cx.observe(&remembered, |this, _, cx| this.look(cx)),
        ];
        let mut this = Self {
            workspace,
            view,
            input,
            own: Source { name, remembered },
            all: None,
            servers,
            only_good: true,
            found: Vec::new(),
            chosen: 0,
            scroll: UniformListScrollHandle::new(),
            subscriptions,
        };
        this.look(cx);
        this
    }

    fn sources(&self) -> &[Source] {
        self.all
            .as_deref()
            .unwrap_or_else(|| std::slice::from_ref(&self.own))
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let part = self.input.read(cx).value();
        let mut found = Vec::new();
        for (source, one) in self.sources().iter().enumerate() {
            let history = one.remembered.read(cx).history();
            let fitting = history.find(&part, self.only_good).into_iter().cloned();
            found.extend(fitting.map(|done| Found { done, source }));
        }
        if self.all.is_some() {
            found.sort_by_key(|one| std::cmp::Reverse(one.done.at));
        }
        self.found = found;
        self.choose(self.chosen, cx);
    }

    fn choose(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.chosen = ix.min(self.found.len().saturating_sub(1));
        self.scroll
            .scroll_to_item(self.chosen, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn show_all(&mut self, wants_all: bool, cx: &mut Context<Self>) {
        self.chosen = 0;
        if !wants_all {
            self.all = None;
            self.look(cx);
            return;
        }
        let mut all: Vec<Source> = Vec::new();
        for (name, whose) in &self.servers {
            let remembered = remembering::of(whose, cx);
            let looking = cx.observe(&remembered, |this, _, cx| this.look(cx));
            self.subscriptions.push(looking);
            let name = name.clone();
            all.push(Source { name, remembered });
        }
        let own = &self.own.remembered;
        if all.iter().all(|one| one.remembered != *own) {
            all.push(Source {
                name: self.own.name.clone(),
                remembered: own.clone(),
            });
        }
        self.all = Some(all);
        self.look(cx);
    }

    fn finish(&mut self, ix: usize, runs: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.found.get(ix) else {
            return;
        };
        let (command, view) = (found.done.command.clone(), self.view.clone());
        window.close_dialog(cx);
        window.focus(&view.read(cx).focus(), cx);
        // It may ask something: in a dialog after this one.
        window.defer(cx, move |window, cx| {
            view.update(cx, |view, cx| view.insert(&command, runs, window, cx));
        });
    }

    /// Makes a snippet of it, in the window for them.
    fn keep(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.found.get(ix) else {
            return;
        };
        let (command, workspace) = (found.done.command.clone(), self.workspace.clone());
        window.close_dialog(cx);
        window.defer(cx, move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.show_snippets(Some(command), window, cx);
            });
        });
    }

    fn forget(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(found) = self.found.get(ix) else {
            return;
        };
        let command = found.done.command.clone();
        let remembered = self.sources()[found.source].remembered.clone();
        remembered.update(cx, |remembered, cx| remembered.forget(&command, cx));
        self.look(cx);
    }

    fn render_row(&self, ix: usize, now: u64, zone: &TimeZone, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let Some(Found { done, source }) = self.found.get(ix) else {
            return div().into_any_element();
        };
        let mut lines = done.command.lines();
        let first = lines.next().unwrap_or_default().to_owned();
        let more = match lines.count() {
            0 => None,
            1 => Some("+1 line".to_owned()),
            count => Some(format!("+{count} lines")),
        };
        let part = self.input.read(cx).value();
        let marks = matches(&first, &part).into_iter().map(|range| {
            let style = HighlightStyle {
                color: Some(colors.link),
                ..HighlightStyle::default()
            };
            (range, style)
        });
        let words = StyledText::new(first.clone()).with_highlights(marks);
        let place = match (&self.all, &done.folder) {
            (Some(all), _) => Some(all[*source].name.clone()),
            (None, folder) => folder.clone().map(Into::into),
        };
        let (icon, color) = if done.is_good() {
            (IconName::Check, theme::succeeded())
        } else {
            (IconName::X, theme::failed())
        };
        let end = done.code.filter(|code| *code != 0).map(ended_with);
        let end = end.or_else(|| lasts(std::time::Duration::from_secs(done.lasted)));
        let note = |text: SharedString| {
            div()
                .flex_none()
                .max_w(theme::HISTORY_NOTE)
                .truncate()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .child(text)
        };
        h_flex()
            .id(("command", ix))
            .test_support()
            .group("command")
            .h(theme::HISTORY_ROW)
            .w_full()
            .px_3()
            .gap_3()
            .rounded(colors.radius)
            .cursor_pointer()
            .hover(|row| row.bg(colors.list_hover))
            .when(ix == self.chosen, |row| row.bg(colors.list_active))
            .child(
                Icon::new(icon)
                    .flex_none()
                    .size(theme::SMALL_ICON)
                    .text_color(color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(colors.mono_font_family.clone())
                    .font_features(theme::plain_letters())
                    .child(words),
            )
            .children(more.map(|more| note(more.into())))
            .children(end.map(|end| {
                note(end.into()).text_color(if done.is_good() {
                    colors.muted_foreground
                } else {
                    theme::failed()
                })
            }))
            .children(place.map(note))
            .child(note(ago(done.at, now, zone).into()))
            .child(
                h_flex()
                    .flex_none()
                    .invisible()
                    .group_hover("command", |button| button.visible())
                    .child(
                        controls::icon(("save command", ix))
                            .icon(IconName::BookmarkPlus)
                            .tooltip("Save as a snippet")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.keep(ix, window, cx);
                            })),
                    )
                    .child(
                        controls::icon(("forget", ix))
                            .icon(IconName::Trash)
                            .tooltip("Forget it")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.forget(ix, cx);
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.finish(ix, false, window, cx);
            }))
            .into_any_element()
    }
}

/// Where the words that were looked for stand.
fn matches(text: &str, part: &str) -> Vec<std::ops::Range<usize>> {
    let (lower, part) = (text.to_lowercase(), part.to_lowercase());
    // Some letters become longer: then the places would be wrong.
    if lower.len() != text.len() {
        return Vec::new();
    }
    let words = part.split_whitespace();
    let mut found: Vec<_> = words
        .filter_map(|word| lower.find(word).map(|at| at..at + word.len()))
        .filter(|range| text.is_char_boundary(range.start) && text.is_char_boundary(range.end))
        .collect();
    found.sort_by_key(|range| range.start);
    let mut end = 0;
    found.retain(|range| {
        let is_free = range.start >= end;
        end = end.max(range.end);
        is_free
    });
    found
}

impl Render for HistoryWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let is_all = self.all.is_some();
        let count = match self.found.len() {
            1 => "1 command".to_owned(),
            count => format!("{count} commands"),
        };
        let this = cx.entity();
        let pick = |wants_all: bool| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.show_all(wants_all, cx));
            }
        };
        let good = controls::tool("only what worked")
            .icon(IconName::Check)
            .label("Only what worked")
            .on_click(cx.listener(|this, _, _, cx| {
                this.only_good = !this.only_good;
                this.look(cx);
            }));
        let good = if self.only_good {
            controls::lit(good, cx)
        } else {
            good
        };
        let list = uniform_list(
            "history",
            self.found.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                let (now, zone) = (now.unwrap_or_default().as_secs(), TimeZone::system());
                range
                    .map(|ix| this.render_row(ix, now, &zone, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let key = |key: &'static str, what: &'static str| {
            h_flex()
                .gap_1p5()
                .child(div().text_color(colors.foreground).child(key))
                .child(what)
        };
        v_flex()
            .id("command history")
            .test_support()
            .w_full()
            // The field would keep these keys to itself.
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                this.choose(this.chosen + 1, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                this.choose(this.chosen.saturating_sub(1), cx);
            }))
            .capture_action(cx.listener(|this, _: &Delete, _, cx| {
                let input = this.input.read(cx);
                // Before letters it deletes them.
                if input.cursor() >= input.value().len() {
                    cx.stop_propagation();
                    this.forget(this.chosen, cx);
                }
            }))
            .child(
                v_flex()
                    .p_4()
                    .pb_2()
                    .gap_3()
                    .child(
                        Input::new(&self.input)
                            .prefix(Icon::new(IconName::Search).size(theme::SMALL_ICON)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(segments(
                                "whose commands",
                                [
                                    Segment::new("This server", !is_all, pick(false)),
                                    Segment::new("All servers", is_all, pick(true)),
                                ],
                            ))
                            .child(good)
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(colors.muted_foreground)
                                    .child(count),
                            ),
                    ),
            )
            .child(
                div()
                    .h(theme::HISTORY_LIST)
                    .px_2()
                    .when(self.found.is_empty(), |place| {
                        place.child(
                            div()
                                .id("no such command")
                                .test_support()
                                .p_3()
                                .text_color(colors.muted_foreground)
                                .child("Nothing like this"),
                        )
                    })
                    .child(list),
            )
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_4()
                    .border_t_1()
                    .border_color(colors.border)
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(key("Enter", "Insert"))
                    .child(key("Ctrl+Enter", "Run"))
                    .child(key("Del", "Forget"))
                    .child(div().flex_1())
                    .child("Lines where a password is seen are left out"),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn the_words_are_marked_where_they_stand() {
        assert_eq!(matches("sudo Systemctl", "SYS su"), [0..2, 5..8]);
        assert_eq!(
            matches("make make", "make ma"),
            std::slice::from_ref(&(0..4))
        );
        assert!(matches("ls", "").is_empty());
        assert_eq!(matches("cat файл", "ФАЙЛ"), std::slice::from_ref(&(4..12)));
    }
}
