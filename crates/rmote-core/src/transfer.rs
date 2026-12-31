//! One file on its way. It gets its name only when it is complete, so the old one is never harmed.

use std::{
    collections::hash_map::RandomState,
    fs::{self, Metadata},
    future::Future,
    hash::{BuildHasher as _, Hasher as _},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, UNIX_EPOCH},
};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::{
    FileError, Files, Kind, RemotePath,
    files::on_net,
    safe_name,
    session::{aside, net},
    storage::{About, Storage},
};

/// Bytes that are read at once.
const PIECE: usize = 256 * 1024;
/// Bytes of the name that a temporary one keeps. Unix takes 255 altogether.
const KEPT: usize = 200;
/// How often it tries to delete a file here that somebody still looks at.
const TRIES: usize = 20;

/// What to do when there is a file with this name already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clash {
    /// Nothing, only say so.
    Ask,
    Replace,
    /// The new one gets a number.
    KeepBoth,
    Skip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Side {
    pub size: u64,
    /// Seconds since 1970.
    pub modified: Option<u32>,
}

/// Two files for one name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clashing {
    pub old: Side,
    pub new: Side,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Skipped,
    Clashes(Clashing),
}

/// How far it is, for whoever looks.
#[derive(Debug, Default)]
pub struct Progress {
    done: AtomicU64,
    total: AtomicU64,
    left: Mutex<Vec<Left>>,
}

/// What stays behind when the connection breaks, or until it is deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Left {
    Part(RemotePath),
    Here(PathBuf),
    /// The old file is aside, and the new one may have its place already or not.
    Old {
        aside: RemotePath,
        place: RemotePath,
    },
}

