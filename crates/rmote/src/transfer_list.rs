//! What goes to and from a server, below its files.

use std::{collections::HashSet, ops::Range, path::PathBuf};

use gpui_kit::{
    AnyElement, App, Bounds, Context, DispatchPhase, Entity, EventEmitter, Focusable as _, Hsla,
    InteractiveElement as _, IntoElement, MouseMoveEvent, ParentElement as _, PathPromptOptions,
    PlatformInput, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogId,
        h_flex, v_flex,
    },
    div, fill, point,
    prelude::FluentBuilder as _,
    relative, size, uniform_list,
};
use rmote_core::{Clash, Direction, RemotePath, State, Transfer};

use crate::{
    answer::answering,
    connection::Connection,
    controls,
    effects::{self, Spot},
    file_panel::{FilePanel, bytes},
    file_questions, popup, settings, theme,
};

/// Where downloads go, the same for every server. Empty until somebody chose.
pub struct Downloads(pub Option<PathBuf>);

/// What a server has done with the transfers.
pub struct Moved;

impl EventEmitter<Moved> for Connection {}

/// The question about a name that is taken, which is in sight.
pub(crate) struct Asking {
    transfer: u64,
    name: String,
    dialog: DialogId,
}

impl FilePanel {
    pub fn transfers<'a>(&self, cx: &'a App) -> &'a [Transfer] {
        self.connection.read(cx).transfers()
    }

    /// After a look at what the transfers do now.
    pub(crate) fn follow_transfers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let transfers = self.connection.read(cx).transfers();
        let arrived = transfers.iter().filter(|one| {
            let is_done = matches!(one.state, State::Done { .. });
            is_done && one.direction == Direction::Up && Some(&one.there) == self.path.as_ref()
        });
        let arrived: Vec<_> = arrived.collect();
        let new = arrived.iter().filter(|one| !self.arrived.contains(&one.id));
        let new: HashSet<String> = new.map(|one| one.name.clone()).collect();
        let is_news = !new.is_empty();
        self.arrived = arrived.iter().map(|one| one.id).collect();
        self.news.tell(new, cx);
        let transfers = self.connection.read(cx).transfers();
        self.speeds.retain(|id, _| {
            let one = transfers.iter().find(|one| one.id == *id);
            one.is_some_and(|one| matches!(one.state, State::Runs { .. }))
        });
        for one in transfers {
            if let State::Runs { per_second, .. } = one.state {
                let speeds = self.speeds.entry(one.id).or_default();
                speeds.push(per_second);
                let old = speeds.len().saturating_sub(theme::SPEEDS);
                speeds.drain(..old);
            }
        }
        if is_news {
            self.look_again(window, cx);
        }
        let is_answered = self.asking.as_ref().is_some_and(|asking| {
            let transfers = self.connection.read(cx).transfers();
            !transfers.iter().any(|one| {
                let name = question(one);
                one.id == asking.transfer && name == Some(asking.name.as_str())
            })
        });
        if is_answered && let Some(asking) = self.asking.take() {
            window.close_dialog_by_id(asking.dialog, cx);
        }
        // Whoever types in a terminal must not answer by accident.
        if self.focus_handle(cx).contains_focused(window, cx) {
            let waiting = self.connection.read(cx).transfers().iter();
            let mut waiting = waiting.filter_map(|one| Some((one.id, question(one)?.to_owned())));
            if let Some(next) = waiting.find(|one| !self.postponed.contains(one)) {
                self.ask_about(next.0, window, cx);
            }
        }
        cx.notify();
    }

    fn ask_about(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let transfers = self.connection.read(cx).transfers();
        let Some(one) = transfers.iter().find(|one| one.id == id) else {
            return;
        };
        let State::Asks { name, clashing } = &one.state else {
            return;
        };
        let question = (id, name.clone());
        let then = {
            let question = question.clone();
            move |this: &mut Self, answer: Option<(Clash, bool)>, cx: &mut Context<Self>| {
                this.asking = None;
                match (answer, this.connection.read(cx).queue()) {
                    (Some((clash, for_all)), Some(queue)) => {
                        queue.answer(question.0, clash, for_all);
                    }
                    _ => {
                        this.postponed.insert(question.clone());
                    }
                }
            }
        };
        let (name, clashing, direction) = (name.clone(), *clashing, one.direction);
        let view = cx.entity();
        let dialog = file_questions::clash(&name, clashing, direction, &view, then, window, cx);
        self.asking = Some(Asking {
            transfer: question.0,
            name: question.1,
            dialog,
        });
    }

    pub(crate) fn upload(
        &mut self,
        from: Vec<PathBuf>,
        folder: Option<RemotePath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = folder.or_else(|| self.path.clone());
        if let (Some(folder), Some(queue)) = (folder, self.connection.read(cx).queue()) {
            queue.upload(from, &folder, self.connection.read(cx).raised());
            // Its question may come into sight now.
            self.focus_handle(cx).focus(window, cx);
        }
    }

    pub(crate) fn choose_uploads(
        &mut self,
        are_folders: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Where the user was when they asked for it.
        let folder = self.path.clone();
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: !are_folders,
            directories: are_folders,
            multiple: true,
            prompt: Some("Upload".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.upload(paths, folder, window, cx);
                });
            }
        })
        .detach();
    }

    /// `asks` for another folder than last time.
    pub(crate) fn download(&mut self, asks: bool, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.picked_paths();
        if from.is_empty() {
            return;
        }
        // The rights of now count, not those when a folder was chosen at last.
        let raised = self.connection.read(cx).raised().cloned();
        let beside = self.beside(cx);
        let is_here = beside.is_some() && !asks;
        let known = beside.or_else(|| self.downloads.read(cx).0.clone());
        let known = known.filter(|_| !asks);
        cx.spawn_in(window, async move |this, cx| {
            // It may be on a disk that is gone, or slow.
            let looking = cx.background_executor().spawn(async move {
                let known = known.filter(|folder| folder.is_dir());
                known.map(|folder| (folder, false))
            });
            let folder = if let Some(known) = looking.await {
                Some(known)
            } else {
                let options = PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Download here".into()),
                };
                let chosen = cx.update(|_, cx| cx.prompt_for_paths(options)).ok();
                match chosen {
                    Some(chosen) => match chosen.await {
                        Ok(Ok(Some(paths))) => paths.into_iter().next().map(|path| (path, true)),
                        _ => None,
                    },
                    None => None,
                }
            };
            let Some((folder, is_new)) = folder else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if is_new && !asks && !is_here {
                    this.downloads.update(cx, |downloads, cx| {
                        downloads.0 = Some(folder.clone());
                        cx.notify();
                    });
                }
                if let Some(queue) = this.connection.read(cx).queue() {
                    queue.download(from, &folder, raised.as_ref());
                }
                this.focus_handle(cx).focus(window, cx);
            });
        })
        .detach();
    }

    /// The folder of this computer that is in sight beside this one.
    fn beside(&self, cx: &App) -> Option<PathBuf> {
        let beside = self.beside.as_ref()?.upgrade()?;
        beside.read(cx).path().map(ToOwned::to_owned)
    }

    pub(crate) fn render_buttons(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_ready = self.connection.read(cx).works() && self.path().is_some();
        let folder = self.beside(cx);
        let folder = folder.as_ref().or(self.downloads.read(cx).0.as_ref());
        let whereto = match folder {
            Some(folder) => format!("Download to {}", folder.display()),
            None => "Download what is picked. RMote asks once where to".to_owned(),
        };
        let shows_hidden = settings::get(cx).shows_hidden;
        let button = |id: &'static str, icon: IconName| controls::icon(id).icon(icon);
        h_flex()
            .flex_none()
            .child(
                button("make file", IconName::FilePlus)
                    .disabled(!is_ready)
                    .tooltip("New file")
                    .on_click(cx.listener(|this, _, window, cx| this.make_file(window, cx))),
            )
            .child(
                button("make folder", IconName::FolderPlus)
                    .disabled(!is_ready)
                    .tooltip("New folder")
                    .on_click(cx.listener(|this, _, window, cx| this.make_folder(window, cx))),
            )
            .child(
                button(
                    "hidden files",
                    if shows_hidden {
                        IconName::Eye
                    } else {
                        IconName::EyeOff
                    },
                )
                .tooltip(if shows_hidden {
                    "Hide files that begin with a dot"
                } else {
                    "Show files that begin with a dot"
                })
                .on_click(|_, _, cx| {
                    settings::change(cx, |choices| {
                        choices.shows_hidden = !choices.shows_hidden;
                    });
                }),
            )
            .child(
                answering(
                    "refresh files",
                    IconName::RefreshCw,
                    controls::icon("refresh files")
                        .disabled(!self.connection.read(cx).works())
                        .tooltip("Read the folder again (F5)"),
                )
                .busy(self.is_reading())
                .good(Some(!self.has_complaint()))
                .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
            )
            .child(
                button("upload", IconName::Upload)
                    .disabled(!is_ready)
                    .tooltip("Upload files into this folder")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.choose_uploads(false, window, cx)),
                    ),
            )
            .child(
                button("download", IconName::Download)
                    .disabled(!is_ready || self.picked().is_empty())
                    .tooltip(whereto)
                    .on_click(cx.listener(|this, _, window, cx| this.download(false, window, cx))),
            )
    }

    /// Over the whole panel, while files are dragged. The folders stay in sight below: a drop on one
    /// goes into it.
    pub(crate) fn render_drop_here(&self, cx: &App) -> Option<AnyElement> {
        // A drag that has ended tells nobody.
        let drop = self.drop.as_ref().filter(|_| cx.has_active_drag())?;
        let into = drop.folder.as_ref().or(self.path.as_ref())?.to_string();
        let colors = cx.theme();
        let color = colors.primary;
        let words = v_flex()
            .max_w_full()
            .px_4()
            .py_3()
            .gap_2()
            .items_center()
            .rounded(colors.radius)
            .bg(colors.popover)
            .child(popup::tile(IconName::Upload, color))
            .child(div().font_semibold().child("Drop to upload"))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(format!("into {into}")),
            );
        let place = v_flex()
            .id(SharedString::from(format!("drop into {into}")))
            .test_support()
            .size_full()
            .p_4()
            .items_center()
            .justify_center()
            .rounded(colors.radius)
            .border_2()
            .border_dashed()
            .border_color(if drop.is_over { color } else { colors.input })
            .when(drop.is_over, |place| place.bg(color.opacity(0.1)))
            .child(words);
        let cover = div()
            .id("drop here")
            .test_support()
            .absolute()
            .inset_0()
            .p_2()
            .bg(colors.background.opacity(0.8))
            .child(place);
        Some(cover.into_any_element())
    }

    pub(crate) fn render_transfers(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let transfers = self.connection.read(cx).transfers();
        if transfers.is_empty() {
            return None;
        }
        let colors = cx.theme();
        let has_ended = transfers.iter().any(|one| one.state.is_over());
        let rows = transfers.len().min(theme::TRANSFERS_MOST);
        #[allow(clippy::cast_precision_loss, reason = "there are only a few")]
        let height = theme::TRANSFER_HEIGHT * rows as f32;
        let list = uniform_list(
            "transfer rows",
            transfers.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                let transfers = this.connection.read(cx).transfers();
                let shown = range.filter_map(|ix| transfers.get(ix));
                shown
                    .map(|one| render(one, this.speeds.get(&one.id), cx))
                    .collect::<Vec<_>>()
            }),
        )
        .h(height);
        let section = v_flex()
            .id("transfers")
            .test_support()
            .relative()
            .child(effects::mark(Spot::Transfers))
            .flex_none()
            .border_t_1()
            .border_color(colors.border)
            .child(
                h_flex()
                    .h(theme::SIDEBAR_HEADER)
                    .pl_3()
                    .pr_2()
                    .child(div().flex_1().font_semibold().child("Transfers"))
                    .when(has_ended, |row| {
                        row.child(
                            Button::new("clear transfers")
                                .ghost()
                                .h(theme::SIDEBAR_FIELD)
                                .label("Clear")
                                .tooltip("Take those that have ended off the list")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(queue) = this.connection.read(cx).queue() {
                                        queue.clear_ended();
                                    }
                                })),
                        )
                    }),
            )
            .child(list);
        Some(section.into_any_element())
    }
}

