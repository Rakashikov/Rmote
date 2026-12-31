//! The files of this computer, beside those of a server.

use std::{
    collections::{BTreeSet, HashSet},
    fs, io,
    ops::Range,
    os::windows::fs::MetadataExt as _,
    path::{Path, PathBuf},
    time::{Instant, UNIX_EPOCH},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, Modifiers, ParentElement as _, Pixels, Point, Render,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::Scrollbar,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rmote_core::{Direction, RemotePath, State};

use crate::{
    actions::{
        FILE_PATH, FILES, FileAll, FileDown, FileEnter, FileFirst, FileLast, FilePageDown,
        FilePageUp, FileParent, FilePickDown, FilePickUp, FileRefresh, FileUp,
    },
    answer::answering,
    controls,
    file_kind::{self, FileKind},
    file_panel::{FilePanel, bytes, day_of},
    loading,
    motion::Entrance,
    news::{self, News},
    theme,
    transfer_list::{self, Moved},
};

/// Files of this computer on their way to a server, under the mouse.
#[derive(Clone)]
pub struct Carried(pub Vec<PathBuf>);

/// Files of a server on their way here.
#[derive(Clone)]
pub struct Fetched(pub Vec<RemotePath>);

/// What hangs on the mouse.
pub struct Load(pub SharedString);

impl Render for Load {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        div()
            .px_3()
            .py_1()
            .rounded(colors.radius)
            .bg(colors.popover)
            .text_color(colors.popover_foreground)
            .border_1()
            .border_color(colors.border)
            .text_sm()
            .child(self.0.clone())
    }
}

