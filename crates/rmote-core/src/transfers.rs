//! The queue of what goes to and from one server. It outlives a lost connection.

use std::{
    collections::HashSet,
    future::Future,
    mem,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use tokio::{
    sync::{Notify, Semaphore, mpsc, watch},
    time::{sleep, timeout},
};

use crate::{
    Clash, Clashing, FileError, Files, Kind, Outcome, Progress, Raised, RemotePath,
    files::{self, items},
    ftp::Ftp,
    raise, safe_name,
    session::{Aborted, Server, aside, net},
    shown,
    storage::Storage,
    transfer::{download_to, here, numbered_here, upload},
};

/// Transfers that run at the same time.
const AT_ONCE: usize = 2;
/// Between two looks at the queue.
const PAUSE: Duration = Duration::from_millis(100);
/// The speed is that of so long.
const LATELY: Duration = Duration::from_secs(2);
/// So long may it take to clean up in the end.
const TIDYING: Duration = Duration::from_secs(3);
/// After so many it leaves behind what it cannot reach.
const REFUSALS: u32 = 3;
/// So many times longer than elsewhere may an answer take. Pieces are asked for many at a time, and
/// on a slow line the last of them comes late. A line that is dead shows long before.
const PATIENCE: u32 = 20;
/// How often a transfer begins again while the connection itself is fine.
const TRIES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub id: u64,
    pub direction: Direction,
    pub name: String,
    /// The folder on the server where it comes from or goes to.
    pub there: RemotePath,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Waits,
    Runs {
        done: u64,
        total: u64,
        per_second: u64,
    },
    /// Goes on with [`Transfers::answer`].
    Asks {
        name: String,
        clashing: Clashing,
    },
    Done {
        /// Links to folders, and what the user passed over.
        skipped: u32,
    },
    Failed(String),
    Cancelled,
}

impl State {
    pub fn is_over(&self) -> bool {
        matches!(self, Self::Done { .. } | Self::Failed(_) | Self::Cancelled)
    }
}

/// Everything stops when it is dropped.
pub struct Transfers {
    shared: Arc<Shared>,
    changes: Receiver<Vec<Transfer>>,
    _reporter: Option<Aborted<()>>,
}

pub(crate) struct Shared {
    jobs: Mutex<Vec<Job>>,
    next: AtomicU64,
    changed: Notify,
    slots: Semaphore,
    line: watch::Sender<Option<Line>>,
    /// All transfers use one channel, as long as there are any.
    /// One more for root.
    channels: tokio::sync::Mutex<Vec<Open>>,
    wait: Duration,
    answer: Duration,
    /// Whatever may still have to be cleaned up.
    told: Mutex<Vec<Weak<Progress>>>,
    is_closed: AtomicBool,
}

/// The connection of now.
#[derive(Clone)]
pub(crate) enum Line {
    /// Whoever closes it must be able to, also while files are on their way.
    Ssh(Weak<Server>),
    Ftp(Ftp),
}

impl Line {
    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ssh(one), Self::Ssh(other)) => one.ptr_eq(other),
            (Self::Ftp(one), Self::Ftp(other)) => one.is_same(other),
            _ => false,
        }
    }

    fn is_closed(&self) -> bool {
        match self {
            Self::Ssh(server) => server.upgrade().is_none_or(|server| server.is_closed()),
            Self::Ftp(ftp) => ftp.is_closed(),
        }
    }

    fn files(&self, storage: Arc<Storage>) -> Files {
        match self {
            Self::Ssh(server) => Files::new(storage, server.clone()),
            Self::Ftp(_) => Files::alone(storage),
        }
    }
}

struct Open {
    line: Line,
    raised: Option<Raised>,
    storage: Weak<Storage>,
}

fn is_same(one: Option<&Raised>, other: Option<&Raised>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => one.is_same(other),
        (None, None) => true,
        _ => false,
    }
}

/// What came with one order. One answer can be for all of it.
type Batch = watch::Sender<Option<Clash>>;

struct Job {
    about: Transfer,
    control: Arc<Control>,
    answers: mpsc::UnboundedSender<Clash>,
    batch: Arc<Batch>,
    /// How much was there at which time.
    lately: Vec<(Instant, u64)>,
    _task: Option<Aborted<()>>,
}

