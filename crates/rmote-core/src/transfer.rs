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

use russh_sftp::{
    client::{SftpSession, error::Error as SftpError},
    protocol::{FileAttributes, OpenFlags},
};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use crate::{
    FileError, Files, Kind, RemotePath,
    files::{is_there, kind, on_net},
    safe_name,
    session::{aside, net},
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
            match clean(&files.sftp, &left).await {
                // It cannot be done, now or later.
                Ok(()) | Err(FileError::Refused(_) | FileError::Denied) => self.forget(&left),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

async fn clean(sftp: &SftpSession, left: &Left) -> Result<(), FileError> {
    let gone = |done: Result<(), SftpError>| match done.map_err(FileError::from) {
        Err(FileError::NotFound) => Ok(()),
        done => done,
    };
    match left {
        Left::Here(path) => {
            delete_here(path.clone()).await;
            Ok(())
        }
        Left::Part(path) => gone(sftp.remove_file(path.as_bytes()).await),
        Left::Old { aside, place } => {
            if is_there(sftp, place).await? {
                gone(sftp.remove_file(aside.as_bytes()).await)
            } else {
                gone(sftp.rename(aside.as_bytes(), place.as_bytes()).await)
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
    let (sftp, told) = (files.sftp.clone(), told.clone());
    let (from, to) = (from.to_owned(), to.clone());
    on_net(async move { send(&sftp, &from, to, clash, &told).await })
}

/// From a server into a folder here, under a name that Windows can take.
pub fn download(
    files: &Files,
    from: &RemotePath,
    folder: &Path,
    clash: Clash,
    told: &Arc<Progress>,
) -> impl Future<Output = Result<Outcome, FileError>> + Send + use<> {
    let (sftp, told) = (files.sftp.clone(), told.clone());
    let to = folder.join(safe_name(from.name().unwrap_or_default()));
    let from = from.clone();
    on_net(async move { fetch(&sftp, &from, to, clash, &told).await })
}

/// The same under a name that somebody has made safe already.
pub(crate) fn download_to(
    files: &Files,
    from: &RemotePath,
    to: PathBuf,
    clash: Clash,
    told: &Arc<Progress>,
) -> impl Future<Output = Result<Outcome, FileError>> + Send + use<> {
    let (sftp, told, from) = (files.sftp.clone(), told.clone(), from.clone());
    on_net(async move { fetch(&sftp, &from, to, clash, &told).await })
}

async fn send(
    sftp: &Arc<SftpSession>,
    from: &Path,
    to: RemotePath,
    clash: Clash,
    told: &Arc<Progress>,
) -> Result<Outcome, FileError> {
    let about = tokio::fs::metadata(from).await.map_err(here)?;
    if about.is_dir() {
        return Err(FileError::Io("This is a folder".to_owned()));
    }
    let mut source = tokio::fs::File::open(from).await.map_err(here)?;
    let old = there(sftp, &to).await?;
    if let Some((_, old)) = &old {
        let clashing = Clashing {
            old: side(old),
            new: local_side(&about),
        };
        match clash {
            Clash::Ask => {
                may_replace(kind(old))?;
                return Ok(Outcome::Clashes(clashing));
            }
            Clash::Skip => return Ok(Outcome::Skipped),
            Clash::Replace => may_replace(kind(old))?,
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

    let part = Part::beside(sftp, &to, told);
    let mode = old.as_ref().and_then(|old| old.permissions);
    let attributes = FileAttributes {
        permissions: mode.map(|mode| mode & 0o7777),
        ..FileAttributes::empty()
    };
    let sending = async {
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
        let path = part.path.as_bytes();
        let opened = sftp.open_with_flags_and_attributes(path, flags, attributes.clone());
        let mut target = opened.await?;
        copy(&mut source, &mut target, told, here, far).await?;
        // Only now the server has confirmed every piece.
        target.close().await.map_err(far)?;
        if attributes.permissions.is_some() {
            // The mask of the server may have taken some away. Not everyone may set them.
            let _ = sftp.set_metadata(path, attributes.clone()).await;
        }
        match (clash, old.is_some()) {
            (_, true) => replace(sftp, &part.path, &to, told).await,
            (Clash::KeepBoth, _) => {
                for number in 1.. {
                    match place(sftp, &part.path, &numbered(&to, number)).await {
                        Err(FileError::Exists) => {}
                        done => return done,
                    }
                }
                Ok(())
            }
            _ => place(sftp, &part.path, &to).await,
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
    sftp: &SftpSession,
    path: &RemotePath,
) -> Result<Option<(RemotePath, FileAttributes)>, FileError> {
    if !is_there(sftp, path).await? {
        return Ok(None);
    }
    let about = sftp.metadata(path.as_bytes()).await?;
    let place = sftp.canonicalize(path.as_bytes()).await?;
    Ok(Some((RemotePath::new(place.into_bytes()), about)))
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
async fn place(sftp: &SftpSession, part: &RemotePath, to: &RemotePath) -> Result<(), FileError> {
    if is_there(sftp, to).await? {
        return Err(FileError::Exists);
    }
    match sftp.rename(part.as_bytes(), to.as_bytes()).await {
        Ok(()) => Ok(()),
        // Somebody was faster.
        Err(_) if is_there(sftp, to).await? => Err(FileError::Exists),
        Err(error) => Err(error.into()),
    }
}

/// A name that is taken. There is always a whole file, or one that comes back.
async fn replace(
    sftp: &Arc<SftpSession>,
    part: &RemotePath,
    to: &RemotePath,
    told: &Arc<Progress>,
) -> Result<(), FileError> {
    if sftp.posix_rename(part.as_bytes(), to.as_bytes()).await? {
        return Ok(());
    }
    let (sftp, part, place, told) = (sftp.clone(), part.clone(), to.clone(), told.clone());
    // Goes on when nobody waits any more: between the two names there is no file.
    let swapping = tokio::spawn(async move {
        let aside = temporary(&place, "old");
        let left = Left::Old {
            aside: aside.clone(),
            place: place.clone(),
        };
        told.left().push(left.clone());
        let swapped = async {
            sftp.rename(place.as_bytes(), aside.as_bytes()).await?;
            sftp.rename(part.as_bytes(), place.as_bytes()).await
        };
        let swapped = swapped.await.map_err(FileError::from);
        // Either the new one is there, or the old one comes back.
        if clean(&sftp, &left).await.is_ok() {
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
    sftp: Arc<SftpSession>,
    path: RemotePath,
    told: Arc<Progress>,
    is_needed: bool,
}

impl Part {
    fn beside(sftp: &Arc<SftpSession>, to: &RemotePath, told: &Arc<Progress>) -> Self {
        let path = temporary(to, "part");
        told.left().push(Left::Part(path.clone()));
        Self {
            sftp: sftp.clone(),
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
        let (sftp, told) = (self.sftp.clone(), self.told.clone());
        let left = Left::Part(self.path.clone());
        async move {
            if clean(&sftp, &left).await.is_ok() {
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
    sftp: &Arc<SftpSession>,
    from: &RemotePath,
    to: PathBuf,
    clash: Clash,
    told: &Arc<Progress>,
) -> Result<Outcome, FileError> {
    let about = sftp.metadata(from.as_bytes()).await?;
    match kind(&about) {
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
    told.total.store(about.len(), Ordering::Relaxed);

    let mut source = sftp.open(from.as_bytes()).await?;
    let part = LocalPart::beside(&to, told);
    let fetching = async {
        let mut options = tokio::fs::OpenOptions::new();
        let opened = options.write(true).create_new(true).open(&part.path);
        let mut target = opened.await.map_err(here)?;
        copy(&mut source, &mut target, told, far, here).await?;
        if told.done() < about.len() {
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

async fn copy(
    from: &mut (impl AsyncRead + Unpin),
    to: &mut (impl AsyncWrite + Unpin),
    told: &Progress,
    not_read: fn(io::Error) -> FileError,
    not_written: fn(io::Error) -> FileError,
) -> Result<(), FileError> {
    let mut piece = vec![0; PIECE];
    loop {
        let size = from.read(&mut piece).await.map_err(not_read)?;
        if size == 0 {
            return Ok(());
        }
        to.write_all(&piece[..size]).await.map_err(not_written)?;
        told.done.fetch_add(size as u64, Ordering::Relaxed);
    }
}

fn side(about: &FileAttributes) -> Side {
    Side {
        size: about.len(),
        modified: about.mtime,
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

/// The library packs the errors of the server into those of files.
fn far(error: io::Error) -> FileError {
    let inner = error.get_ref();
    match inner.and_then(|inner| inner.downcast_ref::<SftpError>()) {
        Some(error) => error.clone().into(),
        None => FileError::Refused(crate::shown(error.to_string().as_bytes())),
    }
}
