//! The files of a server, in a channel of a connection that terminals use, too.

use std::{
    cmp::Ordering,
    collections::{BTreeSet, HashMap},
    future::Future,
    sync::{Arc, Weak},
    time::Duration,
};

use russh_sftp::{
    client::{Config, SftpSession, error::Error as SftpError},
    protocol::StatusCode,
};
use thiserror::Error;
use tokio::{sync::Mutex, task::JoinSet, time::timeout};

use crate::{
    Raised, RemotePath,
    file_work::{answer, quoted},
    remote,
    session::{Aborted, Server, aside, net},
    shown,
    storage::{About, Storage},
};

/// Questions that wait for an answer at the same time.
const AT_ONCE: usize = 32;
/// Nobody waits until more than this is counted.
const COUNTED: u64 = 100_000;
/// A longer list of users is not read.
const PEOPLE: u64 = 1024 * 1024;
/// A group of a company may name thousands of members.
const TOLD: usize = 256 * 1024;
/// So many numbers are asked about at once, and so long. Then they stay numbers.
const STRANGERS: usize = 100;
const ASKING: Duration = Duration::from_secs(3);
/// Nobody has so many folders inside each other.
const DEEPEST: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum FileError {
    #[error("This server does not offer files")]
    Unsupported,
    #[error("The connection is lost")]
    Lost,
    #[error("It is not there any more")]
    NotFound,
    #[error("The server does not permit it")]
    Denied,
    #[error("There is something with this name already")]
    Exists,
    /// In the words of the server.
    #[error("The server refuses: {0}")]
    Refused(String),
    /// On this computer, or on the way.
    #[error("{0}")]
    Io(String),
}

impl From<SftpError> for FileError {
    fn from(error: SftpError) -> Self {
        match error {
            SftpError::Status(status) => match status.status_code {
                StatusCode::NoSuchFile => Self::NotFound,
                StatusCode::PermissionDenied => Self::Denied,
                StatusCode::NoConnection | StatusCode::ConnectionLost => Self::Lost,
                _ => Self::Refused(crate::shown(status.error_message.as_bytes())),
            },
            SftpError::Timeout => Self::Io("The server did not answer in time".to_owned()),
            SftpError::Limited(reason) => Self::Refused(reason),
            // The library says so when the channel is gone, or when nobody can use it any more.
            SftpError::IO(_) | SftpError::UnexpectedPacket | SftpError::UnexpectedBehavior(_) => {
                Self::Lost
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
    Link,
    Other,
}

/// Something in a folder of a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: Vec<u8>,
    pub kind: Kind,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: Option<u32>,
    /// Only a link can say yes.
    pub leads_to_folder: bool,
    /// Who may do what, without the kind.
    pub mode: Option<u32>,
    /// The number, when the server knows no name for it.
    pub owner: Option<String>,
    pub group: Option<String>,
}

impl Item {
    pub fn opens(&self) -> bool {
        self.kind == Kind::Folder || self.leads_to_folder
    }
}

/// What there is in several files and folders, themselves included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inside {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    /// `false` when it was too much to count.
    pub is_all: bool,
}

/// Clones share the channel. It is closed with the last one. Every future can wait anywhere, and
/// stops the work when it is dropped.
#[derive(Clone)]
pub struct Files {
    pub(crate) storage: Arc<Storage>,
    /// It must be able to end while somebody still looks.
    pub(crate) server: Weak<Server>,
    /// Only root has it.
    raised: Option<Raised>,
    /// `None` until the first folder.
    people: Arc<Mutex<Option<People>>>,
}

/// The names behind the numbers of users and groups.
#[derive(Default)]
struct People {
    users: HashMap<u32, String>,
    groups: HashMap<u32, String>,
}

impl People {
    /// A company keeps its people elsewhere, and only the server itself can ask there.
    async fn ask(&mut self, items: &[Item], server: &Weak<Server>) {
        let users = items.iter().map(|item| &item.owner);
        let groups = items.iter().map(|item| &item.group);
        tokio::join!(
            learn(&mut self.users, users, "passwd", server),
            learn(&mut self.groups, groups, "group", server),
        );
    }