#[derive(Default)]
struct Control {
    cancel: Notify,
    again: Notify,
    told: Arc<Progress>,
    /// Bytes of the files that are there already.
    before: AtomicU64,
    total: AtomicU64,
}

#[derive(Clone)]
enum What {
    Up { from: PathBuf, to: RemotePath },
    Down { from: RemotePath, to: PathBuf },
}

enum Step {
    FolderThere(RemotePath),
    FolderHere(PathBuf),
    Up {
        from: PathBuf,
        to: RemotePath,
        size: u64,
    },
    Down {
        from: RemotePath,
        to: PathBuf,
        size: u64,
    },
}

#[derive(Default)]
struct Plan {
    steps: Vec<Step>,
    next: usize,
    skipped: u32,
    /// For the next step only, until that is over.
    answer: Option<Clash>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Transfers {
    pub(crate) fn new(wait: Duration, answer: Duration) -> Self {
        let shared = Arc::new(Shared {
            jobs: Mutex::default(),
            next: AtomicU64::new(1),
            changed: Notify::new(),
            slots: Semaphore::new(AT_ONCE),
            line: watch::channel(None).0,
            channels: tokio::sync::Mutex::default(),
            wait,
            answer,
            told: Mutex::default(),
            is_closed: AtomicBool::new(false),
        });
        let (told, changes) = async_channel::bounded(1);
        let reporter = net().map(|net| Aborted(net.spawn(report(shared.clone(), told))));
        Self {
            shared,
            changes,
            _reporter: reporter,
        }
    }

    pub(crate) fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }

    /// Files and whole folders from here into a folder of the server.
    /// As root with `raised`.
    pub fn upload(&self, from: Vec<PathBuf>, folder: &RemotePath, raised: Option<&Raised>) {
        let wanted = from.into_iter().filter_map(|from| {
            // A whole disk has no name.
            let name = from.file_name()?.to_string_lossy().into_owned();
            let to = folder.join(name.as_bytes());
            Some((name, What::Up { from, to }))
        });
        self.add(Direction::Up, folder, wanted.collect(), raised);
    }

    /// Files and whole folders from one folder of the server into one here.
    /// As root with `raised`.
    pub fn download(&self, from: Vec<RemotePath>, folder: &Path, raised: Option<&Raised>) {
        let there = from.first().and_then(RemotePath::parent);
        let mut names = Names::default();
        let wanted = from.into_iter().filter_map(|from| {
            let name = from.name()?;
            let to = names.place(folder, name);
            Some((shown(name), What::Down { from, to }))
        });
        let wanted = wanted.collect();
        let there = there.unwrap_or_else(|| RemotePath::new("/"));
        self.add(Direction::Down, &there, wanted, raised);
    }

    fn add(
        &self,
        direction: Direction,
        there: &RemotePath,
        wanted: Vec<(String, What)>,
        raised: Option<&Raised>,
    ) {
        if self.shared.is_closed.load(Ordering::SeqCst) {
            return;
        }
        let batch = Arc::new(watch::channel(None).0);
        for (name, what) in wanted {
            let id = self.shared.next.fetch_add(1, Ordering::Relaxed);
            let control = Arc::new(Control::default());
            lock(&self.shared.told).push(Arc::downgrade(&control.told));
            let (answers, answered) = mpsc::unbounded_channel();
            let worker = Worker {
                id,
                what,
                raised: raised.cloned(),
                shared: self.shared.clone(),
                control: control.clone(),
                answered,
                batch: batch.clone(),
                plan: None,
            };
            let mut jobs = lock(&self.shared.jobs);
            jobs.push(Job {
                about: Transfer {
                    id,
                    direction,
                    name,
                    there: there.clone(),
                    state: State::Waits,
                },
                control,
                answers,
                batch: batch.clone(),
                lately: Vec::new(),
                _task: net().map(|net| Aborted(net.spawn(worker.live()))),
            });
        }
        self.shared.changed.notify_one();
    }

    fn with(&self, id: u64, act: impl FnOnce(&Job)) {
        let jobs = lock(&self.shared.jobs);
        if let Some(job) = jobs.iter().find(|job| job.about.id == id) {
            act(job);
        }
    }

    /// `for_all` is for everything that was ordered together with it.
    pub fn answer(&self, id: u64, clash: Clash, for_all: bool) {
        self.with(id, |job| {
            if !matches!(job.about.state, State::Asks { .. }) {
                return;
            }
            if for_all {
                job.batch.send_replace(Some(clash));
            }
            let _ = job.answers.send(clash);
        });
    }