/// What is on its way to this computer, below its files. It stays quiet: sparks fly only when a file
/// is there as a whole.
pub(crate) fn render_coming(transfers: &[Transfer], cx: &App) -> Option<AnyElement> {
    let coming = transfers.iter().filter(|one| {
        one.direction == Direction::Down && matches!(one.state, State::Runs { .. } | State::Waits)
    });
    let coming: Vec<_> = coming.collect();
    if coming.is_empty() {
        return None;
    }
    let colors = cx.theme();
    let note = |text: String| {
        div()
            .flex_none()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(text)
    };
    let rows = coming.iter().take(theme::COMING_MOST).map(|one| {
        let part = match one.state {
            State::Runs { done, total, .. } => percent(done, total),
            _ => 0,
        };
        #[allow(clippy::cast_precision_loss, reason = "not more than a hundred")]
        let width = relative(part as f32 / 100.);
        v_flex()
            .id(("coming", one.id))
            .test_support()
            .child(
                h_flex()
                    .h(theme::row_height())
                    .px_3()
                    .gap_2()
                    .child(
                        Icon::new(IconName::ArrowDown)
                            .flex_none()
                            .text_color(colors.primary),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(one.name.clone()))
                    .child(note(said(&one.state))),
            )
            .child(
                div()
                    .h(theme::MARK_WIDTH)
                    .w_full()
                    .bg(colors.border)
                    .child(div().h_full().w(width).bg(colors.primary)),
            )
    });
    let more = coming.len().saturating_sub(theme::COMING_MOST);
    let section = v_flex()
        .id("coming here")
        .test_support()
        .flex_none()
        .border_t_1()
        .border_color(colors.border)
        .children(rows.collect::<Vec<_>>())
        .children((more > 0).then(|| note(format!("{more} more")).px_3().py_1()));
    Some(section.into_any_element())
}

