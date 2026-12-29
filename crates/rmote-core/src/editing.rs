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
        let folder = env::temp_dir()
            .join("RMote")
            .join(format!("{}-{number}", process::id()));
        let made = folder.clone();
        // One with this number is from a run long ago.
        let making = aside(move || {
            let _ = fs::remove_dir_all(&made);
            fs::create_dir_all(&made)
        });
        making.await?;
        let mut this = Self {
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
        std::thread::spawn(move || fs::remove_dir_all(folder));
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
