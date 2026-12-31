//! The files of a server, beside its terminal. The tabs on one server share the panel.

mod changing;
mod edits;
mod frame;

use going::Goal;
mod going;
mod menu;
mod table;

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    time::Instant,
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, Context, DragMoveEvent, Entity,
    EventEmitter, ExternalPaths, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    Modifiers, MouseButton, ParentElement as _, Pixels, Point, Render, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, UniformListScrollHandle, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon,
        button::ButtonVariants as _,
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        scroll::Scrollbar,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use jiff::{Timestamp, tz::TimeZone};
use rmote_core::{Editing, FileError, Files, Item, Kind, RemotePath, Unraised, shown};

use self::{
    edits::Edited,
    table::{Room, Sort, arranged},
};

use crate::{
    actions::{
        FILE_PATH, FILES, FileAll, FileDelete, FileDown, FileEnter, FileFirst, FileLast,
        FilePageDown, FilePageUp, FileParent, FilePickDown, FilePickUp, FileRefresh, FileRename,
        FileUp, FilesLeave,
    },
    connection::{Connection, RightsChanged, StatusChanged},
    controls,
    effects::{self, Spot},
    file_kind::{self, FileKind},
    file_questions, loading,
    local_files::{Carried, Fetched, LocalFiles, load},
    motion::Entrance,
    news::{self, News},
    opener::How,
    picking::Picking,
    settings::{self, Held},
    terminal_view::{OpenPath, Reveal},
    theme,
    transfer_list::{Asking, Downloads, Moved, wakes_for_drops},
    workspace::now,
};

/// Files that are dragged, and not dropped yet.
pub(crate) struct Drop {
    pub is_over: bool,
    /// The one below the mouse.
    pub folder: Option<RemotePath>,
}

