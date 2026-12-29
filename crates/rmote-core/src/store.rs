//! A small file of JSON that several windows of RMote may share.

use std::{
    ffi::OsString,
    fs::{self, File, TryLockError},
    io::{self, Write as _},
    marker::PhantomData,
    path::{Path, PathBuf},
    process, thread,
    time::{Duration, Instant},
};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

/// A virus scanner, a backup or another window may have the file for a moment.
const PATIENCE: Duration = Duration::from_secs(2);

/// What can be kept in a file.
pub trait Stored: Default + Serialize + DeserializeOwned {
    /// Grows when an older RMote could not understand the file any more.
    const VERSION: u32;
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Is left as it is: somebody may be able to repair it.
    #[error("it is damaged")]
    Broken,
    #[error("a newer RMote has written it")]
    TooNew,
    #[error(transparent)]
    Io(#[from] io::Error),
}

pub struct Store<T> {
    path: PathBuf,
    kept: PhantomData<fn() -> T>,
}

impl<T> Clone for Store<T> {
    fn clone(&self) -> Self {
        Self::new(self.path.clone())
    }
}

impl<T> Store<T> {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            kept: PhantomData,
        }
    }
}

impl<T: Stored> Store<T> {
    /// Without a file there is simply nothing yet.
    pub fn read(&self) -> Result<T, StoreError> {
        let text = match patiently(|| fs::read_to_string(&self.path)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                return Err(StoreError::Broken);
            }
            Err(error) => return Err(error.into()),
        };
        let text = text.trim_start_matches('\u{feff}');
        let value: Value = serde_json::from_str(text).map_err(|_| StoreError::Broken)?;
        let version = value.get("version").and_then(Value::as_u64);
        match version {
            None => Err(StoreError::Broken),
            Some(version) if version > T::VERSION.into() => Err(StoreError::TooNew),
            Some(_) => serde_json::from_value(value).map_err(|_| StoreError::Broken),
        }
    }

    /// Changes what is in the file now, and not what this window saw last.
    pub fn change(&self, act: impl FnOnce(&mut T)) -> Result<T, StoreError> {
        let _lock = self.lock()?;
        let mut kept = self.read()?;
        act(&mut kept);
        self.write(&kept)?;
        Ok(kept)
    }

    /// Writes nothing when `act` fails. Other windows of RMote wait for it.
    pub(crate) fn try_change<R, E: From<StoreError>>(
        &self,
        act: impl FnOnce(&mut T) -> Result<R, E>,
    ) -> Result<R, E> {
        let _lock = self.lock()?;
        let mut kept = self.read()?;
        let done = act(&mut kept)?;
        self.write(&kept)?;
        Ok(done)
    }

    /// For what is not worth repairing. Only the file of a newer RMote stays.
    pub fn replace(&self, kept: &T) -> Result<(), StoreError> {
        let _lock = self.lock()?;
        if let Err(StoreError::TooNew) = self.read() {
            return Err(StoreError::TooNew);
        }
        self.write(kept)
    }

    /// Is given back together with the file.
    fn lock(&self) -> Result<File, StoreError> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        let lock = File::create(self.path.with_extension("lock"))?;
        patiently(|| lock.try_lock().map_err(from_lock))?;
        Ok(lock)
    }

    fn write(&self, kept: &T) -> Result<(), StoreError> {
        let mut value = serde_json::to_value(kept).map_err(io::Error::other)?;
        if let Value::Object(fields) = &mut value {
            fields.insert("version".to_owned(), T::VERSION.into());
        }
        let text = serde_json::to_string_pretty(&value).map_err(io::Error::other)?;
        let mut beside = OsString::from(&self.path);
        beside.push(format!(".{}.new", process::id()));
        let beside = PathBuf::from(beside);
        let written = write_through(&beside, &text)
            .and_then(|()| patiently(|| fs::rename(&beside, &self.path)));
        if written.is_err() {
            let _ = fs::remove_file(&beside);
        }
        Ok(written?)
    }
}

