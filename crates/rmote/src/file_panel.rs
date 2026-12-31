//! The files of a server, beside its terminal. The tabs on one server share the panel.

mod edits;
mod menu;
mod table;

use std::{
    collections::{BTreeSet, HashMap, HashSet},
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
    picked: BTreeSet<usize>,
    /// Where the arrows go on from, and where a range began.
    cursor: usize,
    anchor: usize,
    /// The row that leads up is chosen. It is no file, so nothing else is picked then.
    is_above: bool,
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

/// The servers whose user does not want root until RMote is started again.
#[derive(Default)]
struct Declined(HashSet<u64>);

impl gpui_kit::Global for Declined {}

/// Which folder is wanted.
enum Goal {
    Home,
    /// As somebody typed it.
    Typed(RemotePath),
    Folder(RemotePath),
}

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
            picked: BTreeSet::new(),
            cursor: 0,
            anchor: 0,
            is_above: false,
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
        let picked = self.picked.iter();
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

    /// `None` when that goes without saying.
    fn render_secrecy(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        self.connection.read(cx).ftp()?;
        let colors = cx.theme();
        let (id, icon, color, text) = if self.is_secret()? {
            ("encrypted", IconName::Lock, colors.success, "Encrypted")
        } else {
            let (icon, text) = (IconName::LockOpen, "Not encrypted");
            ("not encrypted", icon, colors.warning, text)
        };
        Some(
            h_flex()
                .id(id)
                .test_support()
                .flex_none()
                .gap_1()
                .text_size(theme::SMALL_TEXT)
                .text_color(color)
                .child(Icon::new(icon).size(theme::SMALL_ICON))
                .child(text),
        )
    }

    fn works(&self, cx: &App) -> bool {
        self.connection.read(cx).works()
    }

    /// Reads the folder again when the connection has come back.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connection = self.connection.read(cx);
        let round = connection.round();
        if !connection.works() {
            self.reading = None;
            self.heading = None;
            self.files = None;
        } else if self.is_shown && (self.round != round || self.is_stale) {
            self.round = round;
            self.files = None;
            self.refresh(window, cx);
        }
    }

    /// Something came into the folder. The user has not asked, so nothing else may change.
    pub(crate) fn look_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One look after the other, or with many small files none would come to an end.
        if self.reading.is_some() || !self.is_shown {
            self.is_stale = true;
            return;
        }
        let complaint = self.complaint.take();
        self.refresh(window, cx);
        self.complaint = complaint;
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.heading.as_ref().or(self.path.as_ref()).cloned();
        self.go(folder.map_or(Goal::Home, Goal::Folder), None, window, cx);
    }

    /// Somebody has clicked on it in the terminal.
    pub(crate) fn reveal(
        &mut self,
        wanted: &OpenPath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = &wanted.path;
        match (path.parent(), path.name()) {
            (Some(folder), Some(name)) if !wanted.is_folder || wanted.act != Reveal::Show => {
                self.go(Goal::Folder(folder), Some(name.to_vec()), window, cx);
                self.then = Some(wanted.act);
            }
            _ => self.go(Goal::Folder(path.clone()), None, window, cx),
        }
    }

    fn act_on_arrival(&mut self, name: &[u8], window: &mut Window, cx: &mut Context<Self>) {
        let act = self.then.take();
        if act.is_some() && self.picked.is_empty() {
            let name = shown(name);
            self.complaint = Some(if self.all.iter().any(|item| shown(&item.name) == name) {
                format!("{name} is a hidden file, and those are not shown.").into()
            } else {
                format!("{name} is not here any more.").into()
            });
            return;
        }
        match act {
            Some(Reveal::Edit) => self.open_picked(How::Edit, window, cx),
            Some(Reveal::Download) => self.download(false, window, cx),
            Some(Reveal::Show) | None => {}
        }
    }

    /// The terminal went there. Nobody waits for it, so it does not disturb whoever works here.
    pub fn follow_shell(&mut self, path: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        let path = RemotePath::new(path);
        let is_there = self.heading.as_ref().or(self.path.as_ref()) == Some(&path);
        if self.is_shown && !is_there && self.doing.is_empty() {
            self.go(Goal::Folder(path), None, window, cx);
        }
    }

    /// `pick` is a name to stand on there.
    fn go(
        &mut self,
        goal: Goal,
        pick: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.works(cx) {
            return;
        }
        self.complaint = None;
        self.then = None;
        self.is_stale = false;
        self.began = Instant::now();
        self.heading = match &goal {
            Goal::Folder(path) => Some(path.clone()),
            Goal::Home | Goal::Typed(_) => None,
        };
        let known = self.files.clone();
        let connection = self.connection.clone();
        let opening = known
            .is_none()
            .then(|| connection.update(cx, |it, _| it.open_files()));
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let read = async {
                let files = match (known, opening) {
                    (Some(files), _) => files,
                    (None, Some(opening)) => match opening.await {
                        Ok(files) => files,
                        Err(Unraised::Files(error)) => return Err(error),
                        Err(why) => {
                            // Better the files of the user than none.
                            connection.update(cx, |it, cx| it.lower(Some(why.clone()), cx));
                            // The panel has begun anew by now, and this one ends here.
                            return std::future::pending().await;
                        }
                    },
                    (None, None) => return Err(FileError::Lost),
                };
                let path = match goal {
                    Goal::Home => files.home().await?,
                    Goal::Typed(path) => files.find(&path).await?,
                    Goal::Folder(path) => path,
                };
                let items = files.list(&path).await?;
                Ok((files, path, items))
            };
            let read = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let was_lowered = std::mem::take(&mut this.is_lowered);
                match read {
                    Err(FileError::Denied) if was_lowered => {
                        this.path = None;
                        let complaint = this.complaint.take();
                        this.go(Goal::Home, None, window, cx);
                        this.complaint = complaint;
                        return;
                    }
                    Ok((files, path, items)) => {
                        this.ask_for_room(&files, &path, cx);
                        this.files = Some(files);
                        this.arrive(path, items, pick, window, cx);
                    }
                    Err(error) => this.complain(&error),
                }
                this.reading = None;
                this.heading = None;
                if this.is_stale {
                    this.look_again(window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// How full the disk is. The list does not wait for it.
    fn ask_for_room(&self, files: &Files, path: &RemotePath, cx: &mut Context<Self>) {
        let asked = files.room(path);
        cx.spawn(async move |this, cx| {
            let disk = asked.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                this.disk = disk;
                cx.notify();
            });
        })
        .detach();
    }

    fn complain(&mut self, error: &FileError) {
        self.is_unsupported = matches!(error, FileError::Unsupported) && self.path.is_none();
        if matches!(error, FileError::Lost) {
            // Only the files may be gone. The next wish opens them anew.
            self.files = None;
        }
        self.complaint = Some(format!("{error}.").into());
    }

    fn arrive(
        &mut self,
        path: RemotePath,
        all: Vec<Item>,
        pick: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_same = self.path.as_ref() == Some(&path);
        let items = arranged(&all, self.sort, self.shows_hidden);
        // What was picked may be somewhere else in the list now.
        let is_new = pick.is_some();
        let wanted = pick.clone();
        let names: HashSet<Vec<u8>> = match pick {
            Some(name) => [name].into(),
            None if is_same => self.picked().iter().map(|item| item.name.clone()).collect(),
            None => HashSet::new(),
        };
        let cursor = self.items.get(self.cursor).map(|item| item.name.clone());
        let places = items.iter().enumerate();
        self.picked = places
            .filter(|(_, item)| names.contains(&item.name))
            .map(|(ix, _)| ix)
            .collect();
        let cursor = cursor.filter(|_| is_same && !is_new);
        let same = cursor.and_then(|name| items.iter().position(|item| item.name == name));
        self.cursor = same.or(self.picked.first().copied()).unwrap_or_default();
        self.anchor = self.cursor;
        self.is_above &= is_same && self.picked.is_empty();
        self.items = items;
        self.all = all;
        self.is_unsupported = false;
        if !is_same || is_new {
            self.scroll
                .scroll_to_item(self.cursor, ScrollStrategy::Center);
        }
        let is_typing = self.field.focus_handle(cx).is_focused(window);
        self.path = Some(path);
        if !is_same || !is_typing {
            self.write_path(window, cx);
        }
        if let Some(name) = wanted {
            self.act_on_arrival(&name, window, cx);
        }
    }

    fn write_path(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.path.as_ref().map(ToString::to_string);
        self.field.update(cx, |field, cx| {
            field.set_value(text.unwrap_or_default(), window, cx);
        });
    }

    fn go_as_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.field.read(cx).value();
        let typed = typed.trim();
        let goal = match &self.path {
            // A name with odd bytes is shown in another way than it is.
            Some(path) if path.to_string() == typed => Goal::Folder(path.clone()),
            _ => match typed.strip_prefix('~') {
                _ if typed.is_empty() => Goal::Home,
                Some("" | "/") => Goal::Home,
                Some(rest) if rest.starts_with('/') => {
                    Goal::Typed(RemotePath::new(rest.trim_start_matches('/')))
                }
                _ => Goal::Typed(RemotePath::new(typed)),
            },
        };
        self.go(goal, None, window, cx);
        self.focus.focus(window, cx);
    }

    fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Pressed again before the last folder came, it goes on from there.
        let Some(path) = self.heading.as_ref().or(self.path.as_ref()) else {
            return;
        };
        let Some(parent) = path.parent() else { return };
        let name = path.name().map(<[u8]>::to_vec);
        self.go(Goal::Folder(parent), name, window, cx);
        self.focus.focus(window, cx);
    }

    fn enter(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(item)) = (&self.path, self.items.get(ix)) else {
            return;
        };
        if item.opens() {
            // The way up leads back to a link, not to where it points.
            self.go(Goal::Folder(path.join(&item.name)), None, window, cx);
        } else {
            self.picked = [ix].into();
            self.open_picked(How::View, window, cx);
        }
    }

    fn pick(&mut self, ix: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.is_above = false;
        if modifiers.shift {
            self.pick_range(ix, cx);
            return;
        }
        if !modifiers.secondary(cx) {
            self.picked.clear();
        }
        if !self.picked.remove(&ix) {
            self.picked.insert(ix);
        }
        self.cursor = ix;
        self.anchor = ix;
        cx.notify();
    }

    fn pick_range(&mut self, to: usize, cx: &mut Context<Self>) {
        self.is_above = false;
        self.cursor = to;
        self.picked = (self.anchor.min(to)..=self.anchor.max(to)).collect();
        cx.notify();
    }

    /// With the keys. The first one only says where they are.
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
        if is_range {
            self.pick_range(to, cx);
        } else {
            self.is_above = false;
            self.picked = [to].into();
            self.cursor = to;
            self.anchor = to;
        }
        self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// On the row that leads up, if there is one.
    fn stand_above(&mut self, cx: &mut Context<Self>) {
        if self.above().is_some() {
            self.picked.clear();
            self.cursor = 0;
            self.anchor = 0;
            self.is_above = true;
            cx.notify();
        }
    }

    fn above(&self) -> Option<RemotePath> {
        self.path.as_ref()?.parent()
    }

    fn render_above(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let above = self.above()?;
        let is_lit = self.is_above && self.picked.is_empty();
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

    /// Files of this server were dropped on a folder of it.
    fn move_into(
        &mut self,
        folder: &RemotePath,
        from: &Fetched,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Let go of too early.
        if from.0.contains(folder) {
            return;
        }
        if let Some(files) = &self.files {
            let change = files.move_to(from.0.clone(), folder);
            self.change("Moving…", change, None, window, cx);
        }
    }

    pub(crate) fn picked_paths(&self) -> Vec<RemotePath> {
        let Some(path) = &self.path else {
            return Vec::new();
        };
        let picked = self.picked().into_iter();
        picked.map(|item| path.join(&item.name)).collect()
    }

    fn begins(&mut self, doing: &'static str) -> u64 {
        self.next_work += 1;
        self.doing.push((self.next_work, doing.into()));
        self.next_work
    }

    fn is_through(&mut self, work: u64) {
        self.doing.retain(|(one, _)| *one != work);
    }

    /// Changes something, looks again, and stands on `pick` then. It goes on when the user
    /// looks elsewhere meanwhile.
    fn change(
        &mut self,
        doing: &'static str,
        change: impl Future<Output = Result<(), FileError>> + 'static,
        pick: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = self.path.clone();
        self.complaint = None;
        let work = self.begins(doing);
        cx.spawn_in(window, async move |this, cx| {
            let changed = change.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_through(work);
                let is_here = this.path == place && this.heading.is_none();
                if is_here && let Some(folder) = place {
                    let pick = pick.filter(|_| changed.is_ok());
                    this.go(Goal::Folder(folder), pick, window, cx);
                }
                if let Err(error) = changed {
                    this.complain(&error);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.path.clone() else {
            return;
        };
        let [item] = self.picked()[..] else {
            return;
        };
        let (from, before) = (folder.join(&item.name), shown(&item.name));
        let then =
            move |this: &mut Self, name: String, window: &mut Window, cx: &mut Context<Self>| {
                if let Some(files) = &this.files {
                    let change = files.rename(&from, &folder.join(name.as_bytes()));
                    this.change("Renaming…", change, Some(name.into()), window, cx);
                }
            };
        let view = cx.entity();
        file_questions::name("Rename", "Rename", &before, &view, then, window, cx);
    }

    pub(crate) fn make_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.path.clone() else {
            return;
        };
        let then =
            move |this: &mut Self, name: String, window: &mut Window, cx: &mut Context<Self>| {
                if let Some(files) = &this.files {
                    let change = files.make_folder(&folder.join(name.as_bytes()));
                    this.change("Making a folder…", change, Some(name.into()), window, cx);
                }
            };
        let view = cx.entity();
        file_questions::name("New folder", "Create", "", &view, then, window, cx);
    }

    fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(files) = &self.files {
            let paths = self.picked_paths();
            file_questions::delete(&self.picked(), paths, files, &cx.entity(), window, cx);
        }
    }

    pub(crate) fn delete(
        &mut self,
        paths: Vec<RemotePath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(files) = &self.files {
            let change = files.delete(paths);
            self.change("Deleting…", change, None, window, cx);
        }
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
        if self.picked.len() == 1
            && let Some(ix) = self.picked.first().copied()
        {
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
            .when(self.picked.contains(&ix), |row| row.bg(colors.list_active))
            .hover(|row| row.bg(colors.list_hover))
            .tooltip(move |window, cx| controls::hint(said.clone(), window, cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    if !this.picked.contains(&ix) {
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
                let from = if self.picked.contains(&ix) {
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

    /// The user is root already, or there is nobody to ask.
    fn needs_no_root(&self, cx: &App) -> bool {
        let connection = self.connection.read(cx);
        !connection.works() || connection.user_name() == "root"
    }

    fn render_shield(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.needs_no_root(cx) {
            return None;
        }
        let is_raised = self.connection.read(cx).is_raised();
        let button = controls::icon("root rights");
        Some(if is_raised {
            button
                .icon(IconName::ShieldOff)
                .tooltip("Back to your own rights")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.connection.update(cx, |it, cx| it.lower(None, cx));
                }))
        } else {
            button
                .icon(IconName::Shield)
                .tooltip("Work with the files as root")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(RootWish::Raise)))
        })
    }

    /// Once for every server that the user has in the list.
    fn render_root_offer(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let connection = self.connection.read(cx);
        let host = connection.host()?;
        let is_declined = cx.try_global::<Declined>();
        let is_declined = is_declined.is_some_and(|all| all.0.contains(&host));
        let is_wanted = connection.options().offers_root && !is_declined;
        if !is_wanted || connection.is_raised() || self.files.is_none() || self.needs_no_root(cx) {
            return None;
        }
        let colors = cx.theme();
        let offer = v_flex()
            .id("root offer")
            .test_support()
            .flex_none()
            .px_3()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(colors.border)
            .bg(colors.warning.opacity(theme::ROOT_GROUND))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Icon::new(IconName::Shield)
                            .flex_none()
                            .text_color(colors.warning),
                    )
                    .child(div().min_w_0().child("Work with files as root?")),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        controls::action("raise rights")
                            .label("Raise rights…")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RootWish::Raise))),
                    )
                    .child(
                        controls::action("no root now")
                            .ghost()
                            .label("Not now")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.default_global::<Declined>().0.insert(host);
                                cx.notify();
                            })),
                    )
                    .child(
                        controls::action("never root")
                            .ghost()
                            .label("Never for this server")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RootWish::Never))),
                    ),
            );
        Some(offer.into_any_element())
    }

    fn render_path(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let is_raised = self.connection.read(cx).is_raised();
        let root = is_raised.then(|| {
            h_flex()
                .id("as root")
                .test_support()
                .flex_none()
                .px_2()
                .rounded(theme::CHIP_RADIUS)
                .border_1()
                .border_color(colors.warning.opacity(0.4))
                .bg(colors.warning.opacity(theme::ROOT_GROUND))
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.warning)
                .child("root")
        });
        h_flex()
            .key_context(FILE_PATH)
            .flex_none()
            .h(theme::SIDEBAR_HEADER)
            .pl_1p5()
            .pr_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(is_raised, |path| {
                path.bg(colors.warning.opacity(theme::ROOT_GROUND))
            })
            .children(root)
            .child(
                controls::icon("up")
                    .icon(IconName::ArrowUp)
                    .tooltip("Up one folder (Backspace)")
                    .on_click(cx.listener(|this, _, window, cx| this.go_up(window, cx))),
            )
            .child(
                div()
                    .id("path")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(theme::SMALL_TEXT)
                    .child(
                        Input::new(&self.field)
                            .aria_label("Folder on the server")
                            .bordered(false)
                            .h(theme::SIDEBAR_FIELD),
                    ),
            )
            .children(self.render_secrecy(cx))
            .children(self.render_shield(cx))
            .child(self.render_buttons(cx))
    }

    /// What there is, or what is picked of it.
    pub fn foot(&self) -> String {
        let all = |item: &Item| (item.opens(), item.size);
        if self.picked.is_empty() {
            return file_kind::sum(self.items.iter().map(all));
        }
        let picked = file_kind::sum(self.picked().into_iter().map(all));
        format!("{picked} picked")
    }

    fn render_foot(&self, cx: &App) -> Option<AnyElement> {
        let hidden = self.all.len() - self.items.len();
        let hidden = (hidden > 0).then(|| format!("{hidden} hidden"));
        let free = self.disk.map(|(free, _)| format!("{} free", bytes(free)));
        let told = Some(self.foot()).filter(|told| !told.is_empty());
        let told: Vec<_> = [told, hidden, free].into_iter().flatten().collect();
        let is_empty = told.is_empty() || self.path.is_none();
        (!is_empty).then(|| controls::foot("files foot", told.join(", "), cx))
    }

    /// Instead of a list.
    fn render_note(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (id, text) = if self.is_unsupported {
            ("no files", "This server does not offer files.")
        } else if !self.items.is_empty() || self.complaint.is_some() {
            return None;
        } else if self.reading.is_some() {
            return Some(div().id("reading files").test_support().into_any_element());
        } else if self.path.is_some() {
            if self.all.is_empty() {
                ("empty folder", "This folder is empty.")
            } else {
                ("empty folder", "Only hidden files are in this folder.")
            }
        } else {
            return None;
        };
        let note = div().id(id).test_support().p_3().child(text);
        let note = note.text_color(cx.theme().muted_foreground);
        Some(note.into_any_element())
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
                this.picked = (0..this.items.len()).collect();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FileEnter, window, cx| {
                if this.is_above && this.picked.is_empty() {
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
            .context_menu(move |menu, _, cx| {
                let this = view.read(cx);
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