    async fn read(storage: &Storage) -> Self {
        // Over FTP the names are there already, or nobody tells them.
        let Storage::Sftp(sftp) = storage else {
            return Self::default();
        };
        let (users, groups) =
            tokio::join!(names_in(sftp, "/etc/passwd"), names_in(sftp, "/etc/group"));
        Self { users, groups }
    }
}

async fn learn<'a>(
    known: &mut HashMap<u32, String>,
    seen: impl Iterator<Item = &'a Option<String>>,
    list: &str,
    server: &Weak<Server>,
) {
    let numbers = seen.filter_map(|number| number.as_ref()?.parse().ok());
    let strangers: BTreeSet<u32> = numbers.filter(|it| !known.contains_key(it)).collect();
    let strangers: Vec<_> = strangers.into_iter().take(STRANGERS).collect();
    if strangers.is_empty() {
        return;
    }
    let numbers: Vec<_> = strangers.iter().map(ToString::to_string).collect();
    let command = format!("getent {list} {}", numbers.join(" "));
    // It also ends badly when only one of them is unknown.
    let asking = answer(server, command.into_bytes(), TOLD);
    let told = match timeout(ASKING, asking).await {
        Ok(Ok((_, said))) => named(&said),
        _ => HashMap::new(),
    };
    for number in strangers {
        let name = told.get(&number).cloned();
        // Nobody is asked about twice.
        known.insert(number, name.unwrap_or_else(|| number.to_string()));
    }
}

/// Without the file there are only numbers.
async fn names_in(sftp: &SftpSession, file: &str) -> HashMap<u32, String> {
    let about = sftp.metadata(file).await;
    if !about.is_ok_and(|about| about.len() <= PEOPLE) {
        return HashMap::new();
    }
    named(&sftp.read(file).await.unwrap_or_default())
}

/// Lines such as `root:x:0:0:…`.
fn named(text: &[u8]) -> HashMap<u32, String> {
    let lines = text.split(|byte| *byte == b'\n');
    let names = lines.filter_map(|line| {
        let mut parts = line.split(|byte| *byte == b':');
        let (name, number) = (parts.next()?, parts.nth(1)?);
        let number = std::str::from_utf8(number).ok()?.parse().ok()?;
        // Without what follows, the number may be cut off.
        parts.next()?;
        Some((number, shown(name)))
    });
    // The first one counts, as on the server.
    names.fold(HashMap::new(), |mut all, (number, name)| {
        all.entry(number).or_insert(name);
        all
    })
}

impl Files {
    pub(crate) fn new(storage: Arc<Storage>, server: Weak<Server>) -> Self {
        Self {
            storage,
            server,
            raised: None,
            people: Arc::default(),
        }
    }

    /// Without anybody there who could do more than move files.
    pub(crate) fn alone(storage: Arc<Storage>) -> Self {
        Self {
            storage,
            server: Weak::new(),
            raised: None,
            people: Arc::default(),
        }
    }

    pub(crate) fn by(mut self, raised: Raised) -> Self {
        self.raised = Some(raised);
        self
    }

    /// How it became root, if it did.
    pub fn raised(&self) -> Option<&Raised> {
        self.raised.as_ref()
    }

    /// What root makes in the folder of somebody belongs to whom the folder belongs. Not everything
    /// can be given away, and it is there all the same.
    pub(crate) async fn give(&self, path: &RemotePath) {
        let (Some(raised), Some(above)) = (&self.raised, path.parent()) else {
            return;
        };
        let owner = self.storage.about(&above).await.ok();
        let Some((user, group)) = owner.and_then(|about| about.numbers()) else {
            return;
        };
        if (user, group) != (0, 0) {
            // Never through a link: somebody may have put one there meanwhile.
            let start = format!("chown -h {user}:{group} ");
            let command = [start.as_bytes(), &quoted(path.as_bytes())].concat();
            let _ = raised.answer(&self.server, &command, TOLD).await;
        }
    }

    /// Whether nobody on the way can read what is moved.
    pub fn is_secret(&self) -> bool {
        match &*self.storage {
            Storage::Sftp(_) => true,
            Storage::Ftp(ftp) => ftp.is_secret(),
        }
    }

