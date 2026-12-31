//! Changes who may do what with many files at once.

use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{
    FileError, Files, Item, Kind, RemotePath,
    files::{at_once, items, on_net},
    storage::Storage,
};

/// Everything that `chmod` can write as a number.
const ALL: u32 = 0o7777;
/// Without the special ones, which mean another thing for a folder than for a file.
const USUAL: u32 = 0o777;
const RUN: u32 = 0o111;
/// The owner can look into a folder.
const LOOK: u32 = 0o500;

/// What changes about the rights. A bit in neither of the two stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rights {
    pub set: u32,
    pub clear: u32,
}

/// What changes inside the folders. Without anything it is only the folders themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reach {
    pub files: bool,
    pub folders: bool,
}

/// What stayed as it was, and why.
pub type Unchanged = Vec<(RemotePath, FileError)>;

impl Rights {
    /// Nothing stays as it was.
    pub fn exactly(mode: u32) -> Self {
        Self {
            set: mode & ALL,
            clear: !mode & ALL,
        }
    }

    /// Those that all of them have in common.
    pub fn shared(modes: impl IntoIterator<Item = u32>) -> Self {
        let whole = Self {
            set: ALL,
            clear: ALL,
        };
        let shared = modes.into_iter().fold(whole, |shared, mode| Self {
            set: shared.set & mode,
            clear: shared.clear & !mode,
        });
        if shared == whole {
            Self::default()
        } else {
            shared
        }
    }

    /// As a number, when no bit is open.
    pub fn mode(self) -> Option<u32> {
        (self.set | self.clear == ALL).then_some(self.set)
    }

    /// `None` when the server did not tell what they were, and that matters.
    fn after(self, before: Option<u32>) -> Option<u32> {
        match before {
            Some(before) => Some((before | self.set) & !self.clear),
            None => ((self.set | self.clear) & USUAL == USUAL).then_some(self.set),
        }
    }

    /// For something inside a folder.
    fn within(self, item: &Item) -> Self {
        let mut rights = Self {
            set: self.set & USUAL,
            clear: self.clear & USUAL,
        };
        // To go into a folder is one thing, and to run a file another. Nothing becomes a program.
        if item.kind != Kind::Folder && item.mode.is_none_or(|mode| mode & RUN == 0) {
            rights.set &= !RUN;
        }
        rights
    }
}

impl Reach {
    fn is_any(self) -> bool {
        self.files || self.folders
    }
}

impl Files {
    /// `done` counts what was tried. A link has no rights of its own, so it is left out. Ends early
    /// only when the connection is lost.
    pub fn set_rights(
        &self,
        items: Vec<(RemotePath, Item)>,
        rights: Rights,
        reach: Reach,
        done: Arc<AtomicUsize>,
    ) -> impl Future<Output = Result<Unchanged, FileError>> + Send + use<> {
        let mut work = Work {
            storage: self.storage.clone(),
            rights,
            reach,
            done,
            unchanged: Vec::new(),
        };
        on_net(async move {
            work.go(items).await?;
            Ok(work.unchanged)
        })
    }
}

/// `None` for a folder whose own rights stay.
type Wanted = Option<Option<u32>>;

enum Step {
    Enter(RemotePath, Wanted),
    /// Its new rights might have closed it before.
    Leave(RemotePath, Option<u32>),
}

struct Work {
    storage: Arc<Storage>,
    rights: Rights,
    reach: Reach,
    done: Arc<AtomicUsize>,
    unchanged: Unchanged,
}

impl Work {
    async fn go(&mut self, items: Vec<(RemotePath, Item)>) -> Result<(), FileError> {
        let (mut plain, mut steps) = (Vec::new(), Vec::new());
        for (path, item) in items {
            let mode = self.rights.after(item.mode);
            match item.kind {
                Kind::Link => {}
                Kind::Folder if self.reach.is_any() && !self.is_link(&path).await? => {
                    steps.push(Step::Enter(path, Some(mode)));
                }
                _ => plain.push((path, mode)),
            }
        }
        self.change(plain).await?;
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(folder, wanted) => self.enter(folder, wanted, &mut steps).await?,
                Step::Leave(folder, mode) => self.change(vec![(folder, mode)]).await?,
            }
        }
        Ok(())
    }

    /// Over FTP a link to a folder looks like one.
    async fn is_link(&self, path: &RemotePath) -> Result<bool, FileError> {
        let Some((name, above)) = path.name().zip(path.parent()) else {
            return Ok(false);
        };
        let links = self.storage.links(&above).await?;
        Ok(links.iter().any(|link| link == name))
    }

    async fn enter(
        &mut self,
        folder: RemotePath,
        wanted: Wanted,
        steps: &mut Vec<Step>,
    ) -> Result<(), FileError> {
        if let Some(mode) = wanted {
            // Perhaps it can only be read with them.
            if mode.is_some_and(|mode| mode & LOOK == LOOK) {
                self.change(vec![(folder.clone(), mode)]).await?;
            } else {
                steps.push(Step::Leave(folder.clone(), mode));
            }
        }
        let found = match items(&self.storage, &folder).await {
            Ok(found) => found,
            Err(FileError::Lost) => return Err(FileError::Lost),
            Err(error) => {
                self.unchanged.push((folder, error));
                return Ok(());
            }
        };
        let links = if found.iter().any(|item| item.kind == Kind::Folder) {
            self.storage.links(&folder).await?
        } else {
            Vec::new()
        };
        let mut plain = Vec::new();
        for item in found {
            let path = folder.join(&item.name);
            let mode = self.rights.within(&item).after(item.mode);
            match item.kind {
                Kind::Link => {}
                Kind::Folder if links.contains(&item.name) => {}
                Kind::Folder => {
                    steps.push(Step::Enter(path, self.reach.folders.then_some(mode)));
                }
                Kind::File | Kind::Other if self.reach.files => plain.push((path, mode)),
                Kind::File | Kind::Other => {}
            }
        }
        self.change(plain).await
    }

    async fn change(&mut self, all: Vec<(RemotePath, Option<u32>)>) -> Result<(), FileError> {
        let changes = all.into_iter().map(|(path, mode)| {
            let (storage, done) = (self.storage.clone(), self.done.clone());
            async move {
                let changed = match mode {
                    Some(mode) => storage.set_mode(&path, mode).await,
                    None => {
                        let why = "it does not tell the rights that this has now";
                        Err(FileError::Refused(why.to_owned()))
                    }
                };
                done.fetch_add(1, Ordering::Relaxed);
                match changed {
                    Err(FileError::Lost) => Err(FileError::Lost),
                    changed => Ok(changed.err().map(|error| (path, error))),
                }
            }
        });
        let failed = at_once(changes).await?;
        self.unchanged.extend(failed.into_iter().flatten());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_differs_stays_open() {
        let shared = Rights::shared([0o644, 0o755]);
        assert_eq!(shared.mode(), None);
        assert_eq!(shared.after(Some(0o644)), Some(0o644));
        assert_eq!(shared.after(Some(0o755)), Some(0o755));
        assert_eq!(Rights::shared([0o640, 0o640]).mode(), Some(0o640));
        assert_eq!(Rights::shared([]), Rights::default());
        assert_eq!(Rights::exactly(0o4711).mode(), Some(0o4711));
        assert_eq!(shared.after(None), None, "nobody knows what to keep");
        assert_eq!(Rights::exactly(0o600).after(None), Some(0o600));
    }
}
