//! A server of FTP as a whole. A connection does one thing at a time, so there are several of them,
//! as many as are needed and the server allows.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};

use super::{
    line::{Dial, Line, Login, Secure, Stream, Trouble},
    list::Entry,
};
use crate::{FileError, Kind, RemotePath, Secret, storage::About};

/// Two files at once, one for looking around, and one to spare.
const MOST: usize = 4;
/// So long nobody asks whether a connection is there still.
const FRESH: Duration = Duration::from_secs(5);
/// So long one more than the last waits for work.
const SPARE: Duration = Duration::from_secs(60);

/// One after another. More are a circle.
const LINKS: usize = 10;

struct Inner {
    dial: Dial,
    user: String,
    secret: Secret,
    home: RemotePath,
    idle: Mutex<Vec<(Line, Instant)>>,
    room: Arc<Semaphore>,
    /// So many the server lets in.
    most: AtomicUsize,
    /// The password is wrong now. Many servers lock out whoever tries that again and again.
    is_shut: AtomicBool,
    /// Somebody has lost a connection.
    trouble: Notify,
    closing: watch::Sender<bool>,
}

/// Clones are the same server.
#[derive(Clone)]
pub(crate) struct Ftp(Arc<Inner>);

/// A connection that somebody works with. Without [`Lent::back`] it is closed, because nobody knows
/// what the server is about to say there.
struct Lent {
    line: Line,
    ftp: Ftp,
    room: OwnedSemaphorePermit,
}

impl Lent {
    fn back(self) {
        let Self { line, ftp, room } = self;
        if line.is_clean() {
            ftp.idle().push((line, Instant::now()));
        }
        drop(room);
    }

    /// A refusal is no harm for the connection.
    fn after<T>(self, done: Result<T, FileError>) -> Result<T, FileError> {
        match &done {
            Err(FileError::Lost | FileError::Io(_)) => self.ftp.0.trouble.notify_one(),
            _ => self.back(),
        }
        done.map_err(|error| match error {
            FileError::Unsupported => FileError::Refused("it does not know how".to_owned()),
            error => error,
        })
    }
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs().try_into().unwrap_or(0))
}

impl Ftp {
    /// `line` has signed in already.
    pub(crate) fn new(
        dial: Dial,
        user: String,
        secret: Secret,
        home: RemotePath,
        line: Line,
        closing: watch::Sender<bool>,
    ) -> Self {
        Self(Arc::new(Inner {
            dial,
            user,
            secret,
            home,
            idle: Mutex::new(vec![(line, Instant::now())]),
            room: Arc::new(Semaphore::new(MOST)),
            most: AtomicUsize::new(MOST),
            is_shut: AtomicBool::new(false),
            trouble: Notify::new(),
            closing,
        }))
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<(Line, Instant)>> {
        self.0.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn is_secret(&self) -> bool {
        self.0.dial.secure != Secure::No
    }

    pub(crate) fn is_closed(&self) -> bool {
        *self.0.closing.borrow()
    }

    /// Whoever waits for something here gets nothing.
    pub(crate) fn close(&self) {
        self.0.closing.send_replace(true);
        self.0.room.close();
        self.idle().clear();
    }

    async fn take(&self) -> Result<Lent, FileError> {
        self.lend().await.map_err(|trouble| {
            self.0.trouble.notify_one();
            match FileError::from(trouble) {
                FileError::Refused(why) => FileError::Refused(why),
                _ => FileError::Lost,
            }
        })
    }

    async fn lend(&self) -> Result<Lent, Trouble> {
        let inner = &self.0;
        loop {
            let room = inner.room.clone().acquire_owned().await;
            let room = room.map_err(|_| Trouble::Closed)?;
            let lent = |line, room| Lent {
                line,
                ftp: self.clone(),
                room,
            };
            loop {
                let idle = self.idle().pop();
                let Some((mut line, since)) = idle else {
                    break;
                };
                if since.elapsed() < FRESH || line.is_alive().await.is_ok() {
                    return Ok(lent(line, room));
                }
            }
            match self.one_more().await {
                Ok(line) => return Ok(lent(line, room)),
                // It has let the same user in before, so it does not want more of them now.
                Err(Trouble::Says(_)) if inner.most.load(Ordering::Relaxed) > 1 => {
                    inner.most.fetch_sub(1, Ordering::Relaxed);
                    // This room is gone for good.
                    room.forget();
                }
                Err(trouble) => return Err(trouble),
            }
        }
    }

    async fn one_more(&self) -> Result<Line, Trouble> {
        if self.0.is_shut.load(Ordering::Relaxed) {
            return Err(Trouble::Wrong);
        }
        let mut line = Line::open(&self.0.dial).await?;
        match line.login(&self.0.user, &self.0.secret).await? {
            Login::In => {}
            Login::Wrong(_) => {
                self.0.is_shut.store(true, Ordering::Relaxed);
                return Err(Trouble::Wrong);
            }
            Login::Full(why) | Login::No(why) => return Err(Trouble::Says(why)),
        }
        line.settle().await?;
        Ok(line)
    }

    /// How long it takes to answer. `None` when every connection has something to do, which shows
    /// as well that the server is there.
    pub(crate) async fn ping(&self) -> Result<Option<Duration>, Trouble> {
        {
            let mut idle = self.idle();
            let last = idle.len().saturating_sub(1);
            let mut ix = 0;
            idle.retain(|(_, since)| {
                ix += 1;
                ix > last || since.elapsed() < SPARE
            });
            let is_busy = self.0.room.available_permits() < self.0.most.load(Ordering::Relaxed);
            if idle.is_empty() && is_busy {
                return Ok(None);
            }
        }
        let mut is_second = false;
        loop {
            let mut lent = self.lend().await?;
            let start = Instant::now();
            match lent.line.is_alive().await {
                Ok(()) => {
                    let time = start.elapsed();
                    lent.back();
                    return Ok(Some(time));
                }
                Err(trouble) if is_second => return Err(trouble),
                // Many servers send away whoever is quiet for a while. A new one tells more.
                Err(_) => {
                    is_second = true;
                    self.idle().clear();
                }
            }
        }
    }

    pub(crate) async fn has_trouble(&self) {
        self.0.trouble.notified().await;
    }

    /// Without dots. Where links lead nobody tells.
    pub(crate) fn find(&self, path: &RemotePath) -> RemotePath {
        let text = path.as_bytes();
        let whole = if text.starts_with(b"/") {
            path.clone()
        } else {
            self.0.home.join(text)
        };
        let mut parts: Vec<&[u8]> = Vec::new();
        for part in whole.as_bytes().split(|byte| *byte == b'/') {
            match part {
                b"" | b"." => {}
                b".." => {
                    parts.pop();
                }
                part => parts.push(part),
            }
        }
        RemotePath::new([b"/", &*parts.join(&b"/"[..])].concat())
    }

    pub(crate) async fn list(&self, folder: &RemotePath) -> Result<Vec<Entry>, FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.list(folder, now()).await;
        lent.after(done)
    }

    pub(crate) async fn about(&self, path: &RemotePath) -> Result<About, FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.about(path, now()).await;
        lent.after(done)
    }