    /// Whether the server copies and packs by itself.
    pub fn has_programs(&self) -> bool {
        matches!(*self.storage, Storage::Sftp(_))
    }

    /// What is there now, behind links.
    pub fn look(
        &self,
        path: &RemotePath,
    ) -> impl Future<Output = Result<Item, FileError>> + Send + use<> {
        let (files, path) = (self.clone(), path.clone());
        on_net(async move {
            let about = files.storage.about(&path).await?;
            let mut item = item((path.name().unwrap_or(b"/").to_vec(), about));
            files.name_people(std::slice::from_mut(&mut item)).await;
            Ok(item)
        })
    }

    /// Behind links, and without asking whose it is.
    pub fn is_folder(
        &self,
        path: &RemotePath,
    ) -> impl Future<Output = Result<bool, FileError>> + Send + use<> {
        let (storage, path) = (self.storage.clone(), path.clone());
        on_net(async move { Ok(storage.about(&path).await?.kind == Kind::Folder) })
    }

    async fn name_people(&self, items: &mut [Item]) {
        if !self.has_programs()
            || items
                .iter()
                .all(|item| item.owner.is_none() && item.group.is_none())
        {
            return;
        }
        let mut people = self.people.lock().await;
        if people.is_none() {
            *people = Some(People::read(&self.storage).await);
        }
        let Some(people) = &mut *people else { return };
        people.ask(items, &self.server).await;
        let name = |known: &HashMap<u32, String>, who: &mut Option<String>| {
            let number = who.as_ref().and_then(|number| number.parse().ok());
            if let Some(name) = number.and_then(|number| known.get(&number)) {
                *who = Some(name.clone());
            }
        };
        for item in items {
            name(&people.users, &mut item.owner);
            name(&people.groups, &mut item.group);
        }
    }

    pub fn home(&self) -> impl Future<Output = Result<RemotePath, FileError>> + Send + use<> {
        self.find(&RemotePath::new("."))
    }

    /// Without links and dots. Relative to the home folder.
    pub fn find(
        &self,
        path: &RemotePath,
    ) -> impl Future<Output = Result<RemotePath, FileError>> + Send + use<> {
        let (storage, path) = (self.storage.clone(), path.clone());
        on_net(async move { storage.find(&path).await })
    }

    /// Folders first, and numbers in their order.
    pub fn list(
        &self,
        folder: &RemotePath,
    ) -> impl Future<Output = Result<Vec<Item>, FileError>> + Send + use<> {
        let (files, folder) = (self.clone(), folder.clone());
        on_net(async move {
            let storage = &files.storage;
            let mut items = items(storage, &folder).await?;
            files.name_people(&mut items).await;
            let links = items.iter().enumerate();
            let links = links.filter(|(_, item)| item.kind == Kind::Link);
            let links: Vec<_> = links
                .map(|(place, item)| (place, folder.join(&item.name)))
                .collect();
            let looks = links.into_iter().map(|(place, path)| {
                let storage = storage.clone();
                async move {
                    // It may lead nowhere.
                    let target = storage.about(&path).await;
                    let is_folder = target.is_ok_and(|target| target.kind == Kind::Folder);
                    Ok((place, is_folder))
                }
            });
            for (place, is_folder) in at_once(looks).await? {
                items[place].leads_to_folder = is_folder;
            }
            let sorted = aside(move || {
                items.sort_by_cached_key(|item| Key {
                    is_behind: !item.opens(),
                    text: String::from_utf8_lossy(&item.name).to_lowercase(),
                    name: item.name.clone(),
                });
                Ok(items)
            });
            sorted
                .await
                .map_err(|error| FileError::Io(error.to_string()))
        })
    }

    pub fn make_folder(
        &self,
        path: &RemotePath,
    ) -> impl Future<Output = Result<(), FileError>> + Send + use<> {
        let (files, path) = (self.clone(), path.clone());
        on_net(async move {
            files.storage.make_folder(&path).await?;
            files.give(&path).await;
            Ok(())
        })
    }

    /// Never replaces anything.
    pub fn rename(
        &self,
        from: &RemotePath,
        to: &RemotePath,
    ) -> impl Future<Output = Result<(), FileError>> + Send + use<> {
        let (storage, from, to) = (self.storage.clone(), from.clone(), to.clone());
        on_net(async move {
            // Not every server refuses it by itself.
            if storage.is_there(&to).await? {
                return Err(FileError::Exists);
            }
            storage.rename(&from, &to).await
        })
    }