pub struct FilePanel {
    pub(crate) drop: Option<Drop>,
    pub(crate) connection: Entity<Connection>,
    pub(crate) downloads: Entity<Downloads>,
    /// Uploads into this folder that it shows already.
    pub(crate) arrived: HashSet<u64>,
    pub(crate) news: News,
    pub(crate) asking: Option<Asking>,
    /// The user closed these questions without an answer.
    pub(crate) postponed: HashSet<(u64, String)>,
    /// The files of this computer beside it, where downloads go then.
    pub(crate) beside: Option<WeakEntity<LocalFiles>>,
    field: Entity<InputState>,
    focus: FocusHandle,
    /// `None` until the first folder was read, or after the server has let go of it.
    files: Option<Files>,
    pub(crate) path: Option<RemotePath>,
    /// Where it is on the way to.
    heading: Option<RemotePath>,
    /// Everything in the folder, as it came.
    all: Vec<Item>,
    /// What is in sight, in the order of the user.
    items: Vec<Item>,
    sort: Sort,
    shows_hidden: bool,
    room: Room,
    /// Free and all bytes of the disk there.
    disk: Option<(u64, u64)>,
    edits: Vec<Edited>,
    /// The copies of files that are only looked at.
    viewed: Vec<Editing>,
    next_edit: u64,
    picking: Picking,
    /// Why nothing came of the last wish.
    complaint: Option<SharedString>,
    /// What the server is changing, the newest at the end. Each has a number.
    doing: Vec<(u64, SharedString)>,
    next_work: u64,
    /// The server knows nothing of files.
    is_unsupported: bool,
    /// The user may not see the folder of root that was in sight.
    is_lowered: bool,
    /// Nobody needs the files of a panel that is out of sight.
    is_shown: bool,
    /// Which round of the connection the files are from.
    round: usize,
    /// A newer one takes its place, so that an old answer never comes.
    reading: Option<Task<()>>,
    began: Instant,
    entrance: Entrance<Option<RemotePath>>,
    /// How fast every transfer was, the newest at the end.
    pub(crate) speeds: HashMap<u64, Vec<u64>>,
    /// Something has changed since it began.
    is_stale: bool,
    /// What happens to the file that is picked on arrival.
    then: Option<Reveal>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

/// The keys go back to the terminal.
pub struct Leave;

impl EventEmitter<Leave> for FilePanel {}

/// Somebody wants a terminal in this folder.
pub struct OpenShell(pub RemotePath);

impl EventEmitter<OpenShell> for FilePanel {}

/// About the rights of root.
pub enum RootWish {
    Raise,
    /// Nobody shall ask for this server any more.
    Never,
}

impl EventEmitter<RootWish> for FilePanel {}

impl FilePanel {
    pub fn new(
        connection: Entity<Connection>,
        downloads: Entity<Downloads>,
        is_shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            // It is drawn anew only when it is told so.
            cx.observe(&connection, |_, _, cx| cx.notify()),
            cx.observe(&downloads, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &connection,
                window,
                |this, _, _: &StatusChanged, window, cx| {
                    this.follow(window, cx);
                    // With another session the old ones are gone.
                    this.follow_transfers(window, cx);
                },
            ),
            cx.subscribe_in(
                &connection,
                window,
                |this, connection, _: &RightsChanged, window, cx| {
                    let why = connection.update(cx, |it, _| it.take_refusal());
                    this.files = None;
                    this.is_lowered = !connection.read(cx).is_raised();
                    this.refresh(window, cx);
                    this.complaint = why.map(|why| {
                        format!("These are your own files again, not those of root. {why}.").into()
                    });
                },
            ),
            cx.subscribe_in(&connection, window, |this, _, _: &Moved, window, cx| {
                this.follow_transfers(window, cx);
            }),
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.go_as_typed(window, cx);
                }
            }),
            cx.observe_global_in::<Held>(window, |this, window, cx| {
                let shows_hidden = settings::get(cx).shows_hidden;
                if this.shows_hidden != shows_hidden {
                    this.shows_hidden = shows_hidden;
                    this.arrange(window, cx);
                }
            }),
        ];
        let mut this = Self {
            connection,
            downloads,
            arrived: HashSet::new(),
            news: News::default(),
            drop: None,
            asking: None,
            postponed: HashSet::new(),
            beside: None,
            field,
            focus: cx.focus_handle(),
            files: None,
            path: None,
            heading: None,
            all: Vec::new(),
            items: Vec::new(),
            sort: Sort::default(),
            shows_hidden: settings::get(cx).shows_hidden,
            room: Room::default(),
            disk: None,
            edits: Vec::new(),
            viewed: Vec::new(),
            next_edit: 0,
            picking: Picking::default(),
            complaint: None,
            doing: Vec::new(),
            next_work: 0,
            is_unsupported: false,
            is_lowered: false,
            is_shown,
            round: 0,
            reading: None,
            began: Instant::now(),
            entrance: Entrance::default(),
            speeds: HashMap::new(),
            is_stale: false,
            then: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.follow(window, cx);
        this
    }

    pub fn show(&mut self, is_shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.is_shown = is_shown;
        self.follow(window, cx);
    }

    /// The folder in sight.
    pub fn path(&self) -> Option<&RemotePath> {
        self.path.as_ref()
    }

    pub fn picked(&self) -> Vec<&Item> {
        let picked = self.picking.rows.iter();
        picked.filter_map(|ix| self.items.get(*ix)).collect()
    }

    /// Where the row with this name is in the window.
    pub(crate) fn place_of(&self, name: &str) -> Option<Point<Pixels>> {
        let mut items = self.items.iter();
        news::place(
            &self.scroll,
            items.position(|item| shown(&item.name) == name),
        )
    }

    /// How these files became those of root.
    pub(crate) fn raised(&self) -> Option<&rmote_core::Raised> {
        self.files.as_ref().and_then(Files::raised)
    }

    pub(crate) fn files(&self) -> Option<Files> {
        self.files.clone()
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    pub(crate) fn has_complaint(&self) -> bool {
        self.complaint.is_some()
    }

    /// Something can be done with them now.
    pub(crate) fn is_ready(&self, cx: &App) -> bool {
        self.files.is_some() && self.works(cx)
    }

    /// Whether nobody on the way can read what is moved. `None` while nobody knows.
    pub fn is_secret(&self) -> Option<bool> {
        self.files.as_ref().map(Files::is_secret)
    }

    fn works(&self, cx: &App) -> bool {
        self.connection.read(cx).works()
    }

    fn pick(&mut self, ix: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.picking
            .pick(ix, modifiers.shift, modifiers.secondary(cx));
        cx.notify();
    }

    fn walk(&mut self, by: isize, is_range: bool, cx: &mut Context<Self>) {
        let (count, has_above) = (self.items.len(), self.above().is_some());
        if let Some(to) = self.picking.walk(by, is_range, count, has_above) {
            self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// On the row that leads up, if there is one.
    fn stand_above(&mut self, cx: &mut Context<Self>) {
        if self.above().is_some() {
            self.picking.stand_above();
            cx.notify();
        }
    }

    fn above(&self) -> Option<RemotePath> {
        self.path.as_ref()?.parent()
    }

    fn render_above(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let above = self.above()?;
        let is_lit = self.picking.is_above();
        let row = controls::way_up("one up", is_lit, cx)
            .test_support()
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    this.go_up(window, cx);
                } else {
                    this.stand_above(cx);
                }
            }));
        Some(self.takes_drops(row, Some(above), cx))
    }

    pub(crate) fn picked_paths(&self) -> Vec<RemotePath> {
        let Some(path) = &self.path else {
            return Vec::new();
        };
        let picked = self.picked().into_iter();
        picked.map(|item| path.join(&item.name)).collect()
    }

    fn copy_path(&self, cx: &mut Context<Self>) {
        let paths = self.picked_paths();
        let paths = if paths.is_empty() {
            self.path.iter().cloned().collect()
        } else {
            paths
        };
        let lines: Vec<_> = paths.iter().map(ToString::to_string).collect();
        cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
    }

    /// Enter, or the first entry of the menu.
    fn enter_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Not always where the cursor is.
        if let Some(ix) = self.picking.single() {
            self.enter(ix, window, cx);
        }
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.write_path(window, cx);
        self.complaint = None;
        cx.emit(Leave);
        cx.notify();
    }

    fn render_row(&self, ix: usize, zone: &TimeZone, cx: &Context<Self>) -> AnyElement {
        let Some(item) = self.items.get(ix) else {
            return div().into_any_element();
        };
        let colors = cx.theme();
        let name = SharedString::from(shown(&item.name));
        let modified = item.modified.map(u64::from);
        let said = match modified.map(|at| minute_in(at, zone)) {
            Some(minute) => format!("{name}\n{minute}"),
            None => name.to_string(),
        };
        let row = h_flex()
            .id(SharedString::from(format!("file {name}")))
            .test_support()
            .h(theme::row_height())
            .w_full()
            .px_3()
            .gap_2()
            .bg(colors.primary.opacity(self.news.light(&name) * theme::NEWS))
            .when(self.picking.has(ix), |row| row.bg(colors.list_active))
            .hover(|row| row.bg(colors.list_hover))
            .tooltip(move |window, cx| controls::hint(said.clone(), window, cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    if !this.picking.has(ix) {
                        this.pick(ix, Modifiers::default(), cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let modifiers = event.modifiers();
                if event.click_count() == 2 && !modifiers.modified() {
                    this.enter(ix, window, cx);
                } else {
                    this.pick(ix, modifiers, cx);
                }
            }))
            .children(self.render_cells(item, zone, cx));
        let row = match self.path.as_ref().filter(|_| item.opens()) {
            Some(path) => {
                let folder = path.join(&item.name);
                self.takes_drops(row, Some(folder), cx)
            }
            None => row,
        };
        let row = match &self.path {
            Some(path) => {
                let from = if self.picking.has(ix) {
                    self.picked_paths()
                } else {
                    vec![path.join(&item.name)]
                };
                row.on_drag(Fetched(from), |from, _, _, cx| {
                    let count = from.0.len();
                    cx.new(|_| load(count))
                })
            }
            None => row,
        };
        // Two names may look the same, so the place tells them apart.
        div().id(("place", ix)).child(row).into_any_element()
    }

    /// Files from the Explorer go into `folder`, or into the one in sight. Those of the server
    /// itself only move into another folder.
    fn takes_drops<E>(&self, element: E, folder: Option<RemotePath>, cx: &Context<Self>) -> E
    where
        E: gpui_kit::InteractiveElement,
    {
        if !self.works(cx) || self.path.is_none() {
            return element;
        }
        let into = folder.clone();
        let (files, carried) = (folder.clone(), folder.clone());
        let element = match folder.clone() {
            Some(folder) => element
                .drag_over::<Fetched>(|style, _, _, cx| style.bg(cx.theme().list_active))
                .on_drop(cx.listener(move |this, from: &Fetched, window, cx| {
                    cx.stop_propagation();
                    this.move_into(&folder, from, window, cx);
                })),
            None => element,
        };
        element
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    this.dragged(event, files.as_ref(), cx);
                }),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Carried>, _, cx| {
                    this.dragged(event, carried.as_ref(), cx);
                }),
            )
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().list_active))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                this.upload(paths.paths().to_vec(), folder.clone(), window, cx);
            }))
            .drag_over::<Carried>(|style, _, _, cx| style.bg(cx.theme().list_active))
            .on_drop(cx.listener(move |this, carried: &Carried, window, cx| {
                cx.stop_propagation();
                this.upload(carried.0.clone(), into.clone(), window, cx);
            }))
    }

    /// The whole panel hears of it first, and then the folders in it.
    fn dragged<T>(
        &mut self,
        event: &DragMoveEvent<T>,
        folder: Option<&RemotePath>,
        cx: &mut Context<Self>,
    ) {
        let is_over = event.bounds.contains(&event.event.position);
        if folder.is_none() || is_over {
            self.drop = Some(Drop {
                is_over,
                folder: folder.cloned(),
            });
            cx.notify();
        }
    }
}

