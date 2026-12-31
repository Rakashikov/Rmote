//! The files of the server: a small Unix in memory. Folders of Windows have no permissions, no odd
//! names, and links only for administrators.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use russh_sftp::{
    extensions,
    protocol::{
        Attrs, Data, File, FileAttributes, FileMode, Handle, Name, OpenFlags, Packet, SftpHandle,
        SftpString, Status, StatusCode, Version,
    },
    server::Handler,
};

pub const HOME: &str = "/home/me";
/// What everything is dated.
pub const LONG_AGO: u32 = 1_700_000_000;
const NOW: u32 = 1_800_000_000;
/// Entries in one answer.
const PAGE: usize = 100;

pub(super) type Content = Arc<Mutex<Vec<u8>>>;

#[derive(Clone)]
pub(super) enum What {
    Folder,
    File(Content),
    Link(Vec<u8>),
}

#[derive(Clone)]
pub(super) struct Node {
    pub(super) what: What,
    pub(super) mode: u32,
    pub(super) modified: u32,
    /// The numbers of user and group.
    owner: Option<(u32, u32)>,
}

/// What this server does worse than others.
#[derive(Clone, Default)]
pub struct Quirks {
    pub no_posix_rename: bool,
    /// Nothing gets this name that comes from a temporary one with new content.
    pub refuses_new: Option<Vec<u8>>,
    /// Bytes until the disk is full.
    pub room: Option<usize>,
    /// Files end here, whatever their size says.
    pub ends_at: Option<u64>,
    /// Every folder shows this name, too.
    pub adds_name: Option<Vec<u8>>,
    /// Before every piece.
    pub pause: Duration,
    /// So long a command takes that copies, moves or packs.
    pub works_for: Duration,
    /// Nothing can be renamed into it.
    pub other_disk: Option<Vec<u8>>,
}

#[derive(Default)]
pub(super) struct Inner {
    pub(super) nodes: BTreeMap<Vec<u8>, Node>,
    pub(super) quirks: Quirks,
    sessions: usize,
    pub(super) written: usize,
    looks: usize,
    locked: Vec<Vec<u8>>,
    /// People that no file names: `passwd`, and the line about one.
    directory: Vec<(&'static str, String)>,
}

/// The same files for everyone who has a clone.
#[derive(Clone)]
pub struct Tree(Arc<Mutex<Inner>>);

impl Default for Tree {
    fn default() -> Self {
        let tree = Self(Arc::default());
        tree.lock().put(b"/", What::Folder, 0o755);
        tree.folder(HOME);
        tree
    }
}

impl Tree {
    pub(super) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap()
    }

    /// With everything above it.
    pub fn folder(&self, path: impl AsRef<[u8]>) {
        self.lock().folders(path.as_ref());
    }

    pub fn file(&self, path: impl AsRef<[u8]>, content: impl Into<Vec<u8>>) {
        let mut inner = self.lock();
        let path = path.as_ref();
        inner.folders(above(path));
        let content = Arc::new(Mutex::new(content.into()));
        inner.put(path, What::File(content), 0o644);
    }

    pub fn link(&self, path: impl AsRef<[u8]>, target: impl AsRef<[u8]>) {
        let target = What::Link(target.as_ref().to_vec());
        self.lock().put(path.as_ref(), target, 0o777);
    }

    pub fn set_mode(&self, path: impl AsRef<[u8]>, mode: u32) {
        let mut inner = self.lock();
        inner.nodes.get_mut(path.as_ref()).unwrap().mode = mode;
    }

    pub fn set_owner(&self, path: impl AsRef<[u8]>, user: u32, group: u32) {
        let mut inner = self.lock();
        inner.nodes.get_mut(path.as_ref()).unwrap().owner = Some((user, group));
    }

    /// As a company keeps its people: only `getent` finds them.
    pub fn know(&self, list: &'static str, line: &str) {
        self.lock().directory.push((list, line.to_owned()));
    }

    /// Like somebody else who works there.
    pub fn rewrite(&self, path: impl AsRef<[u8]>, content: &[u8]) {
        let mut inner = self.lock();
        let node = inner.nodes.get_mut(path.as_ref()).unwrap();
        node.what = What::File(Arc::new(Mutex::new(content.to_vec())));
        node.modified = NOW + 60;
    }

