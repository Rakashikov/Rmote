//! From folder to folder.

use super::*;

/// Which folder is wanted.
pub(super) enum Goal {
    Home,
    /// As somebody typed it.
    Typed(RemotePath),
    Folder(RemotePath),
}

impl FilePanel {
    /// Reads the folder again when the connection has come back.
    pub(super) fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn act_on_arrival(
        &mut self,
        name: &[u8],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let act = self.then.take();
        if act.is_some() && self.picking.is_empty() {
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
    pub(super) fn go(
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
    pub(super) fn ask_for_room(&self, files: &Files, path: &RemotePath, cx: &mut Context<Self>) {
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

    pub(super) fn complain(&mut self, error: &FileError) {
        self.is_unsupported = matches!(error, FileError::Unsupported) && self.path.is_none();
        if matches!(error, FileError::Lost) {
            // Only the files may be gone. The next wish opens them anew.
            self.files = None;
        }
        self.complaint = Some(format!("{error}.").into());
    }

    pub(super) fn arrive(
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
        let cursor = self
            .items
            .get(self.picking.cursor)
            .map(|item| item.name.clone());
        let places = items.iter().enumerate();
        let places = places.filter(|(_, item)| names.contains(&item.name));
        let rows = places.map(|(ix, _)| ix).collect();
        let cursor = cursor.filter(|_| is_same && !is_new);
        let same = cursor.and_then(|name| items.iter().position(|item| item.name == name));
        self.picking.arrive(rows, same, is_same);
        self.items = items;
        self.all = all;
        self.is_unsupported = false;
        if !is_same || is_new {
            self.scroll
                .scroll_to_item(self.picking.cursor, ScrollStrategy::Center);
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

    pub(super) fn write_path(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.path.as_ref().map(ToString::to_string);
        self.field.update(cx, |field, cx| {
            field.set_value(text.unwrap_or_default(), window, cx);
        });
    }

    pub(super) fn go_as_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Pressed again before the last folder came, it goes on from there.
        let Some(path) = self.heading.as_ref().or(self.path.as_ref()) else {
            return;
        };
        let Some(parent) = path.parent() else { return };
        let name = path.name().map(<[u8]>::to_vec);
        self.go(Goal::Folder(parent), name, window, cx);
        self.focus.focus(window, cx);
    }

    pub(super) fn enter(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(item)) = (&self.path, self.items.get(ix)) else {
            return;
        };
        if item.opens() {
            // The way up leads back to a link, not to where it points.
            self.go(Goal::Folder(path.join(&item.name)), None, window, cx);
        } else {
            self.picking.rows = [ix].into();
            self.open_picked(How::View, window, cx);
        }
    }
}