/// How many there are, in words.
pub fn load(count: usize) -> Load {
    Load(match count {
        1 => "1 item".into(),
        count => format!("{count} items").into(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    name: String,
    path: PathBuf,
    is_folder: bool,
    size: u64,
    modified: Option<u64>,
}

pub struct LocalFiles {
    server: Entity<FilePanel>,
    field: Entity<InputState>,
    focus: FocusHandle,
    /// `None` for the list of the disks.
    path: Option<PathBuf>,
    items: Vec<Item>,
    picked: BTreeSet<usize>,
    cursor: usize,
    anchor: usize,
    /// The row that leads up is chosen, and no file.
    is_above: bool,
    complaint: Option<SharedString>,
    reading: Option<Task<()>>,
    began: Instant,
    entrance: Entrance<Option<PathBuf>>,
    is_stale: bool,
    /// Downloads that the list shows already.
    arrived: HashSet<u64>,
    news: News,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl LocalFiles {
    /// Begins in `folder`, if it is there.
    pub fn new(
        folder: Option<PathBuf>,
        server: Entity<FilePanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("This computer"));
        let connection = server.read(cx).connection.clone();
        let subscriptions = vec![
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let typed = this
                        .field
                        .read(cx)
                        .value()
                        .trim()
                        .trim_matches('"')
                        .to_owned();
                    let folder = (!typed.is_empty()).then(|| PathBuf::from(typed));
                    this.go(folder, None, window, cx);
                    this.focus.focus(window, cx);
                }
            }),
            cx.subscribe_in(
                &connection,
                window,
                |this, connection, _: &Moved, window, cx| {
                    let transfers = connection.read(cx).transfers().iter();
                    let arrived = transfers.filter(|one| {
                        matches!(one.state, State::Done { .. }) && one.direction == Direction::Down
                    });
                    let arrived: Vec<_> = arrived.collect();
                    let new = arrived.iter().filter(|one| !this.arrived.contains(&one.id));
                    let new: HashSet<String> = new.map(|one| one.name.clone()).collect();
                    this.arrived = arrived.iter().map(|one| one.id).collect();
                    if !new.is_empty() {
                        this.news.tell(new, cx);
                        this.look_again(window, cx);
                    }
                    // What comes in is seen here as well.
                    cx.notify();
                },
            ),
        ];
        let mut this = Self {
            server,
            field,
            focus: cx.focus_handle(),
            path: None,
            items: Vec::new(),
            picked: BTreeSet::new(),
            cursor: 0,
            anchor: 0,
            is_above: false,
            complaint: None,
            reading: None,
            began: Instant::now(),
            entrance: Entrance::default(),
            is_stale: false,
            arrived: HashSet::new(),
            news: News::default(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.go(folder.or_else(std::env::home_dir), None, window, cx);
        this
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Where the row with this name is in the window.
    pub(crate) fn place_of(&self, name: &str) -> Option<Point<Pixels>> {
        let mut items = self.items.iter();
        news::place(&self.scroll, items.position(|item| item.name == name))
    }

    pub fn picked(&self) -> Vec<PathBuf> {
        let picked = self.picked.iter().filter_map(|ix| self.items.get(*ix));
        picked.map(|item| item.path.clone()).collect()
    }

    /// The disk may be slow, or asleep: a newer wish does not wait for an older one.
    fn go(
        &mut self,
        folder: Option<PathBuf>,
        pick: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.complaint = None;
        self.is_stale = false;
        self.began = Instant::now();
        let wanted = folder.clone();
        let looking = cx
            .background_executor()
            .spawn(async move { look(wanted.as_deref()) });
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.reading = None;
                match found {
                    Ok(items) => this.arrive(folder, items, pick, window, cx),
                    Err(error) => {
                        let place = folder.unwrap_or_default();
                        let text = format!("{} cannot be read: {error}", place.display());
                        this.complaint = Some(text.into());
                    }
                }
                if this.is_stale {
                    this.look_again(window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn look_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading.is_some() {
            self.is_stale = true;
        } else {
            // The user has not asked, so what they were told stays.
            let complaint = self.complaint.take();
            self.go(self.path.clone(), None, window, cx);
            self.complaint = complaint;
        }
    }

    fn arrive(
        &mut self,
        folder: Option<PathBuf>,
        items: Vec<Item>,
        pick: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_same = self.path == folder;
        let names: HashSet<PathBuf> = match pick {
            Some(path) => [path].into(),
            None if is_same => self.picked().into_iter().collect(),
            None => HashSet::new(),
        };
        let places = items.iter().enumerate();
        self.picked = places
            .filter(|(_, item)| names.contains(&item.path))
            .map(|(ix, _)| ix)
            .collect();
        self.cursor = self.picked.first().copied().unwrap_or_default();
        self.anchor = self.cursor;
        self.is_above &= is_same && self.picked.is_empty();
        self.items = items;
        self.path = folder;
        if !is_same {
            self.scroll
                .scroll_to_item(self.cursor, ScrollStrategy::Center);
            let text = self.path.as_ref().map(|path| path.display().to_string());
            self.field.update(cx, |field, cx| {
                field.set_value(text.unwrap_or_default(), window, cx);
            });
        }
    }

    fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.path.clone() {
            // Above a disk there are the others.
            let parent = path.parent().map(Path::to_owned);
            self.go(parent, Some(path), window, cx);
        }
        self.focus.focus(window, cx);
    }

    fn enter(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.items.get(ix).filter(|item| item.is_folder) {
            self.go(Some(item.path.clone()), None, window, cx);
        }
    }

    fn pick(&mut self, ix: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.is_above = false;
        self.cursor = ix;
        if modifiers.shift {
            self.picked = (self.anchor.min(ix)..=self.anchor.max(ix)).collect();
        } else {
            if !modifiers.secondary(cx) {
                self.picked.clear();
            }
            if !self.picked.remove(&ix) {
                self.picked.insert(ix);
            }
            self.anchor = ix;
        }
        cx.notify();
    }

    fn walk(&mut self, by: isize, is_range: bool, cx: &mut Context<Self>) {
        let is_first = self.cursor == 0 && self.picked.contains(&0);
        if by == -1 && !is_range && (is_first || self.items.is_empty()) {
            self.stand_above(cx);
            return;
        }
        let Some(last) = self.items.len().checked_sub(1) else {
            return;
        };
        let to = if self.picked.is_empty() && matches!(by, 1 | -1) {
            self.cursor
        } else {
            self.cursor.saturating_add_signed(by)
        };
        let to = to.min(last);
        let held = Modifiers {
            shift: is_range,
            ..Modifiers::default()
        };
        self.picked.clear();
        self.pick(to, held, cx);
        self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
    }

    /// On the row that leads up, if there is one.
    fn stand_above(&mut self, cx: &mut Context<Self>) {
        if self.path.is_some() {
            self.picked.clear();
            self.cursor = 0;
            self.anchor = 0;
            self.is_above = true;
            cx.notify();
        }
    }

    /// Above a disk there are the others, and no file can go there.
    fn render_above(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let above = self.path.as_ref()?.parent().map(Path::to_owned);
        let is_lit = self.is_above && self.picked.is_empty();
        let row = controls::way_up("one up here", is_lit, cx)
            .test_support()
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    this.go_up(window, cx);
                } else {
                    this.stand_above(cx);
                }
            }));
        Some(match above {
            Some(above) => Self::takes_drops(row, above, cx),
            None => row,
        })
    }

    /// Files of both sides go into `folder`.
    fn takes_drops<E>(row: E, folder: PathBuf, cx: &Context<Self>) -> E
    where
        E: gpui_kit::InteractiveElement,
    {
        let into = folder.clone();
        row.drag_over::<Fetched>(|style, _, _, cx| style.bg(cx.theme().list_active))
            .on_drop(cx.listener(move |this, from: &Fetched, _, cx| {
                cx.stop_propagation();
                this.fetch(from, Some(folder.clone()), cx);
            }))
            .drag_over::<Carried>(|style, _, _, cx| style.bg(cx.theme().list_active))
            .on_drop(cx.listener(move |this, from: &Carried, window, cx| {
                cx.stop_propagation();
                this.move_into(into.clone(), from.0.clone(), window, cx);
            }))
    }

    fn move_into(
        &mut self,
        folder: PathBuf,
        from: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Let go of too early.
        if from.contains(&folder) {
            return;
        }
        let moving = cx
            .background_executor()
            .spawn(async move { move_all(&from, &folder) });
        cx.spawn_in(window, async move |this, cx| {
            let moved = moving.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.look_again(window, cx);
                this.complaint = moved.err().map(Into::into);
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether something here can go to the server.
    pub fn can_send(&self, cx: &App) -> bool {
        let server = self.server.read(cx);
        self.path.is_some()
            && !self.picked.is_empty()
            && server.path().is_some()
            && server.connection.read(cx).works()
    }

    pub fn send(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_send(cx) {
            let picked = self.picked();
            self.server
                .update(cx, |server, cx| server.upload(picked, None, window, cx));
        }
    }

    fn fetch(&self, from: &Fetched, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        let connection = self.server.read(cx).connection.read(cx);
        let folder = folder.or_else(|| self.path.clone());
        if let (Some(folder), Some(queue)) = (folder, connection.queue()) {
            queue.download(from.0.clone(), &folder, None);
        }
    }

    fn render_row(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let Some(item) = self.items.get(ix) else {
            return div().into_any_element();
        };
        let colors = cx.theme();
        let is_picked = self.picked.contains(&ix);
        let carried = if is_picked {
            self.picked()
        } else {
            vec![item.path.clone()]
        };
        let note = || {
            div()
                .flex_none()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
        };
        let size = if item.is_folder {
            String::new()
        } else {
            bytes(item.size)
        };
        let date = item.modified.map(day_of).unwrap_or_default();
        let kind = if item.is_folder {
            FileKind::Folder
        } else {
            FileKind::of(&item.name)
        };
        let folder = item.is_folder.then(|| item.path.clone());
        h_flex()
            .id(SharedString::from(format!("here {}", item.name)))
            .test_support()
            .h(theme::row_height())
            .w_full()
            .px_3()
            .gap_2()
            .bg(colors
                .primary
                .opacity(self.news.light(&item.name) * theme::NEWS))
            .when(is_picked, |row| row.bg(colors.list_active))
            .hover(|row| row.bg(colors.list_hover))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 && !event.modifiers().modified() {
                    this.enter(ix, window, cx);
                } else {
                    this.pick(ix, event.modifiers(), cx);
                }
            }))
            // A disk as a whole goes nowhere.
            .when(self.path.is_some(), |row| {
                row.on_drag(Carried(carried), |carried, _, _, cx| {
                    let count = carried.0.len();
                    cx.new(|_| load(count))
                })
            })
            .when_some(folder, |row, folder| Self::takes_drops(row, folder, cx))
            .child(
                Icon::new(match (item.is_folder, &self.path) {
                    (true, None) => IconName::HardDrive,
                    (true, _) => IconName::Folder,
                    _ => kind.icon(),
                })
                .flex_none()
                .text_color(kind.color(cx)),
            )
            .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
            .child(note().child(size))
            .child(note().w(theme::DATE_WIDTH).text_right().child(date))
            .into_any_element()
    }

    /// What there is, or what is picked of it.
    fn foot(&self) -> String {
        let all = |item: &Item| (item.is_folder, item.size);
        if self.picked.is_empty() {
            return file_kind::sum(self.items.iter().map(all));
        }
        let picked = self.picked.iter().filter_map(|ix| self.items.get(*ix));
        format!("{} picked", file_kind::sum(picked.map(all)))
    }

    fn render_path(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .key_context(FILE_PATH)
            .flex_none()
            .h(theme::SIDEBAR_HEADER)
            .pl_1p5()
            .pr_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                controls::icon("up here")
                    .icon(IconName::ArrowUp)
                    .tooltip("Up one folder (Backspace)")
                    .on_click(cx.listener(|this, _, window, cx| this.go_up(window, cx))),
            )
            .child(
                div()
                    .id("path here")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(theme::SMALL_TEXT)
                    .child(
                        Input::new(&self.field)
                            .aria_label("Folder on this computer")
                            .bordered(false)
                            .h(theme::SIDEBAR_FIELD),
                    ),
            )
            .child(
                answering(
                    "refresh here",
                    IconName::RefreshCw,
                    controls::icon("refresh here").tooltip("Read the folder again (F5)"),
                )
                .busy(self.reading.is_some())
                .good(Some(self.complaint.is_none()))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.go(this.path.clone(), None, window, cx);
                })),
            )
            .child(
                Button::new("disks")
                    .h(theme::SIDEBAR_FIELD)
                    .label("Disks")
                    .on_click(cx.listener(|this, _, window, cx| this.go(None, None, window, cx))),
            )
    }
}