/// The name that is taken.
fn question(transfer: &Transfer) -> Option<&str> {
    match &transfer.state {
        State::Asks { name, .. } => Some(name),
        _ => None,
    }
}

pub(crate) fn percent(done: u64, total: u64) -> u64 {
    let part = u128::from(done) * 100;
    let percent = part.checked_div(u128::from(total)).unwrap_or(0);
    // A file may grow on the way.
    u64::try_from(percent).unwrap_or(100).min(100)
}

pub(crate) fn said(state: &State) -> String {
    match state {
        State::Waits => "Waiting".to_owned(),
        State::Runs { total: 0, .. } => "Starting".to_owned(),
        State::Runs {
            done,
            total,
            per_second,
        } => {
            let speed = format!("{}%, {}/s", percent(*done, *total), bytes(*per_second));
            match left(*done, *total, *per_second) {
                Some(left) => format!("{speed}, {left}"),
                None => speed,
            }
        }
        State::Asks { .. } => "Waiting for you".to_owned(),
        State::Done { skipped: 0 } => "Done".to_owned(),
        State::Done { skipped } => format!("Done, {skipped} skipped"),
        State::Failed(reason) => reason.clone(),
        State::Cancelled => "Cancelled".to_owned(),
    }
}

/// How long it still takes, if it goes on like that.
fn left(done: u64, total: u64, per_second: u64) -> Option<String> {
    let seconds = total.saturating_sub(done).checked_div(per_second)?;
    match seconds {
        0 => None,
        1..60 => Some(format!("{seconds} s left")),
        60..3600 => Some(format!("{} min left", seconds.div_ceil(60))),
        _ => Some(format!(
            "{} h {} min left",
            seconds / 3600,
            seconds / 60 % 60
        )),
    }
}

