//! Keeps the commands of each server, for all of its tabs together.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use rmote_core::{Done, History, Store, StoreError};

/// Whoever types quickly does not keep the disk busy.
const WAIT: Duration = Duration::from_secs(2);

/// Whose commands they are.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Whose {
    /// Its number in the list.
    Server(u64),
    /// A shell on this computer.
    Local(String),
}

impl Whose {
    fn file(&self) -> String {
        match self {
            Self::Server(id) => format!("{id}.json"),
            Self::Local(name) => {
                let is_plain = |letter: char| letter.is_alphanumeric() || "-_.".contains(letter);
                let name = name.chars().map(|it| if is_plain(it) { it } else { '-' });
                format!("local-{}.json", name.collect::<String>().to_lowercase())
            }
        }
    }
}

enum Change {
    Add(Done),
    Forget(String),
    ForgetAll,
}

impl Change {
    fn apply(self, history: &mut History) {
        match self {
            Self::Add(done) => history.add(done),
            Self::Forget(command) => history.forget(&command),
            Self::ForgetAll => *history = History::default(),
        }
    }
}

struct Writer {
    store: Store<History>,
    waiting: Mutex<Vec<Change>>,
    /// Is held as long as something is on its way to the disk.
    turn: Mutex<()>,
}

impl Writer {
    fn add(&self, change: Change) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.push(change);
    }

    fn is_done(&self) -> bool {
        let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.is_empty()
    }

    /// Waits for the disk. `None` when there was nothing to write.
    fn write(&self) -> Option<Result<History, StoreError>> {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = std::mem::take(&mut *waiting);
        drop(waiting);
        if changes.is_empty() {
            return None;
        }
        Some(self.store.change(|history| {
            for change in changes {
                change.apply(history);
            }
        }))
    }
}

/// The commands of one server.
pub struct Remembered {
    history: History,
    /// `None` when they live only as long as their tab.
    writer: Option<Arc<Writer>>,
    writing: Option<Task<()>>,
}

impl Remembered {
    /// Of a server that is not in the list.
    pub fn for_now() -> Self {
        Self {
            history: History::default(),
            writer: None,
            writing: None,
        }
    }

    fn kept(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let writer = Arc::new(Writer {
            store: Store::new(path),
            waiting: Mutex::default(),
            turn: Mutex::default(),
        });
        let store = writer.store.clone();
        let read = cx.background_executor().spawn(async move { store.read() });
        let reading = cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok(mut history) => {
                        // Whatever was typed meanwhile comes after it.
                        for done in this.history.done() {
                            history.add(done.clone());
                        }
                        this.history = history;
                    }
                    Err(error) => this.go_without(&error),
                }
                this.writing = None;
                this.write_soon(cx);
                cx.notify();
            });
        });
        Self {
            history: History::default(),
            writer: Some(writer),
            writing: Some(reading),
        }
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// The file stays as it is: somebody else can read it, or repair it.
    fn go_without(&mut self, error: &StoreError) {
        tracing::warn!(%error, "the commands of a server are not remembered");
        self.writer = None;
    }

    pub fn add(&mut self, done: Done, cx: &mut Context<Self>) {
        self.change(|| Change::Add(done.clone()), cx);
    }

    pub fn forget(&mut self, command: &str, cx: &mut Context<Self>) {
        self.change(|| Change::Forget(command.to_owned()), cx);
    }

    pub fn forget_all(&mut self, cx: &mut Context<Self>) {
        self.change(|| Change::ForgetAll, cx);
    }

    fn change(&mut self, change: impl Fn() -> Change, cx: &mut Context<Self>) {
        change().apply(&mut self.history);
        if let Some(writer) = &self.writer {
            writer.add(change());
            self.write_soon(cx);
        }
        cx.notify();
    }

    fn write_soon(&mut self, cx: &mut Context<Self>) {
        let Some(writer) = self.writer.clone().filter(|writer| !writer.is_done()) else {
            return;
        };
        if self.writing.is_some() {
            return;
        }
        self.writing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WAIT).await;
            let one = writer.clone();
            let written = cx
                .background_executor()
                .spawn(async move { one.write() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.writing = None;
                match written {
                    // Another window may have added some. What still waits would be missing.
                    Some(Ok(history)) if writer.is_done() => this.history = history,
                    Some(Err(error)) => this.go_without(&error),
                    _ => {}
                }
                this.write_soon(cx);
                cx.notify();
            });
        }));
    }
}

/// All of them that were needed since the start.
struct Memory {
    folder: Option<PathBuf>,
    open: HashMap<Whose, Entity<Remembered>>,
}

impl Global for Memory {}

/// Before the first terminal. Without a folder nothing outlives the program.
pub fn begin(folder: Option<&Path>, cx: &mut App) {
    let folder = folder.map(|folder| folder.join("history"));
    if cx
        .try_global::<Memory>()
        .is_some_and(|it| it.folder == folder)
    {
        return;
    }
    let open = HashMap::new();
    cx.set_global(Memory { folder, open });
}