    /// Does not go where links lead.
    pub fn count(
        &self,
        paths: Vec<RemotePath>,
    ) -> impl Future<Output = Result<Inside, FileError>> + Send + use<> {
        let storage = self.storage.clone();
        on_net(async move {
            let mut inside = Inside {
                is_all: true,
                ..Inside::default()
            };
            let mut folders = Vec::new();
            for path in paths {
                let item = storage.about_itself(&path).await?;
                if !inside.add(item.kind, item.size) {
                    return Ok(inside);
                }
                if item.kind == Kind::Folder {
                    folders.push(path);
                }
            }
            while let Some(folder) = folders.pop() {
                for item in items(&storage, &folder).await? {
                    if !inside.add(item.kind, item.size) {
                        return Ok(inside);
                    }
                    if item.kind == Kind::Folder {
                        folders.push(folder.join(&item.name));
                    }
                }
            }
            Ok(inside)
        })
    }

    /// With everything inside. Of a link only the link itself.
    pub fn delete(
        &self,
        paths: Vec<RemotePath>,
    ) -> impl Future<Output = Result<(), FileError>> + Send + use<> {
        let storage = self.storage.clone();
        on_net(async move {
            for path in paths {
                let item = storage.about_itself(&path).await?;
                let is_folder = item.kind == Kind::Folder
                    && match path.name().zip(path.parent()) {
                        Some((name, above)) => {
                            let links = storage.links(&above).await?;
                            !links.iter().any(|link| link == name)
                        }
                        None => true,
                    };
                if is_folder {
                    delete_folder(&storage, path).await?;
                } else {
                    storage.remove_file(&path).await?;
                }
            }
            Ok(())
        })
    }
}

impl Inside {
    /// `false` when it is enough.
    fn add(&mut self, kind: Kind, size: u64) -> bool {
        if self.files + self.folders == COUNTED {
            self.is_all = false;
            return false;
        }
        match kind {
            Kind::Folder => self.folders += 1,
            Kind::File => {
                self.files += 1;
                self.bytes = self.bytes.saturating_add(size);
            }
            Kind::Link | Kind::Other => self.files += 1,
        }
        true
    }
}

/// On the thread of the network, wherever somebody waits for it.
pub(crate) async fn on_net<T: Send + 'static>(
    work: impl Future<Output = Result<T, FileError>> + Send + 'static,
) -> Result<T, FileError> {
    let mut running = Aborted(net().ok_or(FileError::Lost)?.spawn(work));
    let done = (&mut running.0).await;
    done.unwrap_or_else(|error| Err(FileError::Io(error.to_string())))
}

/// Several at the same time, but not too many. Ends with the first failure.
pub(crate) async fn at_once<T: Send + 'static>(
    mut works: impl Iterator<Item = impl Future<Output = Result<T, FileError>> + Send + 'static>,
) -> Result<Vec<T>, FileError> {
    let (mut running, mut done) = (JoinSet::new(), Vec::new());
    loop {
        while running.len() < AT_ONCE
            && let Some(work) = works.next()
        {
            running.spawn(work);
        }
        match running.join_next().await {
            Some(Ok(result)) => done.push(result?),
            Some(Err(error)) => return Err(FileError::Io(error.to_string())),
            None => return Ok(done),
        }
    }
}

fn item((name, about): (Vec<u8>, About)) -> Item {
    Item {
        name,
        kind: about.kind,
        size: about.size,
        modified: about.modified,
        leads_to_folder: false,
        mode: about.mode,
        owner: about.owner,
        group: about.group,
    }
}

/// In the order of the server.
pub(crate) async fn items(storage: &Storage, folder: &RemotePath) -> Result<Vec<Item>, FileError> {
    // Links that lead back up look like folders over FTP.
    if folder.as_bytes().split(|byte| *byte == b'/').count() > DEEPEST {
        let why = "There are too many folders inside each other".to_owned();
        return Err(FileError::Io(why));
    }
    let entries = storage.list(folder).await?;
    Ok(entries.into_iter().map(item).collect())
}