    pub fn cancel(&self, id: u64) {
        self.with(id, |job| {
            if !job.about.state.is_over() {
                job.control.cancel.notify_one();
            }
        });
    }

    /// Goes on where it failed.
    pub fn again(&self, id: u64) {
        self.with(id, |job| {
            if matches!(job.about.state, State::Failed(_) | State::Cancelled) {
                job.control.again.notify_one();
            }
        });
    }

    pub fn clear_ended(&self) {
        lock(&self.shared.jobs).retain(|job| !job.about.state.is_over());
        self.shared.changed.notify_one();
    }

    /// The whole queue, whenever something is different. One listener gets each of them.
    pub fn changes(&self) -> Receiver<Vec<Transfer>> {
        self.changes.clone()
    }

    /// Ends when nothing half finished lies around any more, or cannot be deleted.
    pub fn stop(&self) -> impl Future<Output = ()> + Send + use<> {
        let shared = self.shared.clone();
        async move {
            if let Some(net) = net() {
                let _ = net.spawn(async move { shared.stop().await }).await;
            }
        }
    }
}

impl Drop for Transfers {
    fn drop(&mut self) {
        // The tasks hold what they are part of.
        let jobs = mem::take(&mut *lock(&self.shared.jobs));
        drop(jobs);
    }
}

impl Shared {
    pub(crate) fn has_line(&self, line: Option<Line>) {
        self.line.send_replace(line);
    }

    pub(crate) async fn stop(&self) {
        self.is_closed.store(true, Ordering::SeqCst);
        let jobs = mem::take(&mut *lock(&self.jobs));
        drop(jobs);
        self.changed.notify_one();
        let tidy = async {
            // The tasks end first.
            tokio::task::yield_now().await;
            loop {
                let told = lock(&self.told).clone();
                let mut told = told.iter().filter_map(Weak::upgrade);
                if told.all(|told| told.is_clean()) {
                    return;
                }
                sleep(Duration::from_millis(10)).await;
            }
        };
        let _ = timeout(TIDYING, tidy).await;
    }

