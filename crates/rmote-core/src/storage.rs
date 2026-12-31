//! Where files are, and the few things that can be done there. Everything else is made of them, so
//! it is the same for SFTP and FTP.

use std::io;

use russh_sftp::{
    client::{SftpSession, error::Error as SftpError, fs::File},
    protocol::{FileAttributes, FileType, OpenFlags},
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::{
    FileError, Kind, RemotePath,
    ftp::{Down, Ftp, Up},
};

/// What is known about a file or a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct About {
    pub(crate) kind: Kind,
    pub(crate) size: u64,
    /// Seconds since 1970.
    pub(crate) modified: Option<u32>,
    /// Who may do what, without the kind.
    pub(crate) mode: Option<u32>,
    pub(crate) owner: Option<String>,
    pub(crate) group: Option<String>,
    /// Where a link leads, in the words of the server.
    pub(crate) leads_to: Option<Vec<u8>>,
    /// Some servers of FTP do not tell it.
    pub(crate) has_size: bool,
}

impl About {
    /// The numbers of the user and the group.
    pub(crate) fn numbers(&self) -> Option<(u32, u32)> {
        let number = |who: &Option<String>| who.as_ref()?.parse().ok();
        Some((number(&self.owner)?, number(&self.group)?))
    }
}

impl Default for About {
    fn default() -> Self {
        Self {
            kind: Kind::Other,
            size: 0,
            modified: None,
            mode: None,
            owner: None,
            group: None,
            leads_to: None,
            has_size: true,
        }
    }
}

impl From<&FileAttributes> for About {
    fn from(about: &FileAttributes) -> Self {
        let number = |number: Option<u32>| number.map(|number| number.to_string());
        Self {
            kind: match about.file_type() {
                FileType::Dir => Kind::Folder,
                FileType::File => Kind::File,
                FileType::Symlink => Kind::Link,
                FileType::Other => Kind::Other,
            },
            size: about.len(),
            modified: about.mtime,
            mode: about.permissions.map(|mode| mode & 0o7777),
            owner: number(about.uid),
            group: number(about.gid),
            ..Self::default()
        }
    }
}

pub(crate) enum Storage {
    Sftp(SftpSession),
    Ftp(Ftp),
}

fn rights(mode: Option<u32>) -> FileAttributes {
    FileAttributes {
        permissions: mode.map(|mode| mode & 0o7777),
        ..FileAttributes::empty()
    }
}

impl Storage {
    /// Behind links.
    pub(crate) async fn about(&self, path: &RemotePath) -> Result<About, FileError> {
        match self {
            Self::Sftp(sftp) => Ok((&sftp.metadata(path.as_bytes()).await?).into()),
            Self::Ftp(ftp) => ftp.about(path).await,
        }
    }

    pub(crate) async fn about_itself(&self, path: &RemotePath) -> Result<About, FileError> {
        match self {
            Self::Sftp(sftp) => Ok((&sftp.symlink_metadata(path.as_bytes()).await?).into()),
            Self::Ftp(ftp) => ftp.about_itself(path).await,
        }
    }