    pub fn works_for(&self) -> Duration {
        self.lock().quirks.works_for
    }

    /// What `cp`, `mv` and `tar` would do. Tells how it ended, and what it says.
    pub fn run(&self, command: &[u8]) -> Option<(u32, Vec<u8>)> {
        if let Some(asked) = command.strip_prefix(b"getent ") {
            return Some(self.lock().tell(&String::from_utf8_lossy(asked)));
        }
        if let Some(rest) = command.strip_prefix(b"chown -h ") {
            let words = words(rest);
            let who = String::from_utf8(words[0].clone()).unwrap();
            let (user, group) = who.split_once(':').unwrap();
            let mut inner = self.lock();
            inner.nodes.get_mut(&words[1]).unwrap().owner =
                Some((user.parse().unwrap(), group.parse().unwrap()));
            return Some((0, Vec::new()));
        }
        let is_known = [&b"cp "[..], b"mv ", b"tar "];
        if !is_known.iter().any(|it| command.starts_with(it)) {
            return None;
        }
        let words = words(command);
        let words: Vec<&[u8]> = words.iter().map(Vec::as_slice).collect();
        let mut inner = self.lock();
        let ran = match words[..] {
            [b"cp", b"-a", from, to] => inner.copy(from, to),
            [b"mv", from, to] => {
                inner.quirks.other_disk = None;
                inner.rename(from, to, true)
            }
            [b"tar", b"-czf", to, b"-C", folder, ref names @ ..] => {
                let there = names.iter().all(|name| {
                    let name = name.strip_prefix(b"./").unwrap();
                    let path = [folder, b"/", name].concat();
                    inner.nodes.contains_key(&path)
                });
                let content = Arc::new(Mutex::new(names.concat()));
                inner.put(to, What::File(content), 0o644);
                if there {
                    Ok(())
                } else {
                    Err(StatusCode::NoSuchFile)
                }
            }
            _ => return None,
        };
        Some(match ran {
            Ok(()) => (0, Vec::new()),
            Err(_) => (1, [words[0], b": no such luck.\n"].concat()),
        })
    }

    pub fn owner(&self, path: impl AsRef<[u8]>) -> Option<(u32, u32)> {
        self.lock().nodes[path.as_ref()].owner
    }

    /// Only root gets at it, and at what is in it.
    pub fn lock_away(&self, path: impl AsRef<[u8]>) {
        self.lock().locked.push(path.as_ref().to_vec());
    }

    pub fn mode(&self, path: impl AsRef<[u8]>) -> u32 {
        self.lock().nodes[path.as_ref()].mode
    }

    pub fn read(&self, path: impl AsRef<[u8]>) -> Option<Vec<u8>> {
        match &self.lock().nodes.get(path.as_ref())?.what {
            What::File(content) => Some(content.lock().unwrap().clone()),
            _ => None,
        }
    }

    pub fn has(&self, path: impl AsRef<[u8]>) -> bool {
        self.lock().nodes.contains_key(path.as_ref())
    }

    pub fn is_link(&self, path: impl AsRef<[u8]>) -> bool {
        let inner = self.lock();
        let node = inner.nodes.get(path.as_ref());
        matches!(node.map(|node| &node.what), Some(What::Link(_)))
    }