impl Focusable for LocalFiles {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LocalFiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.path.clone(), window, cx);
        self.news.update(window);
        let coming = self.server.read(cx).transfers(cx);
        let coming = transfer_list::render_coming(coming, cx);
        let is_waiting = self.reading.is_some() && self.items.is_empty();
        let loading = is_waiting.then(|| loading::rows(self.began, window, cx));
        let colors = cx.theme();
        let rows = uniform_list(
            "files here list",
            self.items.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                let first = range.start;
                let rows = range.map(|ix| {
                    let part = this.entrance.part(ix - first);
                    div().opacity(part).child(this.render_row(ix, cx))
                });
                rows.collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let note = match (&self.reading, self.items.is_empty()) {
            (_, false) | (Some(_), true) => None,
            (None, true) if self.complaint.is_none() => Some("This folder is empty."),
            _ => None,
        };
        let page = theme::FILES_PAGE;
        v_flex()
            .id("files here")
            .test_support()
            .size_full()
            .on_action(cx.listener(|this, _: &FileRefresh, window, cx| {
                this.go(this.path.clone(), None, window, cx);
            }))
            .drag_over::<Fetched>(|style, _, _, cx| style.bg(cx.theme().list_hover))
            .on_drop(cx.listener(|this, from: &Fetched, _, cx| this.fetch(from, None, cx)))
            .child(self.render_path(cx))
            .children(self.complaint.clone().map(|complaint| {
                div()
                    .id("complaint here")
                    .test_support()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .text_color(colors.danger)
                    .child(complaint)
            }))
            .child(
                div()
                    .key_context(FILES)
                    .track_focus(&self.focus)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .on_action(cx.listener(|this, _: &FileUp, _, cx| this.walk(-1, false, cx)))
                    .on_action(cx.listener(|this, _: &FileDown, _, cx| this.walk(1, false, cx)))
                    .on_action(cx.listener(|this, _: &FilePickUp, _, cx| this.walk(-1, true, cx)))
                    .on_action(cx.listener(|this, _: &FilePickDown, _, cx| this.walk(1, true, cx)))
                    .on_action(cx.listener(move |this, _: &FilePageUp, _, cx| {
                        this.walk(-page, false, cx);
                    }))
                    .on_action(cx.listener(move |this, _: &FilePageDown, _, cx| {
                        this.walk(page, false, cx);
                    }))
                    .on_action(cx.listener(|this, _: &FileFirst, _, cx| {
                        this.walk(isize::MIN, false, cx);
                    }))
                    .on_action(cx.listener(|this, _: &FileLast, _, cx| {
                        this.walk(isize::MAX, false, cx);
                    }))
                    .on_action(cx.listener(|this, _: &FileAll, _, cx| {
                        this.picked = (0..this.items.len()).collect();
                        cx.notify();
                    }))
                    .on_action(cx.listener(|this, _: &FileEnter, window, cx| {
                        if this.is_above && this.picked.is_empty() {
                            this.go_up(window, cx);
                        } else if let [ix] = this.picked.iter().copied().collect::<Vec<_>>()[..] {
                            this.enter(ix, window, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &FileParent, window, cx| {
                        this.go_up(window, cx);
                    }))
                    .children(self.render_above(cx))
                    .children(
                        note.map(|note| {
                            div().p_3().text_color(colors.muted_foreground).child(note)
                        }),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .children(loading)
                            .child(rows)
                            .child(Scrollbar::vertical(&self.scroll)),
                    ),
            )
            .children(coming)
            .children(
                (!self.items.is_empty()).then(|| controls::foot("foot here", self.foot(), cx)),
            )
    }
}

/// Ends with the first that cannot go, and says why. Nothing is replaced.
fn move_all(from: &[PathBuf], folder: &Path) -> Result<(), String> {
    for from in from {
        let name = from.file_name().unwrap_or_default();
        let to = folder.join(name);
        if to == *from {
            continue;
        }
        let failed = |why: String| format!("{} was not moved: {why}", name.display());
        if to.symlink_metadata().is_ok() {
            return Err(failed("that name is taken there.".to_owned()));
        }
        fs::rename(from, &to).map_err(|error| failed(error.to_string()))?;
    }
    Ok(())
}

/// Folders first. Without a folder it finds the disks.
fn look(folder: Option<&Path>) -> io::Result<Vec<Item>> {
    /// Windows keeps these from everybody: hidden, and its own.
    const OWN: u32 = 0x2 | 0x4;
    let Some(folder) = folder else {
        let disks = ('A'..='Z').map(|letter| format!("{letter}:\\"));
        let item = |name: String| Item {
            path: PathBuf::from(&name),
            name,
            is_folder: true,
            size: 0,
            modified: None,
        };
        return Ok(disks
            .filter(|disk| Path::new(disk).exists())
            .map(item)
            .collect());
    };
    // `C:` alone would be wherever the program is on that disk.
    if !folder.is_absolute() {
        return Err(io::Error::other("it is not a whole path"));
    }
    let mut items = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Ok(about) = entry.metadata() else {
            continue;
        };
        if about.file_attributes() & OWN == OWN {
            continue;
        }
        let path = entry.path();
        let modified = about.modified().ok();
        let modified = modified.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        items.push(Item {
            name: entry.file_name().to_string_lossy().into_owned(),
            // A link may lead to one.
            is_folder: about.is_dir() || (about.is_symlink() && path.is_dir()),
            path,
            size: about.len(),
            modified: modified.map(|since| since.as_secs()),
        });
    }
    items.sort_by_cached_key(|item| (!item.is_folder, item.name.to_lowercase()));
    Ok(items)
}