    pub(crate) async fn is_there(&self, path: &RemotePath) -> Result<bool, FileError> {
        let about = match self {
            Self::Sftp(_) => self.about_itself(path).await,
            // The other question may need a list of everything beside it.
            Self::Ftp(ftp) => return ftp.is_there(path).await,
        };
        match about {
            Ok(_) => Ok(true),
            Err(FileError::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Before something else takes its place: where it really is, and what it is with its rights.
    pub(crate) async fn behind(&self, path: &RemotePath) -> Result<(RemotePath, About), FileError> {
        match self {
            Self::Sftp(_) => Ok((self.find(path).await?, self.about(path).await?)),
            Self::Ftp(ftp) => ftp.behind(path).await,
        }
    }

    /// The links in a folder that a list may have shown as what they lead to.
    pub(crate) async fn links(&self, folder: &RemotePath) -> Result<Vec<Vec<u8>>, FileError> {
        match self {
            Self::Sftp(_) => Ok(Vec::new()),
            Self::Ftp(ftp) => ftp.links(folder).await,
        }
    }

    /// Without dots, and without links as far as the server tells of them.
    pub(crate) async fn find(&self, path: &RemotePath) -> Result<RemotePath, FileError> {
        match self {
            Self::Sftp(sftp) => {
                let found = sftp.canonicalize(path.as_bytes()).await?;
                Ok(RemotePath::new(found.into_bytes()))
            }
            Self::Ftp(ftp) => Ok(ftp.find(path)),
        }
    }

    /// In the order of the server. A name with `/` would lead somewhere else.
    pub(crate) async fn list(
        &self,
        folder: &RemotePath,
    ) -> Result<Vec<(Vec<u8>, About)>, FileError> {
        match self {
            Self::Sftp(sftp) => {
                let entries = sftp.read_dir(folder.as_bytes()).await?;
                let entries = entries
                    .map(|entry| (entry.file_name().into_bytes(), (&entry.metadata()).into()));
                let is_name =
                    |name: &[u8]| !matches!(name, b"" | b"." | b"..") && !name.contains(&b'/');
                Ok(entries.filter(|(name, _)| is_name(name)).collect())
            }
            Self::Ftp(ftp) => ftp.list(folder).await,
        }
    }

    pub(crate) async fn make_folder(&self, path: &RemotePath) -> Result<(), FileError> {
        let made = match self {
            Self::Sftp(sftp) => sftp.create_dir(path.as_bytes()).await.map_err(Into::into),
            Self::Ftp(ftp) => ftp.order(b"MKD", path).await,
        };
        match made {
            // Servers do not say why.
            Err(FileError::Refused(_)) if self.is_there(path).await? => Err(FileError::Exists),
            made => made,
        }
    }

    /// Without a look whether something has the name already.
    pub(crate) async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), FileError> {
        match self {
            Self::Sftp(sftp) => Ok(sftp.rename(from.as_bytes(), to.as_bytes()).await?),
            Self::Ftp(ftp) => ftp.rename(from, to).await,
        }
    }

    /// In one step, in the place of what is there. `false` when the server cannot do that.
    pub(crate) async fn put_over(
        &self,
        from: &RemotePath,
        to: &RemotePath,
    ) -> Result<bool, FileError> {
        match self {
            Self::Sftp(sftp) => Ok(sftp.posix_rename(from.as_bytes(), to.as_bytes()).await?),
            Self::Ftp(_) => Ok(false),
        }
    }

    pub(crate) async fn remove_file(&self, path: &RemotePath) -> Result<(), FileError> {
        match self {
            Self::Sftp(sftp) => Ok(sftp.remove_file(path.as_bytes()).await?),
            Self::Ftp(ftp) => ftp.order(b"DELE", path).await,
        }
    }

    pub(crate) async fn remove_folder(&self, path: &RemotePath) -> Result<(), FileError> {
        match self {
            Self::Sftp(sftp) => Ok(sftp.remove_dir(path.as_bytes()).await?),
            Self::Ftp(ftp) => ftp.order(b"RMD", path).await,
        }
    }

    /// Something called a folder may be a link to one, and what it leads to has to stay. Over FTP
    /// nobody tells, but a link can be deleted like a file, and a folder never. When that fails, the
    /// server has to show that it is a folder, or it stays as it is.
    pub(crate) async fn was_only_a_link(&self, path: &RemotePath) -> Result<bool, FileError> {
        match self {
            Self::Sftp(_) => Ok(false),
            Self::Ftp(ftp) => match ftp.order(b"DELE", path).await {
                Ok(()) => Ok(true),
                Err(error @ (FileError::Lost | FileError::Io(_))) => Err(error),
                Err(_) if ftp.is_real_folder(path).await? => Ok(false),
                Err(_) => Err(FileError::Refused(
                    "it does not delete this link, and what the link leads to stays".to_owned(),
                )),
            },
        }
    }

    pub(crate) async fn set_mode(&self, path: &RemotePath, mode: u32) -> Result<(), FileError> {
        match self {
            Self::Sftp(sftp) => Ok(sftp
                .set_metadata(path.as_bytes(), rights(Some(mode)))
                .await?),
            Self::Ftp(ftp) => ftp.set_mode(path, mode & 0o7777).await,
        }
    }

    /// Free and all bytes of the disk.
    pub(crate) async fn room(&self, folder: &RemotePath) -> Result<Option<(u64, u64)>, FileError> {
        let Self::Sftp(sftp) = self else {
            return Ok(None);
        };
        let disk = sftp.fs_info(folder.as_bytes()).await?;
        Ok(disk.map(|disk| {
            let bytes = |blocks: u64| blocks.saturating_mul(disk.fragment_size);
            (bytes(disk.blocks_avail), bytes(disk.blocks))
        }))
    }

    pub(crate) async fn read(&self, path: &RemotePath) -> Result<Source, FileError> {
        Ok(match self {
            Self::Sftp(sftp) => Source::Sftp(sftp.open(path.as_bytes()).await?),
            Self::Ftp(ftp) => Source::Ftp(ftp.read(path).await?),
        })
    }

    /// A new file. Nothing has this name yet.
    pub(crate) async fn create(
        &self,
        path: &RemotePath,
        mode: Option<u32>,
    ) -> Result<Sink, FileError> {
        Ok(match self {
            Self::Sftp(sftp) => {
                let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
                let opened =
                    sftp.open_with_flags_and_attributes(path.as_bytes(), flags, rights(mode));
                Sink::Sftp(Box::new(opened.await?))
            }
            Self::Ftp(ftp) => Sink::Ftp(Box::new(ftp.write(path).await?)),
        })
    }
}

/// A file of a server that is read.
pub(crate) enum Source {
    Sftp(File),
    Ftp(Down),
}

impl Source {
    /// `0` is the end.
    pub(crate) async fn read(&mut self, piece: &mut [u8]) -> Result<usize, FileError> {
        match self {
            Self::Sftp(file) => file.read(piece).await.map_err(far),
            Self::Ftp(down) => down.read(piece).await,
        }
    }
}

/// A file of a server that is written.
pub(crate) enum Sink {
    Sftp(Box<File>),
    Ftp(Box<Up>),
}

impl Sink {
    pub(crate) async fn write(&mut self, piece: &[u8]) -> Result<(), FileError> {
        match self {
            Self::Sftp(file) => file.write_all(piece).await.map_err(far),
            Self::Ftp(up) => up.write(piece).await,
        }
    }

    /// Whose it is and who may do what, by the open file: its name may lead elsewhere by now.
    pub(crate) async fn give(
        &self,
        (user, group): (u32, u32),
        mode: Option<u32>,
    ) -> Result<(), FileError> {
        let Self::Sftp(file) = self else {
            return Ok(());
        };
        let owner = FileAttributes {
            uid: Some(user),
            gid: Some(group),
            ..FileAttributes::empty()
        };
        file.set_metadata(owner).await?;
        if mode.is_some() {
            // Another owner takes some of them away.
            file.set_metadata(rights(mode)).await?;
        }
        Ok(())
    }

    /// Only now the server has confirmed every piece.
    pub(crate) async fn finish(self) -> Result<(), FileError> {
        match self {
            Self::Sftp(file) => file.close().await.map_err(far),
            Self::Ftp(up) => up.finish().await,
        }
    }
}

/// The library packs the errors of the server into those of files.
fn far(error: io::Error) -> FileError {
    let inner = error.get_ref();
    match inner.and_then(|inner| inner.downcast_ref::<SftpError>()) {
        Some(error) => error.clone().into(),
        None => FileError::Refused(crate::shown(error.to_string().as_bytes())),
    }
}