    /// Everything below, for people.
    pub fn paths(&self, below: &str) -> Vec<String> {
        let inner = self.lock();
        let paths = inner
            .nodes
            .keys()
            .map(|path| String::from_utf8_lossy(path).into_owned());
        paths
            .filter(|path| {
                path.strip_prefix(below)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
            .collect()
    }

    pub fn quirk(&self, change: impl FnOnce(&mut Quirks)) {
        change(&mut self.lock().quirks);
    }

    /// How many clients look at the files right now.
    pub fn sessions(&self) -> usize {
        self.lock().sessions
    }

    /// How often somebody asked what is at a path.
    pub fn looks(&self) -> usize {
        self.lock().looks
    }

    /// Bytes that have come so far.
    pub fn written(&self) -> usize {
        self.lock().written
    }
}

/// As a shell takes a line apart, with single quotes only.
impl Inner {
    /// Those it knows, and 2 when one is missing.
    fn tell(&self, asked: &str) -> (u32, Vec<u8>) {
        let mut words = asked.split(' ');
        let list = words.next().unwrap();
        let numbers: Vec<_> = words.collect();
        let lines = self.directory.iter().filter(|(of, line)| {
            let number = line.split(':').nth(2).unwrap();
            *of == list && numbers.contains(&number)
        });
        let lines: Vec<_> = lines.map(|(_, line)| format!("{line}\n")).collect();
        let code = if lines.len() < numbers.len() { 2 } else { 0 };
        (code, lines.concat().into_bytes())
    }
}

pub(super) fn words(line: &[u8]) -> Vec<Vec<u8>> {
    let (mut words, mut word, mut is_quoted) = (Vec::new(), Vec::new(), false);
    let mut bytes = line.iter();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\'' => is_quoted = !is_quoted,
            b'\\' if !is_quoted => word.extend(bytes.next()),
            b' ' if !is_quoted => words.push(std::mem::take(&mut word)),
            byte => {
                let does_more = !is_quoted && b";$\n|&".contains(byte);
                assert!(!does_more, "a name became a command");
                word.push(*byte);
            }
        }
    }
    words.push(word);
    words
}

fn above(path: &[u8]) -> &[u8] {
    let slash = path.iter().rposition(|byte| *byte == b'/').unwrap_or(0);
    if slash == 0 { b"/" } else { &path[..slash] }
}

fn below(path: &[u8]) -> Vec<u8> {
    let mut path = path.to_vec();
    if path != b"/" {
        path.push(b'/');
    }
    path
}

impl Inner {
    pub(super) fn put(&mut self, path: &[u8], what: What, mode: u32) {
        let node = Node {
            what,
            mode,
            modified: LONG_AGO,
            owner: None,
        };
        self.nodes.insert(path.to_vec(), node);
    }

    fn folders(&mut self, path: &[u8]) {
        if !self.nodes.contains_key(path) {
            self.folders(above(path));
            self.put(path, What::Folder, 0o755);
        }
    }

    /// Without links, dots and doubled slashes. The last part does not have to exist.
    pub(super) fn real(&self, path: &[u8], follow: bool) -> Result<Vec<u8>, StatusCode> {
        let mut left: Vec<Vec<u8>> = Vec::new();
        let push = |path: &[u8], left: &mut Vec<Vec<u8>>| {
            left.extend(path.split(|byte| *byte == b'/').rev().map(<[u8]>::to_vec));
        };
        push(path, &mut left);
        let mut at = b"/".to_vec();
        if !path.starts_with(b"/") {
            push(HOME.as_bytes(), &mut left);
        }
        let mut links = 0;
        while let Some(part) = left.pop() {
            match part.as_slice() {
                b"" | b"." => continue,
                b".." => {
                    at = above(&at).to_vec();
                    continue;
                }
                _ => {}
            }
            let is_last = left.iter().all(|part| part.is_empty() || part == b".");
            let mut next = below(&at);
            next.extend_from_slice(&part);
            match self.nodes.get(&next).map(|node| &node.what) {
                Some(What::Link(target)) if follow || !is_last => {
                    links += 1;
                    if links > 40 {
                        return Err(StatusCode::Failure);
                    }
                    if target.starts_with(b"/") {
                        at = b"/".to_vec();
                    }
                    push(target, &mut left);
                    continue;
                }
                Some(What::File(_)) if !is_last => return Err(StatusCode::NoSuchFile),
                None if !is_last => return Err(StatusCode::NoSuchFile),
                _ => {}
            }
            at = next;
        }
        Ok(at)
    }

    pub(super) fn node(&self, path: &[u8]) -> Result<&Node, StatusCode> {
        self.nodes.get(path).ok_or(StatusCode::NoSuchFile)
    }

    /// Whether something in this folder may come or go.
    pub(super) fn may_change(&self, path: &[u8]) -> Result<(), StatusCode> {
        match self.node(above(path))?.mode & 0o200 {
            0 => Err(StatusCode::PermissionDenied),
            _ => Ok(()),
        }
    }