    /// Waits for a connection if there is none.
    async fn files(&self, raised: Option<&Raised>) -> Result<Files, FileError> {
        let mut line = self.line.subscribe();
        loop {
            let now = match line.wait_for(Option::is_some).await {
                Ok(now) => now.clone(),
                Err(_) => return Err(FileError::Lost),
            };
            let Some(now) = now else { continue };
            let mut channels = self.channels.lock().await;
            // An old one would keep a connection that is gone.
            channels.retain(|one| one.line.is_same(&now) && one.storage.strong_count() > 0);
            let known = channels
                .iter()
                .find(|one| is_same(one.raised.as_ref(), raised));
            if let Some(storage) = known.and_then(|one| one.storage.upgrade()) {
                let files = now.files(storage);
                return Ok(match raised {
                    Some(raised) => files.by(raised.clone()),
                    None => files,
                });
            }
            let opened = match &now {
                Line::Ssh(server) => match server.upgrade() {
                    Some(server) => {
                        let answer = self.answer * PATIENCE;
                        match raised.cloned() {
                            Some(raised) => raise::open(server, raised, answer)
                                .await
                                .map_err(Into::into),
                            None => files::open(server, self.wait, answer).await,
                        }
                    }
                    None => Err(FileError::Lost),
                },
                Line::Ftp(ftp) if ftp.is_closed() => Err(FileError::Lost),
                Line::Ftp(ftp) => Ok(Files::alone(Arc::new(Storage::Ftp(ftp.clone())))),
            };
            match opened {
                Ok(files) => {
                    channels.push(Open {
                        line: now,
                        raised: raised.cloned(),
                        storage: Arc::downgrade(&files.storage),
                    });
                    return Ok(files);
                }
                // The next connection will do.
                Err(FileError::Lost) => {
                    drop(channels);
                    sleep(PAUSE).await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn set(&self, id: u64, state: State) {
        let mut jobs = lock(&self.jobs);
        if let Some(job) = jobs.iter_mut().find(|job| job.about.id == id) {
            job.lately.clear();
            job.about.state = state;
        }
        drop(jobs);
        self.changed.notify_one();
    }

    /// The queue as it is now, and whether it changes by itself.
    fn look(&self) -> (Vec<Transfer>, bool) {
        let (now, mut is_moving) = (Instant::now(), false);
        let mut jobs = lock(&self.jobs);
        let seen = jobs.iter_mut().map(|job| {
            if let State::Runs { .. } = job.about.state {
                is_moving = true;
                let control = &job.control;
                let before = control.before.load(Ordering::Relaxed);
                let done = before + control.told.done();
                job.lately
                    .retain(|(time, _)| now.duration_since(*time) < LATELY);
                job.lately.push((now, done));
                let (time, first) = job.lately[0];
                let since = now.duration_since(time).as_secs_f64();
                let bytes = done.saturating_sub(first) as f64;
                job.about.state = State::Runs {
                    done,
                    total: control.total.load(Ordering::Relaxed).max(done),
                    per_second: if since > 0.0 {
                        (bytes / since) as u64
                    } else {
                        0
                    },
                };
            }
            job.about.clone()
        });
        (seen.collect(), is_moving)
    }
}

async fn report(shared: Arc<Shared>, told: Sender<Vec<Transfer>>) {
    let mut last = Vec::new();
    loop {
        let (now, is_moving) = shared.look();
        if now != last {
            last.clone_from(&now);
            // Nobody needs an old one.
            if told.force_send(now).is_err() {
                return;
            }
        }
        sleep(PAUSE).await;
        if !is_moving {
            shared.changed.notified().await;
        }
    }
}

/// Names in one folder here. Windows takes `README` and `readme` for the same.
#[derive(Default)]
struct Names(HashSet<String>);

impl Names {
    fn place(&mut self, folder: &Path, name: &[u8]) -> PathBuf {
        let wanted = folder.join(safe_name(name));
        let mut number = 1;
        loop {
            let place = numbered_here(&wanted, number);
            let name = place.file_name().unwrap_or_default().to_string_lossy();
            if self.0.insert(name.to_lowercase()) {
                return place;
            }
            number += 1;
        }
    }
}

struct Worker {
    id: u64,
    what: What,
    raised: Option<Raised>,
    shared: Arc<Shared>,
    control: Arc<Control>,
    answered: mpsc::UnboundedReceiver<Clash>,
    batch: Arc<Batch>,
    plan: Option<Plan>,
}

impl Worker {
    async fn live(mut self) {
        let control = self.control.clone();
        loop {
            let end = tokio::select! {
                end = self.work() => match end {
                    Ok(skipped) => State::Done { skipped },
                    Err(error) => State::Failed(error),
                },
                () = control.cancel.notified() => State::Cancelled,
            };
            let is_done = matches!(end, State::Done { .. });
            self.shared.set(self.id, end);
            if is_done {
                return;
            }
            tokio::select! {
                () = self.tidy() => {}
                () = control.again.notified() => {}
            }
        }
    }

    /// What was left behind without a connection goes with the next one. Never ends.
    async fn tidy(&self) {
        let mut refusals = 0;
        // Every try of root is written down there, and may lock the user out.
        while refusals < REFUSALS {
            sleep(TIDYING).await;
            if self.control.told.is_clean() {
                break;
            }
            match self.shared.files(self.raised.as_ref()).await {
                Ok(files) => {
                    let _ = self.control.told.clean(&files).await;
                }
                Err(FileError::Lost) => {}
                Err(_) => refusals += 1,
            }
        }
        std::future::pending().await
    }

    async fn work(&mut self) -> Result<u32, String> {
        let shared = self.shared.clone();
        let mut losses = 0;
        loop {
            shared.set(self.id, State::Waits);
            let Ok(slot) = shared.slots.acquire().await else {
                return Err(FileError::Lost.to_string());
            };
            let files = shared.files(self.raised.as_ref()).await;
            let files = files.map_err(|error| error.to_string())?;
            let before = self.position();
            match self.go(&files).await {
                Ok(None) => {
                    return Ok(self.plan.as_ref().map_or(0, |plan| plan.skipped));
                }
                Ok(Some((name, clashing))) => {
                    // Others need not wait for the user.
                    drop((files, slot));
                    let answer = self.ask(name, clashing).await;
                    if let Some(plan) = &mut self.plan {
                        plan.answer = Some(answer);
                    }
                }
                Err((_, FileError::Lost)) => {
                    drop(files);
                    // The connection may be fine, and only this channel ends every time.
                    let is_fine = shared
                        .line
                        .borrow()
                        .as_ref()
                        .is_some_and(|line| !line.is_closed());
                    losses = if is_fine && self.position() == before {
                        losses + 1
                    } else {
                        0
                    };
                    if losses == TRIES {
                        return Err("The server ends every transfer".to_owned());
                    }
                    shared.set(self.id, State::Waits);
                    sleep(PAUSE * 5).await;
                }
                Err((Some(name), error)) => return Err(format!("{name}: {error}")),
                Err((None, error)) => return Err(error.to_string()),
            }
        }
    }

    fn position(&self) -> usize {
        self.plan.as_ref().map_or(0, |plan| plan.next)
    }

    async fn ask(&mut self, name: String, clashing: Clashing) -> Clash {
        while self.answered.try_recv().is_ok() {}
        let mut batch = self.batch.subscribe();
        if let Some(clash) = *batch.borrow_and_update() {
            return clash;
        }
        self.shared.set(self.id, State::Asks { name, clashing });
        tokio::select! {
            Some(clash) = self.answered.recv() => clash,
            Ok(()) = batch.changed() => batch.borrow().unwrap_or(Clash::Skip),
            else => Clash::Skip,
        }
    }

    /// Until the end, or until there is a question. An error comes with the name of the file, if it
    /// is not the only one.
    async fn go(
        &mut self,
        files: &Files,
    ) -> Result<Option<(String, Clashing)>, (Option<String>, FileError)> {
        let control = self.control.clone();
        let runs = State::Runs {
            done: 0,
            total: 0,
            per_second: 0,
        };
        self.shared.set(self.id, runs);
        control
            .told
            .clean(files)
            .await
            .map_err(|error| (None, error))?;
        if self.plan.is_none() {
            let plan = match &self.what {
                What::Up { from, to } => plan_up(from.clone(), to.clone()).await,
                What::Down { from, to } => plan_down(files, from.clone(), to.clone()).await,
            };
            self.plan = Some(plan.map_err(|error| (None, error))?);
        }
        let Some(plan) = &mut self.plan else {
            return Ok(None);
        };
        let sizes = plan.steps.iter().map(Step::size);
        control.total.store(sizes.sum(), Ordering::Relaxed);
        let is_folder = plan.steps.len() > 1;
        while let Some(step) = plan.steps.get(plan.next) {
            let policy = *self.batch.borrow();
            let clash = plan.answer.or(policy).unwrap_or(Clash::Ask);
            let outcome = step.take(files, clash, &control.told).await;
            // Lost on the way, it goes on with the same answer.
            if !matches!(outcome, Err(FileError::Lost)) {
                plan.answer = None;
            }
            match outcome {
                Ok(Outcome::Done) => {}
                Ok(Outcome::Skipped) => plan.skipped += 1,
                Ok(Outcome::Clashes(clashing)) => {
                    return Ok(Some((step.name(&self.what), clashing)));
                }
                Err(error) => return Err((is_folder.then(|| step.name(&self.what)), error)),
            }
            let size = step.size();
            plan.next += 1;
            control.told.rewind();
            control.before.fetch_add(size, Ordering::Relaxed);
        }
        Ok(None)
    }
}

impl Step {
    fn size(&self) -> u64 {
        match self {
            Self::FolderThere(_) | Self::FolderHere(_) => 0,
            Self::Up { size, .. } | Self::Down { size, .. } => *size,
        }
    }

    /// From the folder that was ordered on, because many files may have the same name.
    fn name(&self, what: &What) -> String {
        let (What::Up { to: there, .. } | What::Down { from: there, .. }) = what;
        match self {
            Self::FolderThere(path) | Self::Up { to: path, .. } | Self::Down { from: path, .. } => {
                let above = there.parent().map_or(0, |above| above.as_bytes().len());
                let below = path.as_bytes().get(above..).unwrap_or_default();
                shown(below.strip_prefix(b"/").unwrap_or(below))
            }
            Self::FolderHere(path) => {
                let above = match what {
                    What::Down { to, .. } => to.parent(),
                    What::Up { .. } => None,
                };
                let below = above.and_then(|above| path.strip_prefix(above).ok());
                let below = below.unwrap_or(path).to_string_lossy();
                below.replace('\\', "/")
            }
        }
    }

    async fn take(
        &self,
        files: &Files,
        clash: Clash,
        told: &Arc<Progress>,
    ) -> Result<Outcome, FileError> {
        let taken = || FileError::Io("There is a file with the name of a folder".to_owned());
        match self {
            // What is in it already stays there.
            Self::FolderThere(path) => match files.storage.make_folder(path).await {
                Err(FileError::Exists) => match files.storage.about(path).await?.kind {
                    Kind::Folder => Ok(Outcome::Done),
                    _ => Err(taken()),
                },
                made => {
                    made?;
                    files.give(path).await;
                    Ok(Outcome::Done)
                }
            },
            Self::FolderHere(path) => match tokio::fs::create_dir(path).await {
                Err(_)
                    if tokio::fs::metadata(path)
                        .await
                        .is_ok_and(|about| about.is_dir()) =>
                {
                    Ok(Outcome::Done)
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(taken()),
                made => made.map(|()| Outcome::Done).map_err(here),
            },
            Self::Up { from, to, .. } => upload(files, from, to, clash, told).await,
            Self::Down { from, to, .. } => download_to(files, from, to.clone(), clash, told).await,
        }
    }
}

/// Everything in the order in which it has to go.
async fn plan_up(from: PathBuf, to: RemotePath) -> Result<Plan, FileError> {
    let walking = aside(move || {
        let mut plan = Plan::default();
        let about = std::fs::metadata(&from)?;
        if !about.is_dir() {
            let size = about.len();
            plan.steps.push(Step::Up { from, to, size });
            return Ok(plan);
        }
        let mut folders = vec![(from, to)];
        while let Some((from, to)) = folders.pop() {
            for item in std::fs::read_dir(&from)? {
                let item = item?;
                let (path, itself) = (item.path(), item.file_type()?);
                let name = item.file_name();
                // Links may lead anywhere, also back up.
                let about = match std::fs::metadata(&path) {
                    Ok(about) if about.is_file() || itself.is_dir() => about,
                    _ => {
                        plan.skipped += 1;
                        continue;
                    }
                };
                let to = to.join(name.to_string_lossy().as_bytes());
                if about.is_dir() {
                    folders.push((path, to));
                } else {
                    let size = about.len();
                    plan.steps.push(Step::Up {
                        from: path,
                        to,
                        size,
                    });
                }
            }
            plan.steps.push(Step::FolderThere(to));
        }
        Ok(plan)
    });
    walking.await.map(folders_first).map_err(here)
}

async fn plan_down(files: &Files, from: RemotePath, to: PathBuf) -> Result<Plan, FileError> {
    let mut plan = Plan::default();
    let about = files.storage.about(&from).await?;
    if about.kind != Kind::Folder {
        let size = about.size;
        plan.steps.push(Step::Down { from, to, size });
        return Ok(plan);
    }
    let mut folders = vec![(from, to)];
    while let Some((from, to)) = folders.pop() {
        let mut names = Names::default();
        let mut inside = items(&files.storage, &from).await?;
        // Servers have no order. The same file has to get the same name every time.
        inside.sort_by(|one, other| one.name.cmp(&other.name));
        for item in inside {
            let path = from.join(&item.name);
            let size = match item.kind {
                Kind::Folder => {
                    let to = names.place(&to, &item.name);
                    folders.push((path, to));
                    continue;
                }
                Kind::File => Some(item.size),
                Kind::Link => {
                    let target = files.storage.about(&path).await.ok();
                    let target = target.filter(|target| target.kind == Kind::File);
                    target.map(|target| target.size)
                }
                Kind::Other => None,
            };
            match size {
                Some(size) => {
                    let to = names.place(&to, &item.name);
                    plan.steps.push(Step::Down {
                        from: path,
                        to,
                        size,
                    });
                }
                None => plan.skipped += 1,
            }
        }
        plan.steps.push(Step::FolderHere(to));
    }
    Ok(folders_first(plan))
}

/// A folder is noted before those in it, so it is enough to put the files behind them all.
fn folders_first(mut plan: Plan) -> Plan {
    let is_file = |step: &Step| matches!(step, Step::Up { .. } | Step::Down { .. });
    plan.steps.sort_by_key(is_file);
    plan
}