impl Progress {
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }

    pub fn total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }

    fn left(&self) -> MutexGuard<'_, Vec<Left>> {
        self.left.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn forget(&self, left: &Left) {
        self.left().retain(|one| one != left);
    }

    pub(crate) fn rewind(&self) {
        self.done.store(0, Ordering::Relaxed);
    }

    pub(crate) fn is_clean(&self) -> bool {
        self.left().is_empty()
    }

    /// Puts in order what an earlier connection could not.
    pub(crate) async fn clean(&self, files: &Files) -> Result<(), FileError> {
        let all = self.left().clone();
        for left in all {
            match clean(&files.storage, &left).await {
                // It cannot be done, now or later.
                Ok(()) | Err(FileError::Refused(_) | FileError::Denied) => self.forget(&left),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

async fn clean(storage: &Storage, left: &Left) -> Result<(), FileError> {
    let gone = |done: Result<(), FileError>| match done {
        Err(FileError::NotFound) => Ok(()),
        done => done,
    };
    match left {
        Left::Here(path) => {
            delete_here(path.clone()).await;
            Ok(())
        }
        Left::Part(path) => gone(storage.remove_file(path).await),
        Left::Old { aside, place } => {
            if storage.is_there(place).await? {
                gone(storage.remove_file(aside).await)
            } else {
                gone(storage.rename(aside, place).await)
            }
        }
    }
}

/// To a server. The future can wait anywhere, and cleans up when it is dropped.
pub fn upload(
    files: &Files,
    from: &Path,
    to: &RemotePath,
    clash: Clash,
    told: &Arc<Progress>,
) -> impl Future<Output = Result<Outcome, FileError>> + Send + use<> {
    let (files, told) = (files.clone(), told.clone());
    let (from, to) = (from.to_owned(), to.clone());
    on_net(async move { send(&files, &from, to, clash, &told).await })
}

/// From a server into a folder here, under a name that Windows can take.
pub fn download(
    files: &Files,
    from: &RemotePath,
    folder: &Path,
    clash: Clash,
    told: &Arc<Progress>,
) -> impl Future<Output = Result<Outcome, FileError>> + Send + use<> {
    let (storage, told) = (files.storage.clone(), told.clone());
    let to = folder.join(safe_name(from.name().unwrap_or_default()));
    let from = from.clone();
    on_net(async move { fetch(&storage, &from, to, clash, &told).await })
}

/// The same under a name that somebody has made safe already.
pub(crate) fn download_to(
    files: &Files,
    from: &RemotePath,
    to: PathBuf,
    clash: Clash,
    told: &Arc<Progress>,
) -> impl Future<Output = Result<Outcome, FileError>> + Send + use<> {
    let (storage, told, from) = (files.storage.clone(), told.clone(), from.clone());
    on_net(async move { fetch(&storage, &from, to, clash, &told).await })
}

async fn send(
    files: &Files,
    from: &Path,
    to: RemotePath,
    clash: Clash,
    told: &Arc<Progress>,
) -> Result<Outcome, FileError> {
    let (storage, is_root) = (&files.storage, files.raised().is_some());
    let about = tokio::fs::metadata(from).await.map_err(here)?;
    if about.is_dir() {
        return Err(FileError::Io("This is a folder".to_owned()));
    }
    let mut source = tokio::fs::File::open(from).await.map_err(here)?;
    let old = there(storage, &to, clash).await?;
    if let Some((_, old)) = &old {
        let clashing = Clashing {
            old: side(old),
            new: local_side(&about),
        };
        match clash {
            Clash::Ask => {
                may_replace(old.kind)?;
                return Ok(Outcome::Clashes(clashing));
            }
            Clash::Skip => return Ok(Outcome::Skipped),
            Clash::Replace => may_replace(old.kind)?,
            Clash::KeepBoth => {}
        }
    }
    // Where links lead, if it is one.
    let (to, old) = match old {
        Some((place, old)) if clash == Clash::Replace => (place, Some(old)),
        _ => (to, None),
    };
    told.done.store(0, Ordering::Relaxed);
    told.total.store(about.len(), Ordering::Relaxed);

    let part = Part::beside(storage, &to, told);
    let mode = old.as_ref().and_then(|old| old.mode);
    let sending = async {
        let mut target = storage.create(&part.path, mode).await?;
        let mut piece = vec![0; PIECE];
        loop {
            let size = source.read(&mut piece).await.map_err(here)?;
            if size == 0 {
                break;
            }
            target.write(&piece[..size]).await?;
            told.done.fetch_add(size as u64, Ordering::Relaxed);
        }
        if is_root {
            match (&old, to.parent()) {
                // Whoever could read it before must still be able to, and nobody else.
                (Some(old), _) => {
                    if let Some(owner) = old.numbers() {
                        target.give(owner, mode).await?;
                    }
                }
                (None, Some(above)) => {
                    let above = storage.about(&above).await.ok();
                    if let Some(owner) = above.and_then(|above| above.numbers()) {
                        let _ = target.give(owner, None).await;
                    }
                }
                (None, None) => {}
            }
        }
        target.finish().await?;
        // Not every server that says yes has everything.
        if let Storage::Ftp(_) = **storage
            && let about = storage.about(&part.path).await?
            && about.has_size
            && about.size != told.done()
        {
            return Err(FileError::Io(
                "The server has kept only a part of the file".to_owned(),
            ));
        }
        if let Some(mode) = mode.filter(|_| !is_root) {
            // The mask of the server may have taken some away. Not everyone may set them.
            let _ = storage.set_mode(&part.path, mode).await;
        }
        match (clash, old.is_some()) {
            (_, true) => replace(storage, &part.path, &to, told).await,
            (Clash::KeepBoth, _) => {
                for number in 1.. {
                    match place(storage, &part.path, &numbered(&to, number)).await {
                        Err(FileError::Exists) => {}
                        done => return done,
                    }
                }
                Ok(())
            }
            _ => place(storage, &part.path, &to).await,
        }
    };
    let done = sending.await;
    match done {
        Ok(()) => {
            part.placed();
            Ok(Outcome::Done)
        }
        Err(error) => {
            part.remove().await;
            Err(error)
        }
    }
}

/// What has this name already, and where it really is.
async fn there(
    storage: &Storage,
    path: &RemotePath,
    clash: Clash,
) -> Result<Option<(RemotePath, About)>, FileError> {
    if !storage.is_there(path).await? {
        return Ok(None);
    }
    if clash == Clash::Replace {
        return storage.behind(path).await.map(Some);
    }
    let about = storage.about(path).await?;
    Ok(Some((storage.find(path).await?, about)))
}

/// Devices and the like would be gone afterwards.
pub(crate) fn may_replace(kind: Kind) -> Result<(), FileError> {
    let what = match kind {
        Kind::File => return Ok(()),
        Kind::Folder => "There is a folder with this name",
        Kind::Link | Kind::Other => "There is something with this name that is no file",
    };
    Err(FileError::Io(what.to_owned()))
}

/// A name that is still free.
async fn place(storage: &Storage, part: &RemotePath, to: &RemotePath) -> Result<(), FileError> {
    if storage.is_there(to).await? {
        return Err(FileError::Exists);
    }
    match storage.rename(part, to).await {
        Ok(()) => Ok(()),
        // Somebody was faster.
        Err(_) if storage.is_there(to).await? => Err(FileError::Exists),
        Err(error) => Err(error),
    }
}

/// A name that is taken. There is always a whole file, or one that comes back.
async fn replace(
    storage: &Arc<Storage>,
    part: &RemotePath,
    to: &RemotePath,
    told: &Arc<Progress>,
) -> Result<(), FileError> {
    if storage.put_over(part, to).await? {
        return Ok(());
    }
    let (storage, part, place, told) = (storage.clone(), part.clone(), to.clone(), told.clone());
    // Goes on when nobody waits any more: between the two names there is no file.
    let swapping = tokio::spawn(async move {
        let aside = temporary(&place, "old");
        let left = Left::Old {
            aside: aside.clone(),
            place: place.clone(),
        };
        told.left().push(left.clone());
        let swapped = async {
            storage.rename(&place, &aside).await?;
            storage.rename(&part, &place).await
        };
        let swapped = swapped.await;
        // Either the new one is there, or the old one comes back.
        if clean(&storage, &left).await.is_ok() {
            told.forget(&left);
        }
        swapped
    });
    let swapped = swapping.await;
    swapped.unwrap_or_else(|error| Err(FileError::Io(error.to_string())))
}

fn temporary(path: &RemotePath, ending: &str) -> RemotePath {
    let name = path.name().unwrap_or_default();
    let name = &name[..name.len().min(KEPT)];
    let new = [b".", name, format!(".{}.rmote-{ending}", code()).as_bytes()].concat();
    beside(path, &new)
}

fn beside(path: &RemotePath, name: &[u8]) -> RemotePath {
    let folder = path.parent().unwrap_or_else(|| RemotePath::new("/"));
    folder.join(name)
}

/// Eight signs that nobody else uses.
fn code() -> String {
    let number = RandomState::new().build_hasher().finish();
    format!("{:08x}", number & 0xffff_ffff)
}

pub(crate) fn numbered(path: &RemotePath, number: usize) -> RemotePath {
    let name = path.name().unwrap_or_default();
    if number == 1 {
        return path.clone();
    }
    let dot = name.iter().rposition(|byte| *byte == b'.');
    let (stem, ending) = name.split_at(dot.filter(|dot| *dot > 0).unwrap_or(name.len()));
    beside(
        path,
        &[stem, format!(" ({number})").as_bytes(), ending].concat(),
    )
}

/// A file on the server that has no name of its own yet.
struct Part {
    storage: Arc<Storage>,
    path: RemotePath,
    told: Arc<Progress>,
    is_needed: bool,
}

impl Part {
    fn beside(storage: &Arc<Storage>, to: &RemotePath, told: &Arc<Progress>) -> Self {
        let path = temporary(to, "part");
        told.left().push(Left::Part(path.clone()));
        Self {
            storage: storage.clone(),
            path,
            told: told.clone(),
            is_needed: true,
        }
    }

    fn placed(mut self) {
        self.is_needed = false;
        self.told.forget(&Left::Part(self.path.clone()));
    }

    /// Without the connection it stays noted, for the next one.
    fn removal(&mut self) -> impl Future<Output = ()> + Send + use<> {
        self.is_needed = false;
        let (storage, told) = (self.storage.clone(), self.told.clone());
        let left = Left::Part(self.path.clone());
        async move {
            if clean(&storage, &left).await.is_ok() {
                told.forget(&left);
            }
        }
    }

    async fn remove(mut self) {
        // It must not be left half way.
        if let Some(net) = net() {
            let _ = net.spawn(self.removal()).await;
        }
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if self.is_needed
            && let Some(net) = net()
        {
            net.spawn(self.removal());
        }
    }
}

async fn fetch(
    storage: &Arc<Storage>,
    from: &RemotePath,
    to: PathBuf,
    clash: Clash,
    told: &Arc<Progress>,
) -> Result<Outcome, FileError> {
    let about = storage.about(from).await?;
    match about.kind {
        Kind::File => {}
        Kind::Folder => return Err(FileError::Io("This is a folder".to_owned())),
        // Would never end.
        Kind::Link | Kind::Other => {
            return Err(FileError::Io("This is no file".to_owned()));
        }
    }
    if let Some(old) = local(&to).await? {
        let what = if old.is_dir() {
            Kind::Folder
        } else {
            Kind::File
        };
        let clashing = Clashing {
            old: local_side(&old),
            new: side(&about),
        };
        match clash {
            Clash::Ask => {
                may_replace(what)?;
                return Ok(Outcome::Clashes(clashing));
            }
            Clash::Skip => return Ok(Outcome::Skipped),
            Clash::Replace => may_replace(what)?,
            Clash::KeepBoth => {}
        }
    }
    told.done.store(0, Ordering::Relaxed);
    told.total.store(about.size, Ordering::Relaxed);

    let mut source = storage.read(from).await?;
    let part = LocalPart::beside(&to, told);
    let fetching = async {
        let mut options = tokio::fs::OpenOptions::new();
        let opened = options.write(true).create_new(true).open(&part.path);
        let mut target = opened.await.map_err(here)?;
        let mut piece = vec![0; PIECE];
        loop {
            let size = source.read(&mut piece).await?;
            if size == 0 {
                break;
            }
            target.write_all(&piece[..size]).await.map_err(here)?;
            told.done.fetch_add(size as u64, Ordering::Relaxed);
        }
        if told.done() < about.size {
            return Err(FileError::Io("The file ended too early".to_owned()));
        }
        target.flush().await.map_err(here)?;
        // Closed for sure, or it could not be renamed.
        drop(target.into_std().await);
        for number in 1.. {
            let place = numbered_here(&to, number);
            if clash != Clash::Replace && local(&place).await?.is_some() {
                if clash == Clash::KeepBoth {
                    continue;
                }
                return Err(FileError::Exists);
            }
            tokio::fs::rename(&part.path, place).await.map_err(here)?;
            break;
        }
        Ok(())
    };
    let done = fetching.await;
    match done {
        Ok(()) => {
            part.placed();
            Ok(Outcome::Done)
        }
        Err(error) => {
            part.remove().await;
            Err(error)
        }
    }
}

async fn local(path: &Path) -> Result<Option<Metadata>, FileError> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(about) => Ok(Some(about)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(here(error)),
    }
}

/// The names come from `safe_name`, so they are text.
pub(crate) fn numbered_here(path: &Path, number: usize) -> PathBuf {
    if number == 1 {
        return path.to_owned();
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ending = match path.extension() {
        Some(ending) => format!(".{}", ending.to_string_lossy()),
        None => String::new(),
    };
    path.with_file_name(format!("{stem} ({number}){ending}"))
}

async fn delete_here(path: PathBuf) {
    let deleting = aside(move || {
        for _ in 0..TRIES {
            match fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {}
                _ => break,
            }
            // The last piece is still being written.
            thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    });
    let _ = deleting.await;
}

/// The same here.
struct LocalPart {
    path: PathBuf,
    told: Arc<Progress>,
    is_needed: bool,
}

impl LocalPart {
    fn beside(to: &Path, told: &Arc<Progress>) -> Self {
        let name = to.file_name().unwrap_or_default().to_string_lossy();
        let path = to.with_file_name(format!(".{name}.{}.rmote-part", code()));
        told.left().push(Left::Here(path.clone()));
        Self {
            path,
            told: told.clone(),
            is_needed: true,
        }
    }

    fn placed(mut self) {
        self.is_needed = false;
        self.told.forget(&Left::Here(self.path.clone()));
    }

    fn removal(&mut self) -> impl Future<Output = ()> + Send + use<> {
        self.is_needed = false;
        let (path, told) = (self.path.clone(), self.told.clone());
        async move {
            delete_here(path.clone()).await;
            told.forget(&Left::Here(path));
        }
    }

    async fn remove(mut self) {
        self.removal().await;
    }
}

impl Drop for LocalPart {
    fn drop(&mut self) {
        if self.is_needed
            && let Some(net) = net()
        {
            net.spawn(self.removal());
        }
    }
}

fn side(about: &About) -> Side {
    Side {
        size: about.size,
        modified: about.modified,
    }
}

fn local_side(about: &Metadata) -> Side {
    let modified = about.modified().ok();
    let since = modified.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    Side {
        size: about.len(),
        modified: since.and_then(|since| since.as_secs().try_into().ok()),
    }
}

/// What Windows says, in words.
pub(crate) fn here(error: io::Error) -> FileError {
    let text = match (error.raw_os_error(), error.kind()) {
        (Some(32 | 33), _) => "Another program uses the file",
        (Some(39 | 112), _) => "The disk is full",
        (_, io::ErrorKind::NotFound) => "The file is not there any more",
        (_, io::ErrorKind::PermissionDenied) => "Windows does not permit it",
        _ => return FileError::Io(error.to_string()),
    };
    FileError::Io(text.to_owned())
}