    pub(super) fn children(&self, folder: &[u8]) -> Vec<(Vec<u8>, &Node)> {
        let start = below(folder);
        self.nodes
            .range(start.clone()..)
            .take_while(|(path, _)| path.starts_with(&start))
            .map(|(path, node)| (path[start.len()..].to_vec(), node))
            .filter(|(name, _)| !name.is_empty() && !name.contains(&b'/'))
            .collect()
    }

    fn copy(&mut self, from: &[u8], to: &[u8]) -> Result<(), StatusCode> {
        self.node(from)?;
        self.may_change(to)?;
        let start = below(from);
        let inside: Vec<_> = self
            .nodes
            .iter()
            .filter(|(path, _)| *path == from || path.starts_with(&start))
            .map(|(path, node)| ([to, &path[from.len()..]].concat(), node.clone()))
            .collect();
        self.nodes.extend(inside);
        Ok(())
    }

    pub(super) fn rename(&mut self, from: &[u8], to: &[u8], over: bool) -> Result<(), StatusCode> {
        let (from, to) = (self.real(from, false)?, self.real(to, false)?);
        self.node(&from)?;
        self.may_change(&from)?;
        self.may_change(&to)?;
        if self
            .quirks
            .other_disk
            .as_ref()
            .is_some_and(|disk| to.starts_with(disk))
        {
            return Err(StatusCode::Failure);
        }
        let is_new = from.ends_with(b"-part") && self.quirks.refuses_new.as_ref() == Some(&to);
        if is_new || (!over && self.nodes.contains_key(&to)) {
            return Err(StatusCode::Failure);
        }
        let start = below(&from);
        let moved: Vec<_> = self
            .nodes
            .keys()
            .filter(|path| **path == from || path.starts_with(&start))
            .cloned()
            .collect();
        for path in moved {
            let node = self.nodes.remove(&path).unwrap();
            self.nodes.insert([&to, &path[from.len()..]].concat(), node);
        }
        Ok(())
    }
}

fn attributes(node: &Node) -> FileAttributes {
    let (kind, size) = match &node.what {
        What::Folder => (FileMode::DIR, 4096),
        What::File(content) => (FileMode::REG, content.lock().unwrap().len()),
        What::Link(target) => (FileMode::LNK, target.len()),
    };
    FileAttributes {
        size: Some(size as u64),
        permissions: Some(node.mode | kind.bits()),
        mtime: Some(node.modified),
        atime: Some(node.modified),
        uid: node.owner.map(|(user, _)| user),
        gid: node.owner.map(|(_, group)| group),
        ..FileAttributes::default()
    }
}

enum Open {
    File { path: Vec<u8>, content: Content },
    Folder(Vec<File>),
}

/// One client that looks at the files.
pub struct Desk {
    tree: Tree,
    open: HashMap<u32, Open>,
    next: u32,
    is_root: bool,
}

impl Desk {
    pub fn new(tree: Tree) -> Self {
        tree.lock().sessions += 1;
        Self {
            tree,
            open: HashMap::new(),
            next: 0,
            is_root: false,
        }
    }

    pub(super) fn run_by_root(mut self) -> Self {
        self.is_root = true;
        self
    }

    fn may(&self, path: &[u8]) -> Result<(), StatusCode> {
        let inner = self.tree.lock();
        let is_locked = inner.locked.iter().any(|it| path.starts_with(it));
        if is_locked && !self.is_root {
            return Err(StatusCode::PermissionDenied);
        }
        Ok(())
    }

    fn opened(&mut self, id: u32, open: Open) -> Handle {
        self.next += 1;
        self.open.insert(self.next, open);
        Handle {
            id,
            handle: self.next.to_be_bytes().to_vec().into(),
        }
    }

    fn at(&mut self, handle: &SftpHandle) -> Result<&mut Open, StatusCode> {
        self.open
            .get_mut(&number(handle))
            .ok_or(StatusCode::Failure)
    }

    fn change(&self, id: u32, change: impl FnOnce(&mut Inner) -> Result<(), StatusCode>) -> Done {
        change(&mut self.tree.lock())?;
        Ok(fine(id))
    }