/// Until it really is on the disk. Otherwise a power cut could leave an empty file.
fn write_through(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

fn from_lock(error: TryLockError) -> io::Error {
    match error {
        TryLockError::Error(error) => error,
        TryLockError::WouldBlock => io::ErrorKind::WouldBlock.into(),
    }
}

fn patiently<T>(act: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let start = Instant::now();
    loop {
        match act() {
            Err(error) if is_in_use(&error) && start.elapsed() < PATIENCE => {
                thread::sleep(Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

fn is_in_use(error: &io::Error) -> bool {
    // The numbers of Windows for access denied, a file that is open elsewhere, and a locked part.
    error.kind() == io::ErrorKind::WouldBlock || matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use std::os::windows::fs::OpenOptionsExt as _;

    use super::*;

    #[derive(Debug, Default, PartialEq, Serialize, serde::Deserialize)]
    struct Words {
        words: Vec<String>,
    }

    impl Stored for Words {
        const VERSION: u32 = 1;
    }

    fn store() -> (tempfile::TempDir, PathBuf, Store<Words>) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("RMote").join("words.json");
        (folder, path.clone(), Store::new(path))
    }

    fn add(store: &Store<Words>, word: &str) -> Result<Words, StoreError> {
        store.change(|kept| kept.words.push(word.to_owned()))
    }

    fn files(path: &Path) -> Vec<String> {
        let entries = fs::read_dir(path.parent().unwrap()).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn what_is_written_can_be_read() {
        let (_folder, path, store) = store();
        assert_eq!(store.read().unwrap(), Words::default());
        add(&store, "один").unwrap();
        assert_eq!(store.read().unwrap().words, ["один"]);
        assert_eq!(files(&path), ["words.json", "words.lock"]);
    }

    #[test]
    fn a_file_that_cannot_be_understood_stays() {
        let (_folder, path, store) = store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (text, is_new) in [
            ("{\"version\": 1, \"words\": [", false),
            ("", false),
            ("{}", false),
            ("{\"version\": 1, \"words\": 3}", false),
            ("{\"version\": 2, \"other\": []}", true),
        ] {
            fs::write(&path, text).unwrap();
            for error in [store.read().unwrap_err(), add(&store, "x").unwrap_err()] {
                assert_eq!(matches!(error, StoreError::TooNew), is_new, "{text}");
                assert_eq!(matches!(error, StoreError::Broken), !is_new, "{text}");
            }
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn a_damaged_file_can_be_replaced_but_not_a_newer_one() {
        let (_folder, path, store) = store();
        let kept = Words {
            words: vec!["one".to_owned()],
        };
        store.replace(&kept).unwrap();
        fs::write(&path, "damaged").unwrap();
        store.replace(&kept).unwrap();
        assert_eq!(store.read().unwrap(), kept);
        fs::write(&path, "{\"version\": 2}").unwrap();
        assert!(matches!(store.replace(&kept), Err(StoreError::TooNew)));
    }

    #[test]
    fn windows_do_not_overwrite_each_other() {
        let (_folder, path, _) = store();
        thread::scope(|scope| {
            for window in 0..4 {
                let store = Store::<Words>::new(path.clone());
                scope.spawn(move || {
                    for word in 0..10 {
                        add(&store, &format!("{window} {word}")).unwrap();
                    }
                });
            }
        });
        assert_eq!(Store::<Words>::new(path).read().unwrap().words.len(), 40);
    }

    #[test]
    fn a_file_in_use_is_waited_for() {
        let (_folder, path, store) = store();
        add(&store, "one").unwrap();
        let held = File::options()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let waiting = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        assert_eq!(add(&store, "two").unwrap().words, ["one", "two"]);
        waiting.join().unwrap();
        assert_eq!(files(&path), ["words.json", "words.lock"]);
    }

    #[test]
    fn a_failed_write_leaves_nothing_behind() {
        let (_folder, path, store) = store();
        add(&store, "one").unwrap();
        // May be read, but not replaced.
        let held = File::options()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        assert!(matches!(add(&store, "two"), Err(StoreError::Io(_))));
        drop(held);
        assert_eq!(files(&path), ["words.json", "words.lock"]);
        assert_eq!(store.read().unwrap().words, ["one"]);
    }
}
