//! What the panel lets the server change.

use super::*;

impl FilePanel {
    /// Files of this server were dropped on a folder of it.
    pub(super) fn move_into(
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

    pub(super) fn begins(&mut self, doing: &'static str) -> u64 {
        self.next_work += 1;
        self.doing.push((self.next_work, doing.into()));
        self.next_work
    }

    pub(super) fn is_through(&mut self, work: u64) {
        self.doing.retain(|(one, _)| *one != work);
    }

    /// Changes something, looks again, and stands on `pick` then. It goes on when the user
    /// looks elsewhere meanwhile.
    pub(super) fn change(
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

    pub(super) fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
}
