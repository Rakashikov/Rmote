//! Files of the server that are open in programs of this computer. What is saved there goes back.

use std::time::Duration;

use rmote_core::Saved;

use super::*;
use crate::opener;

/// How often it looks whether something was saved.
const LOOK: Duration = Duration::from_millis(700);
/// Larger ones are downloaded, and not opened by a click.
const OPENED_MOST: u64 = 100 * 1024 * 1024;

pub(super) struct Edited {
    id: u64,
    name: SharedString,
    path: RemotePath,
    state: State,
    /// The user wants theirs, whatever is on the server.
    is_forced: bool,
    /// Holds the copy, and ends with this.
    _watching: Task<()>,
}

enum State {
    Open,
    Sending,
    /// At this time.
    Sent(u64),
    /// Somebody else has written, too.
    Differs,
    /// Tries again.
    Failed(SharedString),
}

impl FilePanel {
    /// How many files are open in programs here.
    pub fn edited(&self) -> usize {
        self.edits.len()
    }

    pub(super) fn open_picked(&mut self, how: How, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(files), [item]) = (self.files.clone(), &self.picked()[..]) else {
            return;
        };
        if item.opens() {
            return;
        }
        if item.size > OPENED_MOST {
            let size = bytes(item.size);
            self.complaint = Some(format!("It has {size}. Download it to open it.").into());
            cx.notify();
            return;
        }
        let name = SharedString::from(shown(&item.name));
        let Some(path) = self.picked_paths().pop() else {
            return;
        };
        let is_open = self.edits.iter().any(|one| one.path == path);
        if is_open && how != How::View {
            self.complaint = Some(format!("{name} is open already.").into());
            cx.notify();
            return;
        }
        self.complaint = None;
        self.doing = Some("Opening…".into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let begun = Editing::begin(&files, &path).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.doing = None;
                match begun {
                    Ok(editing) => this.hand_over(editing, name, how, window, cx),
                    Err(error) => this.complain(&error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn hand_over(
        &mut self,
        editing: Editing,
        name: SharedString,
        how: How,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = editing.file().to_owned();
        if how == How::View {
            // It says so in the program: what is changed there would be lost.
            let _ = editing.protect();
        }
        if let Err(error) = opener::open(how, &file, cx) {
            self.complaint = Some(format!("Windows cannot open it: {error}.").into());
            return;
        }
        if how == How::View {
            self.viewed.push(editing);
            return;
        }
        self.next_edit += 1;
        let id = self.next_edit;
        let path = editing.remote().clone();
        let watching = cx.spawn_in(window, async move |this, cx| {
            watch(id, editing, this, cx).await;
        });
        self.edits.push(Edited {
            id,
            name,
            path,
            state: State::Open,
            is_forced: false,
            _watching: watching,
        });
    }

    fn edit(&mut self, id: u64) -> Option<&mut Edited> {
        self.edits.iter_mut().find(|one| one.id == id)
    }

    fn stop_edit(&mut self, id: u64, cx: &mut Context<Self>) {
        self.edits.retain(|one| one.id != id);
        cx.notify();
    }

    pub(super) fn render_edits(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.edits.is_empty() {
            return None;
        }
        let colors = cx.theme();
        let rows = self.edits.iter().map(|one| {
            let id = one.id;
            let (said, color) = match &one.state {
                State::Open => ("Open here. Save it, and it goes back".into(), None),
                State::Sending => ("Sending…".into(), Some(colors.link)),
                State::Sent(at) => (
                    SharedString::from(format!("Saved on the server, {}", minute(*at))),
                    Some(colors.success),
                ),
                State::Differs => (
                    "Somebody has changed it on the server, too".into(),
                    Some(colors.warning),
                ),
                State::Failed(why) => (why.clone(), Some(colors.danger)),
            };
            let differs = matches!(one.state, State::Differs);
            h_flex()
                .h(theme::TRANSFER_HEIGHT)
                .px_3()
                .gap_2()
                .child(
                    Icon::new(IconName::Pencil)
                        .flex_none()
                        .text_color(colors.link),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(one.name.clone()))
                        .child(
                            div()
                                .truncate()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(color.unwrap_or(colors.muted_foreground))
                                .child(said),
                        ),
                )
                .when(differs, |row| {
                    row.child(
                        controls::tool("send mine")
                            .h(theme::SEGMENT_HEIGHT)
                            .text_color(colors.link)
                            .label("Put mine there")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(one) = this.edit(id) {
                                    one.is_forced = true;
                                    one.state = State::Sending;
                                }
                                cx.notify();
                            })),
                    )
                })
                .child(
                    controls::icon("stop editing")
                        .size(theme::SEGMENT_HEIGHT)
                        .icon(IconName::X)
                        .tooltip("Forget it: what you save from now on stays here")
                        .on_click(cx.listener(move |this, _, _, cx| this.stop_edit(id, cx))),
                )
        });
        let section = v_flex()
            .id("edited files")
            .test_support()
            .flex_none()
            .border_t_1()
            .border_color(colors.border)
            .children(rows.collect::<Vec<_>>());
        Some(section.into_any_element())
    }
}

async fn watch(
    id: u64,
    mut editing: Editing,
    panel: WeakEntity<FilePanel>,
    cx: &mut gpui_kit::AsyncWindowContext,
) {
    loop {
        cx.background_executor().timer(LOOK).await;
        if !editing.is_changed().await {
            continue;
        }
        let begun = panel.update(cx, |panel, cx| {
            let files = panel.files.clone().filter(|_| panel.works(cx));
            let one = panel.edit(id)?;
            // The user has not decided yet.
            if matches!(one.state, State::Differs) {
                return None;
            }
            // Without a connection it waits for the next one.
            let files = files?;
            one.state = State::Sending;
            cx.notify();
            Some((files, std::mem::take(&mut one.is_forced)))
        });
        let (files, is_forced) = match begun {
            Ok(Some(begun)) => begun,
            Ok(None) => continue,
            Err(_) => return,
        };
        let sent = editing.send(&files, is_forced).await;
        let told = panel.update_in(cx, |panel, window, cx| {
            let state = match sent {
                Ok(Saved::Same) => State::Open,
                Ok(Saved::Sent) => State::Sent(now()),
                Ok(Saved::ChangedThere) => State::Differs,
                Err(error) => {
                    if is_forced && let Some(one) = panel.edit(id) {
                        one.is_forced = true;
                    }
                    State::Failed(format!("Not sent yet: {error}").into())
                }
            };
            let is_sent = matches!(state, State::Sent(_));
            if let Some(one) = panel.edit(id) {
                one.state = state;
            }
            if is_sent {
                panel.look_again(window, cx);
            }
            cx.notify();
        });
        if told.is_err() {
            return;
        }
    }
}