async fn delete_folder(storage: &Arc<Storage>, folder: RemotePath) -> Result<(), FileError> {
    // A folder comes back when it is empty.
    let mut folders = vec![(folder, false)];
    while let Some((folder, is_empty)) = folders.pop() {
        if is_empty {
            storage.remove_folder(&folder).await?;
            continue;
        }
        if storage.was_only_a_link(&folder).await? {
            continue;
        }
        let items = items(storage, &folder).await?;
        let has_folders = items.iter().any(|item| item.kind == Kind::Folder);
        let links = if has_folders {
            storage.links(&folder).await?
        } else {
            Vec::new()
        };
        folders.push((folder.clone(), true));
        let mut files = Vec::new();
        for item in items {
            let path = folder.join(&item.name);
            match item.kind {
                Kind::Folder if !links.contains(&item.name) => folders.push((path, false)),
                kind => files.push((path, kind)),
            }
        }
        let removals = files.into_iter().map(|(path, kind)| {
            let storage = storage.clone();
            async move {
                match storage.remove_file(&path).await {
                    // Perhaps it was only a line that nobody understands. If something is
                    // there after all, its folder cannot be removed, and that is told.
                    Err(FileError::NotFound | FileError::Refused(_)) if kind == Kind::Other => {
                        Ok(())
                    }
                    removed => removed,
                }
            }
        });
        at_once(removals).await?;
    }
    Ok(())
}

/// How people sort names.
#[derive(PartialEq, Eq)]
struct Key {
    is_behind: bool,
    text: String,
    name: Vec<u8>,
}

impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.is_behind.cmp(&other.is_behind))
            .then_with(|| in_order(&self.text, &other.text))
            .then_with(|| self.name.cmp(&other.name))
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `file2` before `file10`.
fn in_order(mut one: &str, mut other: &str) -> Ordering {
    fn number(text: &str) -> (&str, &str) {
        let end = text.find(|letter: char| !letter.is_ascii_digit());
        let (digits, rest) = text.split_at(end.unwrap_or(text.len()));
        (digits.trim_start_matches('0'), rest)
    }
    loop {
        let (Some(a), Some(b)) = (one.chars().next(), other.chars().next()) else {
            return one.len().cmp(&other.len());
        };
        if a.is_ascii_digit() && b.is_ascii_digit() {
            let ((a, one_rest), (b, other_rest)) = (number(one), number(other));
            let order = a.len().cmp(&b.len()).then_with(|| a.cmp(b));
            if order.is_ne() {
                return order;
            }
            (one, other) = (one_rest, other_rest);
        } else if a == b {
            (one, other) = (&one[a.len_utf8()..], &other[b.len_utf8()..]);
        } else {
            return a.cmp(&b);
        }
    }
}

pub async fn open(
    server: Arc<Server>,
    wait: Duration,
    answer: Duration,
) -> Result<Files, FileError> {
    let opening = async {
        let mut channel = match server.channel_open_session().await {
            Ok(channel) => channel,
            Err(error @ russh::Error::ChannelOpenFailure(_)) => {
                return Err(FileError::Refused(error.to_string()));
            }
            Err(_) => return Err(FileError::Lost),
        };
        let asked = channel.request_subsystem(true, "sftp").await;
        asked.map_err(|_| FileError::Lost)?;
        let confirmed = remote::confirmed(&mut channel).await;
        if confirmed.map_err(|_| FileError::Lost)?.is_none() {
            return Err(FileError::Unsupported);
        }
        let config = Config {
            request_timeout_secs: answer.as_secs(),
            ..Config::default()
        };
        let sftp = SftpSession::new_with_config(channel.into_stream(), config).await;
        // Some start a program that is not there, or that greets people first.
        let sftp = sftp.map_err(|_| match server.is_closed() {
            true => FileError::Lost,
            false => FileError::Unsupported,
        })?;
        Ok(Files::new(
            Arc::new(Storage::Sftp(sftp)),
            Arc::downgrade(&server),
        ))
    };
    let late = || FileError::Io("The server did not answer in time".to_owned());
    timeout(wait, opening).await.unwrap_or_else(|_| Err(late()))
}