/// Reads them from the disk when nobody has asked for them yet.
pub fn of(whose: &Whose, cx: &mut App) -> Entity<Remembered> {
    if !cx.has_global::<Memory>() {
        begin(None, cx);
    }
    let memory = cx.global::<Memory>();
    if let Some(open) = memory.open.get(whose) {
        return open.clone();
    }
    let path = memory.folder.as_ref().map(|it| it.join(whose.file()));
    let remembered = cx.new(|cx| match path {
        Some(path) => Remembered::kept(path, cx),
        None => Remembered::for_now(),
    });
    let open = &mut cx.global_mut::<Memory>().open;
    open.insert(whose.clone(), remembered.clone());
    remembered
}

/// The server is no longer in the list.
pub fn remove(id: u64, cx: &mut App) {
    if !cx.has_global::<Memory>() {
        return;
    }
    let whose = Whose::Server(id);
    let memory = cx.global_mut::<Memory>();
    let path = memory.folder.as_ref().map(|it| it.join(whose.file()));
    let writer = memory.open.remove(&whose).and_then(|open| {
        open.update(cx, |open, _| {
            open.writing = None;
            open.history = History::default();
            open.writer.take()
        })
    });
    // Its tabs may still be open. What is typed there now leaves no file behind.
    let forgetful = cx.new(|_| Remembered::for_now());
    cx.global_mut::<Memory>().open.insert(whose, forgetful);
    let Some(path) = path else {
        return;
    };
    let removing = async move {
        // Something may still be on its way there.
        let _turn = writer
            .as_ref()
            .map(|writer| writer.turn.lock().unwrap_or_else(PoisonError::into_inner));
        delete(&path);
    };
    cx.background_executor().spawn(removing).detach();
}

fn delete(path: &Path) {
    for path in [path.to_owned(), path.with_extension("lock")] {
        match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(%error, "the commands of a removed server are still there");
            }
            _ => {}
        }
    }
}

/// How many commands of how many servers and systems are remembered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    pub commands: usize,
    pub places: usize,
}

/// Those that no terminal has asked for since the start.
fn closed_files(cx: &App) -> Option<(PathBuf, HashSet<String>)> {
    let memory = cx.try_global::<Memory>()?;
    let open = memory.open.iter();
    // A file that could not be read is nobody's.
    let read = open.filter(|(_, open)| open.read(cx).writer.is_some());
    let names = read.map(|(whose, _)| whose.file()).collect();
    Some((memory.folder.clone()?, names))
}

fn files_in(folder: &Path, open: &HashSet<String>) -> Vec<PathBuf> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let files = files.map(|file| file.path()).filter(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        path.extension().is_some_and(|end| end == "json") && !open.contains(&*name)
    });
    files.collect()
}

pub fn count(cx: &App) -> Task<Count> {
    let mut count = Count::default();
    if let Some(memory) = cx.try_global::<Memory>() {
        let open = memory.open.values();
        for one in open.map(|open| open.read(cx).history.done().len()) {
            count.commands += one;
            count.places += usize::from(one > 0);
        }
    }
    let closed = closed_files(cx);
    cx.background_executor().spawn(async move {
        let files = closed.map(|(folder, open)| files_in(&folder, &open));
        for file in files.unwrap_or_default() {
            let read = Store::<History>::new(file).read();
            // Whatever is in a file that nobody can read is there all the same.
            let one = read.map_or(1, |history| history.done().len());
            count.commands += one;
            count.places += usize::from(one > 0);
        }
        count
    })
}

/// Everything, of all servers. It is gone from the disk when the task is done.
pub fn clear(cx: &mut App) -> Task<()> {
    let closed = closed_files(cx);
    let open: Vec<_> = cx
        .try_global::<Memory>()
        .map(|memory| memory.open.values().cloned().collect())
        .unwrap_or_default();
    let mut writers = Vec::new();
    for one in open {
        one.update(cx, |one, cx| {
            one.forget_all(cx);
            writers.extend(one.writer.clone());
        });
    }
    cx.background_executor().spawn(async move {
        for writer in writers {
            if let Some(Err(error)) = writer.write() {
                tracing::warn!(%error, "some commands are still remembered");
            }
        }
        let files = closed.map(|(folder, open)| files_in(&folder, &open));
        files
            .unwrap_or_default()
            .iter()
            .for_each(|file| delete(file));
    })
}

/// The program ends, so this waits for the disk.
pub fn write_now(cx: &App) {
    let Some(memory) = cx.try_global::<Memory>() else {
        return;
    };
    for open in memory.open.values() {
        if let Some(writer) = &open.read(cx).writer
            && let Some(Err(error)) = writer.write()
        {
            tracing::warn!(%error, "the last commands were not remembered");
        }
    }
}