/// How the speed went, as small bars.
fn speeds(all: &[u64], color: Hsla) -> impl IntoElement + use<> {
    let most = all.iter().copied().max().unwrap_or(0).max(1);
    #[allow(clippy::cast_precision_loss, reason = "a few pixels")]
    let parts: Vec<f32> = all
        .iter()
        .map(|speed| (*speed as f32 / most as f32).max(0.08))
        .collect();
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let step = theme::MARK_WIDTH * 1.5;
            // The newest stands at the right end.
            for (ix, part) in (1_u16..).zip(parts.iter().rev()) {
                let height = bounds.size.height * *part;
                let at = point(
                    bounds.right() - step * f32::from(ix),
                    bounds.bottom() - height,
                );
                let bar = Bounds::new(at, size(theme::MARK_WIDTH, height));
                window.paint_quad(fill(bar, color.opacity(0.35 + 0.45 * part)));
            }
        },
    )
    .flex_none()
    .w(theme::SPEEDS_WIDTH)
    .h(theme::SMALL_ICON)
}

fn render(transfer: &Transfer, history: Option<&Vec<u64>>, cx: &Context<FilePanel>) -> AnyElement {
    let colors = cx.theme();
    let (id, state) = (transfer.id, &transfer.state);
    let is_done = matches!(state, State::Done { .. });
    let has_failed = matches!(state, State::Failed(_));
    let color: Hsla = match state {
        State::Done { .. } => colors.success,
        State::Failed(_) => colors.danger,
        State::Cancelled => colors.muted_foreground,
        _ => colors.primary,
    };
    let part = match state {
        State::Runs { done, total, .. } => percent(*done, *total),
        State::Done { .. } => 100,
        _ => 0,
    };
    #[allow(clippy::cast_precision_loss, reason = "not more than a hundred")]
    let part = part as f32 / 100.;
    let arrow = match transfer.direction {
        Direction::Up => IconName::ArrowUp,
        Direction::Down => IconName::ArrowDown,
    };
    let note = SharedString::from(said(state));
    let tooltip = format!("{}\n{note}", transfer.name);
    let button = |label: &'static str| {
        Button::new(label)
            .ghost()
            .flex_none()
            .h(theme::SEGMENT_HEIGHT)
            .px_2()
            .text_color(colors.link)
            .label(label)
    };
    let row = h_flex()
        .h(theme::row_height())
        .gap_2()
        .child(Icon::new(arrow).flex_none().text_color(color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(transfer.name.clone()),
        )
        .child(
            div()
                .min_w_0()
                .max_w(relative(0.6))
                .truncate()
                .text_size(theme::SMALL_TEXT)
                .text_color(if has_failed {
                    colors.danger
                } else {
                    colors.muted_foreground
                })
                .child(note),
        )
        .children(history.map(|history| speeds(history, color)))
        .when(matches!(state, State::Asks { .. }), |row| {
            row.child(
                button("Answer").on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_about(id, window, cx);
                })),
            )
        })
        .when(has_failed || *state == State::Cancelled, |row| {
            row.child(
                button("Try again").on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(queue) = this.connection.read(cx).queue() {
                        queue.again(id);
                    }
                })),
            )
        })
        .when(!state.is_over(), |row| {
            row.child(
                controls::icon("cancel")
                    .size(theme::SEGMENT_HEIGHT)
                    .icon(IconName::X)
                    .tooltip("Stop this one")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(queue) = this.connection.read(cx).queue() {
                            queue.cancel(id);
                        }
                    })),
            )
        });
    v_flex()
        .id(("transfer", id))
        .test_support()
        .h(theme::TRANSFER_HEIGHT)
        .w_full()
        .px_3()
        .tooltip(move |window, cx| controls::hint(tooltip.clone(), window, cx))
        .child(row)
        .child(
            div()
                .h(theme::MARK_WIDTH)
                .w_full()
                .when(!is_done, |bar| bar.bg(colors.border))
                .child(div().h_full().w(relative(part)).bg(color)),
        )
        .into_any_element()
}