    pub(crate) async fn about_itself(&self, path: &RemotePath) -> Result<About, FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.about_itself(path, now()).await;
        lent.after(done)
    }

    pub(crate) async fn is_there(&self, path: &RemotePath) -> Result<bool, FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.is_there(path, now()).await;
        lent.after(done)
    }

    pub(crate) async fn links(&self, folder: &RemotePath) -> Result<Vec<Vec<u8>>, FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.links(folder, now()).await;
        lent.after(done)
    }

    pub(crate) async fn is_real_folder(&self, path: &RemotePath) -> Result<bool, FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.is_real_folder(path).await;
        lent.after(done)
    }

    async fn line_of(&self, path: &RemotePath) -> Result<Option<(RemotePath, About)>, FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.line_of(path, now()).await;
        lent.after(done)
    }

    /// Follows links by itself, because a new file would take the place of the link.
    pub(crate) async fn behind(&self, path: &RemotePath) -> Result<(RemotePath, About), FileError> {
        let mut path = self.find(path);
        let is_unclear = || {
            let why = "this is a link, and it does not tell clearly where that leads";
            FileError::Refused(why.to_owned())
        };
        let mut was_link = None;
        for _ in 0..LINKS {
            let Some((folder, about)) = self.line_of(&path).await? else {
                let about = self.about(&path).await?;
                return Ok((path, about));
            };
            if about.kind != Kind::Link {
                // Two ways to the same file have to agree.
                if let Some(link) = &was_link {
                    let seen = self.about(link).await?;
                    if (seen.kind, seen.size) != (about.kind, about.size) {
                        return Err(is_unclear());
                    }
                }
                return Ok((path, about));
            }
            let to = about.leads_to.ok_or_else(is_unclear)?;
            was_link.get_or_insert_with(|| path.clone());
            path = if to.starts_with(b"/") {
                self.find(&RemotePath::new(to))
            } else {
                self.find(&folder.join(&to))
            };
        }
        Err(is_unclear())
    }

    /// One command with one path.
    pub(crate) async fn order(&self, verb: &[u8], path: &RemotePath) -> Result<(), FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.order(verb, path).await;
        lent.after(done)
    }

    pub(crate) async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.rename(from, to).await;
        lent.after(done)
    }

    pub(crate) async fn set_mode(&self, path: &RemotePath, mode: u32) -> Result<(), FileError> {
        let mut lent = self.take().await?;
        let done = lent.line.set_mode(path, mode).await;
        lent.after(done)
    }

    pub(crate) async fn read(&self, path: &RemotePath) -> Result<Down, FileError> {
        let mut lent = self.take().await?;
        match lent.line.begin(b"RETR", Some(path.as_bytes())).await {
            Ok(Some(data)) => Ok(Down(Some((lent, data)))),
            Ok(None) => {
                lent.back();
                Ok(Down(None))
            }
            Err(error) => lent.after(Err(error)),
        }
    }

    pub(crate) async fn write(&self, path: &RemotePath) -> Result<Up, FileError> {
        let mut lent = self.take().await?;
        match lent.line.begin(b"STOR", Some(path.as_bytes())).await {
            Ok(Some(data)) => Ok(Up { lent, data }),
            // It cannot have what it was not given.
            Ok(None) => Err(FileError::Lost),
            Err(error) => lent.after(Err(error)),
        }
    }
}

/// A file on its way here.
pub(crate) struct Down(Option<(Lent, Stream)>);

impl Down {
    pub(crate) async fn read(&mut self, piece: &mut [u8]) -> Result<usize, FileError> {
        let Some((lent, data)) = &mut self.0 else {
            return Ok(0);
        };
        let done = lent.line.read(data, piece).await;
        if matches!(done, Ok(1..)) {
            return done;
        }
        let Some((lent, data)) = self.0.take() else {
            return done;
        };
        drop(data);
        lent.after(done)
    }
}

/// A file on its way there.
pub(crate) struct Up {
    lent: Lent,
    data: Stream,
}

impl Up {
    pub(crate) async fn write(&mut self, piece: &[u8]) -> Result<(), FileError> {
        self.lent.line.write(&mut self.data, piece).await
    }

    pub(crate) async fn finish(mut self) -> Result<(), FileError> {
        let done = self.lent.line.finish(self.data).await;
        self.lent.after(done)
    }
}