/// In the unit that keeps the number short.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if count < 1024 {
        return format!("{count} B");
    }
    #[allow(clippy::cast_precision_loss, reason = "a few digits are shown")]
    let mut count = count as f64 / 1024.;
    let mut unit = 0;
    // 1023.95 would round to 1024.0.
    while count >= 1023.95 && unit + 1 < UNITS.len() {
        count /= 1024.;
        unit += 1;
    }
    let digits = usize::from(count < 99.95);
    format!("{count:.digits$} {}", UNITS[unit])
}

fn local(at: u64, zone: &TimeZone) -> Option<jiff::ZonedDateTime> {
    let time = Timestamp::from_second(i64::try_from(at).ok()?).ok()?;
    Some(time.to_zoned_datetime(zone.clone()))
}

/// The day, in as few letters as possible.
pub fn day_of(at: u64) -> String {
    day(at, now(), &TimeZone::system())
}

fn day(at: u64, now: u64, zone: &TimeZone) -> String {
    let (Some(then), Some(now)) = (local(at, zone), local(now, zone)) else {
        return String::new();
    };
    if then.date() == now.date() {
        "Today".to_owned()
    } else if then.year() == now.year() {
        then.strftime("%b %-d").to_string()
    } else {
        then.strftime("%b %Y").to_string()
    }
}

