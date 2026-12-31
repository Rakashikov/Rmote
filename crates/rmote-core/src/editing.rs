//! A file of a server that is open in a program here. What is saved goes back.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use crate::{
    Clash, FileError, Files, Outcome, Progress, RemotePath,
    files::on_net,
    session,
    transfer::{download, here, upload},
};

/// Tells folders of this run apart.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// What a file looked like, here or there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp<T> {
    size: u64,
    time: Option<T>,
}

/// Its copy here goes with it.
pub struct Editing {
    /// Held open, so that another RMote knows that the folder is in use.
    _lock: fs::File,
    folder: PathBuf,
    file: PathBuf,
    remote: RemotePath,
    /// The copy as it was sent or fetched last.
    here: Stamp<SystemTime>,
    there: Stamp<u32>,
    /// The copy at the last look.
    seen: Option<Stamp<SystemTime>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saved {
    /// Nothing is new.
    Same,
    Sent,
    /// Somebody has changed it on the server meanwhile. Nothing was sent.
    ChangedThere,
}

impl Editing {
    /// Fetches it into a folder of its own.
    pub async fn begin(files: &Files, remote: &RemotePath) -> Result<Self, FileError> {
        let there = there(files, remote).await?;
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = place().join(format!("{}-{number}", process::id()));
        let made = folder.clone();
        // One with this number is from a run long ago.
        let making = aside(move || {
            let _ = fs::remove_dir_all(&made);
            fs::create_dir_all(place())?;
            let lock = hold(&made)?;
            fs::create_dir(&made)?;
            Ok(lock)
        });
        let lock = making.await?;
        let mut this = Self {
            _lock: lock,
            file: folder.join(crate::safe_name(remote.name().unwrap_or_default())),
            folder,
            remote: remote.clone(),
            here: Stamp {
                size: 0,
                time: None,
            },
            there,
            seen: None,
        };
        let told = Arc::new(Progress::default());
        let done = download(files, remote, &this.folder, Clash::Ask, &told).await?;
        if done != Outcome::Done {
            return Err(FileError::Exists);
        }
        this.mark_as_foreign();
        this.here = this.look_here().await?;
        Ok(this)
    }

    /// Windows then warns before it runs something, as with downloads of a browser.
    fn mark_as_foreign(&self) {
        let mut mark = self.file.clone().into_os_string();
        mark.push(":Zone.Identifier");
        // Not every disk has a place for it.
        let _ = fs::write(mark, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// For a look only: a program that saves is told that it cannot.
    pub fn protect(&self) -> io::Result<()> {
        let mut rights = fs::metadata(&self.file)?.permissions();
        rights.set_readonly(true);
        fs::set_permissions(&self.file, rights)
    }

    pub fn remote(&self) -> &RemotePath {
        &self.remote
    }

    async fn look_here(&self) -> Result<Stamp<SystemTime>, FileError> {
        let file = self.file.clone();
        let looking = aside(move || {
            let about = fs::metadata(&file)?;
            io::Result::Ok(Stamp {
                size: about.len(),
                time: about.modified().ok(),
            })
        });
        looking.await
    }

    /// Whether a program here has saved something that is not on the server yet.
    pub async fn is_changed(&self) -> bool {
        // Some programs delete the old one first.
        let now = self.look_here().await;
        now.is_ok_and(|now| now != self.here)
    }

    /// The same, but only when it has not changed since the last look: somebody may still write.
    pub async fn has_settled(&mut self) -> bool {
        let now = self.look_here().await.ok();
        let before = std::mem::replace(&mut self.seen, now);
        now.is_some_and(|now| now != self.here) && now == before
    }

    /// Sends what was saved. `anyway` also over the change of somebody else.
    pub async fn send(&mut self, files: &Files, anyway: bool) -> Result<Saved, FileError> {
        let now = self.look_here().await?;
        if now == self.here {
            return Ok(Saved::Same);
        }
        match there(files, &self.remote).await {
            Ok(there) if there != self.there && !anyway => return Ok(Saved::ChangedThere),
            // It comes back.
            Ok(_) | Err(FileError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let told = Arc::new(Progress::default());
        upload(files, &self.file, &self.remote, Clash::Replace, &told).await?;
        // Saved again meanwhile, it is new again.
        self.here = now;
        let seen = there(files, &self.remote).await?;
        self.there = if seen.size == now.size {
            seen
        } else {
            // Somebody else was right behind. The next time it asks.
            Stamp {
                size: now.size,
                time: None,
            }
        };
        Ok(Saved::Sent)
    }
}

impl Drop for Editing {
    fn drop(&mut self) {
        // A program may still hold it. Windows tidies up this place, too.
        let folder = std::mem::take(&mut self.folder);
        std::thread::spawn(move || {
            if fs::remove_dir_all(&folder).is_ok() {
                // By now nobody holds it any more. Else the next start takes it away.
                let _ = fs::remove_file(lock_of(&folder));
            }
        });
    }
}

fn place() -> PathBuf {
    env::temp_dir().join("RMote")
}

fn lock_of(folder: &Path) -> PathBuf {
    folder.with_extension("lock")
}

/// Nobody can delete it before it is let go, or before the program has ended in any way.
fn hold(folder: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    options.open(lock_of(folder))
}

/// Deletes the copies that a run has left behind which did not end as it should. There may be files
/// of root among them. Takes a moment.
pub fn delete_old_copies() {
    delete_old_in(&place());
}

fn delete_old_in(place: &Path) {
    let Ok(all) = fs::read_dir(place) else { return };
    for path in all.flatten().map(|entry| entry.path()) {
        if path.extension().is_some_and(|it| it == "lock") {
            if !path.with_extension("").exists() {
                let _ = fs::remove_file(&path);
            }
            continue;
        }
        // The lock of one that is in use cannot be opened.
        if let Ok(lock) = hold(&path) {
            let is_gone = fs::remove_dir_all(&path).is_ok();
            drop(lock);
            if is_gone {
                let _ = fs::remove_file(lock_of(&path));
            }
        }
    }
}

/// On a thread for the disk, wherever somebody waits for it.
async fn aside<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, FileError> {
    on_net(async move { session::aside(work).await.map_err(here) }).await
}

async fn there(files: &Files, path: &RemotePath) -> Result<Stamp<u32>, FileError> {
    let about = files.look(path).await?;
    Ok(Stamp {
        size: about.size,
        time: about.modified,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

    use super::*;

    #[test]
    fn old_copies_go_and_those_in_use_stay() {
        let place = tempfile::tempdir().unwrap();
        let [old, used] = ["7-0", "8-0"].map(|name| place.path().join(name));
        for folder in [&old, &used] {
            fs::create_dir(folder).unwrap();
            fs::write(folder.join("shadow"), "secret").unwrap();
        }
        let lock = hold(&used).unwrap();
        delete_old_in(place.path());
        assert!(!old.exists() && used.exists());
        drop(lock);
        delete_old_in(place.path());
        assert_eq!(fs::read_dir(place.path()).unwrap().count(), 0);
    }
}