    fn attrs(&self, id: u32, path: &[u8], follow: bool) -> Result<Attrs, StatusCode> {
        let inner = self.tree.lock();
        let path = inner.real(path, follow)?;
        Ok(Attrs {
            id,
            attrs: attributes(inner.node(&path)?),
        })
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.tree.lock().sessions -= 1;
    }
}

type Done = Result<Status, StatusCode>;

fn number(handle: &SftpHandle) -> u32 {
    u32::from_be_bytes(handle.as_bytes().try_into().unwrap())
}

fn fine(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".to_owned(),
        language_tag: "en-US".to_owned(),
    }
}

impl Handler for Desk {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        let mut version = Version::new();
        if !self.tree.lock().quirks.no_posix_rename {
            let name = extensions::POSIX_RENAME.to_owned();
            version.extensions.insert(name, "1".to_owned());
        }
        Ok(version)
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        self.may(path.as_bytes())?;
        let is_root = self.is_root;
        let (path, content) = {
            let mut inner = self.tree.lock();
            let path = inner.real(path.as_bytes(), true)?;
            let is_writing = flags.contains(OpenFlags::WRITE);
            if !inner.nodes.contains_key(&path) {
                if !flags.contains(OpenFlags::CREATE) {
                    return Err(StatusCode::NoSuchFile);
                }
                inner.may_change(&path)?;
                let mode = attrs.permissions.unwrap_or(0o644) & 0o7777;
                inner.put(&path, What::File(Content::default()), mode);
                inner.nodes.get_mut(&path).unwrap().owner = is_root.then_some((0, 0));
            } else if flags.contains(OpenFlags::EXCLUDE) {
                return Err(StatusCode::Failure);
            }
            let node = inner.node(&path)?;
            let What::File(content) = &node.what else {
                return Err(StatusCode::Failure);
            };
            if node.mode & if is_writing { 0o200 } else { 0o400 } == 0 {
                return Err(StatusCode::PermissionDenied);
            }
            if flags.contains(OpenFlags::TRUNCATE) {
                content.lock().unwrap().clear();
            }
            (path.clone(), content.clone())
        };
        Ok(self.opened(id, Open::File { path, content }))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Done {
        self.open
            .remove(&number(&handle))
            .ok_or(StatusCode::Failure)?;
        Ok(fine(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        let quirks = self.tree.lock().quirks.clone();
        if !quirks.pause.is_zero() {
            tokio::time::sleep(quirks.pause).await;
        }
        let Open::File { content, .. } = self.at(&handle)? else {
            return Err(StatusCode::Failure);
        };
        let content = content.lock().unwrap();
        let end = quirks.ends_at.unwrap_or(u64::MAX).min(content.len() as u64);
        if offset >= end {
            return Err(StatusCode::Eof);
        }
        // Not more than others give.
        let to = end.min(offset + u64::from(len.min(256 * 1024 - 1024)));
        Ok(Data {
            id,
            data: content[offset as usize..to as usize].to_vec(),
        })
    }

    async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Done {
        let pause = {
            let mut inner = self.tree.lock();
            inner.written += data.len();
            if let Some(room) = &mut inner.quirks.room {
                *room = room.checked_sub(data.len()).ok_or(StatusCode::Failure)?;
            }
            inner.quirks.pause
        };
        if !pause.is_zero() {
            tokio::time::sleep(pause).await;
        }
        let tree = self.tree.clone();
        let Open::File { path, content } = self.at(&handle)? else {
            return Err(StatusCode::Failure);
        };
        let (start, end) = (offset as usize, offset as usize + data.len());
        let mut content = content.lock().unwrap();
        if content.len() < end {
            content.resize(end, 0);
        }
        content[start..end].copy_from_slice(&data);
        drop(content);
        if let Some(node) = tree.lock().nodes.get_mut(path.as_slice()) {
            node.modified = NOW;
        }
        Ok(fine(id))
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        self.attrs(id, path.as_bytes(), false)
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        self.tree.lock().looks += 1;
        self.attrs(id, path.as_bytes(), true)
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        let Open::File { path, .. } = self.at(&handle)? else {
            return Err(StatusCode::Failure);
        };
        let path = path.clone();
        self.attrs(id, &path, true)
    }

    async fn setstat(&mut self, id: u32, path: SftpString, attrs: FileAttributes) -> Done {
        let is_root = self.is_root;
        self.change(id, |inner| {
            let path = inner.real(path.as_bytes(), true)?;
            if inner.locked.contains(&path) && !is_root {
                return Err(StatusCode::PermissionDenied);
            }
            let node = inner.nodes.get_mut(&path).ok_or(StatusCode::NoSuchFile)?;
            if let Some(mode) = attrs.permissions {
                node.mode = mode & 0o7777;
            }
            if let (Some(user), Some(group)) = (attrs.uid, attrs.gid) {
                node.owner = Some((user, group));
            }
            Ok(())
        })
    }

    async fn fsetstat(&mut self, id: u32, handle: SftpHandle, attrs: FileAttributes) -> Done {
        let Open::File { path, .. } = self.at(&handle)? else {
            return Err(StatusCode::Failure);
        };
        let path = path.clone();
        self.setstat(id, path.into(), attrs).await
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        self.may(path.as_bytes())?;
        let files = {
            let inner = self.tree.lock();
            let path = inner.real(path.as_bytes(), true)?;
            let folder = inner.node(&path)?;
            if !matches!(folder.what, What::Folder) {
                return Err(StatusCode::NoSuchFile);
            }
            if folder.mode & 0o400 == 0 {
                return Err(StatusCode::PermissionDenied);
            }
            let dots = [&b"."[..], b".."].map(|name| File::new(name, attributes(folder)));
            let inside = inner.children(&path).into_iter();
            // Neither sorted nor in the order in which they came, as everywhere.
            let inside = inside.map(|(name, node)| File::new(name, attributes(node)));
            let odd = inner.quirks.adds_name.iter().map(File::dummy);
            inside.rev().chain(dots).chain(odd).collect()
        };
        Ok(self.opened(id, Open::Folder(files)))
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        let Open::Folder(files) = self.at(&handle)? else {
            return Err(StatusCode::Failure);
        };
        if files.is_empty() {
            return Err(StatusCode::Eof);
        }
        let files = files.split_off(files.len().saturating_sub(PAGE));
        Ok(Name { id, files })
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Done {
        self.change(id, |inner| {
            let path = inner.real(path.as_bytes(), false)?;
            if matches!(inner.node(&path)?.what, What::Folder) {
                return Err(StatusCode::Failure);
            }
            inner.may_change(&path)?;
            inner.nodes.remove(&path);
            Ok(())
        })
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Done {
        let is_root = self.is_root;
        self.change(id, |inner| {
            let path = inner.real(path.as_bytes(), false)?;
            inner.may_change(&path)?;
            if inner.nodes.contains_key(&path) {
                return Err(StatusCode::Failure);
            }
            inner.put(&path, What::Folder, 0o755);
            inner.nodes.get_mut(&path).unwrap().owner = is_root.then_some((0, 0));
            Ok(())
        })
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Done {
        self.change(id, |inner| {
            let path = inner.real(path.as_bytes(), false)?;
            if !matches!(inner.node(&path)?.what, What::Folder) || !inner.children(&path).is_empty()
            {
                return Err(StatusCode::Failure);
            }
            inner.may_change(&path)?;
            inner.nodes.remove(&path);
            Ok(())
        })
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let path = self.tree.lock().real(path.as_bytes(), true)?;
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }

    async fn rename(&mut self, id: u32, from: SftpString, to: SftpString) -> Done {
        self.change(id, |inner| {
            inner.rename(from.as_bytes(), to.as_bytes(), false)
        })
    }

    async fn readlink(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let inner = self.tree.lock();
        let path = inner.real(path.as_bytes(), false)?;
        let What::Link(target) = &inner.node(&path)?.what else {
            return Err(StatusCode::Failure);
        };
        Ok(Name {
            id,
            files: vec![File::dummy(target)],
        })
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<Packet, StatusCode> {
        if request != extensions::POSIX_RENAME {
            return Err(StatusCode::OpUnsupported);
        }
        let (length, rest) = data.split_at(4);
        let length = u32::from_be_bytes(length.try_into().unwrap()) as usize;
        let (from, to) = (&rest[..length], &rest[length + 4..]);
        let done = self.change(id, |inner| inner.rename(from, to, true))?;
        Ok(Packet::Status(done))
    }
}