/// The day and the time, by the clock of the user.
pub fn minute(at: u64) -> String {
    minute_in(at, &TimeZone::system())
}

fn minute_in(at: u64, zone: &TimeZone) -> String {
    let time = local(at, zone);
    time.map_or_else(String::new, |time| {
        time.strftime("%b %-d, %Y %H:%M").to_string()
    })
}

impl Focusable for FilePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FilePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        effects::forget_place(Spot::Transfers);
        self.entrance.update(self.path.clone(), window, cx);
        self.news.update(window);
        let is_waiting = self.reading.is_some() && self.items.is_empty();
        let loading = is_waiting.then(|| loading::rows(self.began, window, cx));
        let colors = cx.theme();
        let rows = uniform_list(
            "files list",
            self.items.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                let zone = TimeZone::system();
                let first = range.start;
                let rows = range.map(|ix| {
                    let part = this.entrance.part(ix - first);
                    let row = div().opacity(part).child(this.render_row(ix, &zone, cx));
                    row.into_any_element()
                });
                rows.collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let complaint = self.complaint.clone().filter(|_| !self.is_unsupported);
        let view = cx.entity();
        let list = self
            .listen(div(), cx)
            .id("file list")
            .test_support()
            .key_context(FILES)
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .py_1()
            .when(!self.works(cx), |list| list.opacity(theme::FAINT))
            .on_action(cx.listener(|this, _: &FileUp, _, cx| this.walk(-1, false, cx)))
            .on_action(cx.listener(|this, _: &FileDown, _, cx| this.walk(1, false, cx)))
            .on_action(cx.listener(|this, _: &FilePickUp, _, cx| this.walk(-1, true, cx)))
            .on_action(cx.listener(|this, _: &FilePickDown, _, cx| this.walk(1, true, cx)))
            .on_action(cx.listener(|this, _: &FilePageUp, _, cx| {
                this.walk(-theme::FILES_PAGE, false, cx);
            }))
            .on_action(cx.listener(|this, _: &FilePageDown, _, cx| {
                this.walk(theme::FILES_PAGE, false, cx);
            }))
            .on_action(cx.listener(|this, _: &FileFirst, _, cx| {
                this.walk(isize::MIN, false, cx);
            }))
            .on_action(cx.listener(|this, _: &FileLast, _, cx| {
                this.walk(isize::MAX, false, cx);
            }))
            .on_action(cx.listener(|this, _: &FileAll, _, cx| {
                this.picking.pick_all(this.items.len());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FileEnter, window, cx| {
                if this.picking.is_above() {
                    this.go_up(window, cx);
                } else {
                    this.enter_picked(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FileParent, window, cx| this.go_up(window, cx)))
            .on_action(cx.listener(|this, _: &FileRename, window, cx| this.rename(window, cx)))
            .on_action(cx.listener(|this, _: &FileDelete, window, cx| {
                this.ask_to_delete(window, cx);
            }))
            .child(self.measure(cx))
            .children(self.render_above(cx))
            .children(self.render_note(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .children(loading)
                    .child(rows)
                    .child(Scrollbar::vertical(&self.scroll)),
            )
            .context_menu(move |menu, window, cx| {
                let this = view.read(cx);
                // It is long, and what ends it matters most.
                let menu = menu.max_h(window.viewport_size().height - theme::MENU_MARGIN);
                if this.files.is_some() && this.works(cx) {
                    this.menu(menu, &view, cx)
                } else {
                    menu
                }
            });
        let panel = v_flex().id("files").test_support().relative().size_full();
        self.takes_drops(panel, None, cx)
            .on_action(cx.listener(|this, _: &FilesLeave, window, cx| this.leave(window, cx)))
            .on_action(cx.listener(|this, _: &FileRefresh, window, cx| this.refresh(window, cx)))
            .child(wakes_for_drops())
            .child(self.render_path(cx))
            .children(self.render_root_offer(cx))
            .children(complaint.map(|complaint| {
                div()
                    .id("files complaint")
                    .test_support()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(colors.border)
                    .text_color(colors.danger)
                    .child(complaint)
            }))
            .children(self.doing.last().cloned().map(|(_, doing)| {
                div()
                    .id("changing files")
                    .test_support()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(colors.border)
                    .text_color(colors.muted_foreground)
                    .child(doing)
            }))
            .when(!self.items.is_empty(), |panel| {
                panel.child(self.render_heads(cx))
            })
            .child(list)
            .children(self.render_picked(cx))
            .children(self.render_foot(cx))
            .children(self.render_edits(cx))
            .children(self.render_transfers(cx))
            .children(self.render_drop_here(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_stay_short() {
        let said = [0, 1023, 1024, 1536, 102_400, 1_048_575, 5 << 30].map(bytes);
        let wanted = [
            "0 B", "1023 B", "1.0 KB", "1.5 KB", "100 KB", "1.0 MB", "5.0 GB",
        ];
        assert_eq!(said, wanted);
    }

    #[test]
    fn a_day_is_told_by_the_clock_of_the_user() {
        let zone = TimeZone::fixed(jiff::tz::offset(5));
        // Dec 28 2026, 22:00 in London is the next day here.
        let now = 1_798_495_200;
        assert_eq!(day(now - 3600, now, &zone), "Today");
        assert_eq!(day(now - 4 * 3600, now, &zone), "Dec 28");
        assert_eq!(day(now - 400 * 86_400, now, &zone), "Nov 2025");
        assert_eq!(minute_in(now, &zone), "Dec 29, 2026 03:00");
    }
}