/// After a key was pressed, GPUI holds that nothing is under the mouse until the mouse moves here.
/// Files that come from the Explorer do not count as that, and would fall through. So it hears of
/// a mouse as soon as they come.
pub(crate) fn wakes_for_drops() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, (), window, _| {
            window.on_mouse_event(|event: &MouseMoveEvent, phase, window, cx| {
                let is_asleep = window.last_input_was_keyboard() && cx.has_active_drag();
                if phase == DispatchPhase::Capture && is_asleep {
                    let event = PlatformInput::MouseMove(event.clone());
                    window.defer(cx, move |window, cx| {
                        window.dispatch_event(event, cx);
                    });
                }
            });
        },
    )
    .absolute()
}

/// How far all of them are together, from 0 to 1. `None` when nothing is on its way.
pub fn progress(transfers: &[Transfer]) -> Option<f32> {
    let runs = transfers.iter().filter_map(|one| match one.state {
        State::Runs { done, total, .. } => Some((done, total)),
        _ => None,
    });
    let (done, total) = runs.reduce(|(a, b), (c, d)| (a + c, b + d))?;
    #[allow(clippy::cast_precision_loss, reason = "not more than a hundred")]
    let part = percent(done, total) as f32 / 100.;
    Some(part)
}

/// How many are not over, on all these servers.
pub fn unfinished<'a>(
    connections: impl IntoIterator<Item = &'a Entity<Connection>>,
    cx: &App,
) -> usize {
    let connections = connections.into_iter();
    let count = connections.map(|connection| {
        let transfers = connection.read(cx).transfers().iter();
        transfers.filter(|one| !one.state.is_over()).count()
    });
    count.sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_far_it_is() {
        let runs = |done, total| State::Runs {
            done,
            total,
            per_second: 13_002_342,
        };
        assert_eq!(said(&runs(64, 100)), "64%, 12.4 MB/s");
        // The last byte is not there before it is there.
        assert_eq!(said(&runs(1999, 2000)), "99%, 12.4 MB/s");
        assert_eq!(said(&runs(5, 0)), "Starting");
        assert_eq!(percent(300, 200), 100);
        assert_eq!(left(0, 90, 1).unwrap(), "2 min left");
        assert_eq!(left(50, 90, 1).unwrap(), "40 s left");
        assert_eq!(left(0, 3900, 1).unwrap(), "1 h 5 min left");
        assert_eq!((left(0, 90, 0), left(90, 90, 5)), (None, None));
        assert_eq!(said(&State::Done { skipped: 2 }), "Done, 2 skipped");
    }
}
