//! What a server does with its files by itself: copying, packing, and moving to another disk. The
//! protocol for files knows nothing of it, so programs of the server do it.

use std::sync::Weak;

use russh::ChannelMsg;
use russh_sftp::protocol::{FileAttributes, OpenFlags};

use crate::{
    FileError, Files, RemotePath,
    files::{is_there, on_net},
    session::Server,
    shown,
    transfer::numbered,
};

/// More of what a program says is not read.
const SAID: usize = 4096;

/// One word for the shell of a server, whatever is in it.
pub fn quoted(word: &[u8]) -> Vec<u8> {
    let mut quoted = vec![b'\''];
    for byte in word {
        match byte {
            b'\'' => quoted.extend(br"'\''"),
            // Between the quotes fish would read it together with what follows.
            b'\\' => quoted.extend(br"'\\'"),
            _ => quoted.push(*byte),
        }
    }
    quoted.push(b'\'');
    quoted
}

/// Every path begins with `/` or `./`, so none is taken for an option.
fn command(start: &str, words: &[&[u8]]) -> Vec<u8> {
    let mut command = start.as_bytes().to_vec();
    for word in words {
        command.push(b' ');
        command.extend(quoted(word));
    }
    command
}

async fn run(server: &Weak<Server>, command: Vec<u8>) -> Result<(), FileError> {
    let (code, said) = answer(server, command, SAID).await?;
    if code == Some(0) {
        return Ok(());
    }
    let mut lines = said.split(|byte| *byte == b'\n').map(shown);
    let why = lines.find(|line| !line.trim().is_empty());
    let why = why.unwrap_or_else(|| "the command failed".to_owned());
    Err(FileError::Refused(
        why.trim().trim_end_matches('.').to_owned(),
    ))
}

/// How a command ended, and the beginning of what it said.
pub(crate) async fn answer(
    server: &Weak<Server>,
    command: Vec<u8>,
    most: usize,
) -> Result<(Option<u32>, Vec<u8>), FileError> {
    let server = server.upgrade().ok_or(FileError::Lost)?;
    let mut channel = match server.channel_open_session().await {
        Ok(channel) => channel,
        Err(error @ russh::Error::ChannelOpenFailure(_)) => {
            return Err(FileError::Refused(error.to_string()));
        }
        Err(_) => return Err(FileError::Lost),
    };
    // Whoever closes the connection meanwhile must be able to.
    drop(server);
    let asked = channel.exec(true, command).await;
    asked.map_err(|_| FileError::Lost)?;
    let (mut said, mut code) = (Vec::new(), None);
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                let room = most.saturating_sub(said.len()).min(data.len());
                said.extend_from_slice(&data[..room]);
            }
            Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
            Some(ChannelMsg::Failure) => {
                let why = "it runs no commands for this user".to_owned();
                return Err(FileError::Refused(why));
            }
            Some(ChannelMsg::Close) => return Ok((code, said)),
            Some(_) => {}
            None => return Err(FileError::Lost),
        }
    }
}

impl RemotePath {
    /// What a shell has to be told to go there.
    pub fn command_to_go(&self) -> Option<String> {
        let command = [b"cd ", &*quoted(self.as_bytes())].concat();
        String::from_utf8(command).ok()
    }
}

impl Files {
    /// An empty one. Never replaces anything.
    pub fn make_file(
        &self,
        path: &RemotePath,
    ) -> impl Future<Output = Result<(), FileError>> + Send + use<> {
        let (sftp, path) = (self.sftp.clone(), path.clone());
        on_net(async move {
            if is_there(&sftp, &path).await? {
                return Err(FileError::Exists);
            }
            let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
            let file = sftp.open_with_flags(path.as_bytes(), flags).await?;
            file.close()
                .await
                .map_err(|error| FileError::Io(error.to_string()))
        })
    }

    /// Who may read, change and run it, as in `chmod`.
    pub fn set_mode(
        &self,
        path: &RemotePath,
        mode: u32,
    ) -> impl Future<Output = Result<(), FileError>> + Send + use<> {
        let (sftp, path) = (self.sftp.clone(), path.clone());
        on_net(async move {
            let attributes = FileAttributes {
                permissions: Some(mode & 0o7777),
                ..FileAttributes::empty()
            };
            Ok(sftp.set_metadata(path.as_bytes(), attributes).await?)
        })
    }

    /// Into `folder`, with everything inside. A name that is taken there gets a number.
    pub fn copy(
        &self,
        from: Vec<RemotePath>,
        folder: &RemotePath,
    ) -> impl Future<Output = Result<(), FileError>> + Send + use<> {
        let (files, folder) = (self.clone(), folder.clone());
        on_net(async move {
            for from in from {
                files.not_into_itself(&from, &folder).await?;
                let to = files
                    .free_name(&folder.join(from.name().unwrap_or(b"_")))
                    .await?;
                let words = [from.as_bytes(), to.as_bytes()];
                run(&files.server, command("cp -a", &words)).await?;
            }
            Ok(())
        })
    }

    /// Into `folder`. Never replaces anything.
    pub fn move_to(
        &self,
        from: Vec<RemotePath>,
        folder: &RemotePath,
    ) -> impl Future<Output = Result<(), FileError>> + Send + use<> {
        let (files, folder) = (self.clone(), folder.clone());
        on_net(async move {
            for from in from {
                files.not_into_itself(&from, &folder).await?;
                let to = folder.join(from.name().unwrap_or(b"_"));
                if to == from {
                    continue;
                }
                if is_there(&files.sftp, &to).await? {
                    return Err(FileError::Exists);
                }
                let moved = files.sftp.rename(from.as_bytes(), to.as_bytes()).await;
                match moved.map_err(FileError::from) {
                    // It may be on another disk, and servers do not say so.
                    Err(FileError::Refused(_)) => {
                        let words = [from.as_bytes(), to.as_bytes()];
                        run(&files.server, command("mv", &words)).await?;
                    }
                    moved => moved?,
                }
            }
            Ok(())
        })
    }

    /// Into one file in `folder`, where all `names` are. Tells its name.
    pub fn pack(
        &self,
        folder: &RemotePath,
        names: Vec<Vec<u8>>,
    ) -> impl Future<Output = Result<Vec<u8>, FileError>> + Send + use<> {
        let (files, folder) = (self.clone(), folder.clone());
        on_net(async move {
            let first = match &names[..] {
                [one] => one.clone(),
                _ => folder.name().unwrap_or(b"files").to_vec(),
            };
            let archive = files
                .free_name(&folder.join(&[&first[..], b".tar.gz"].concat()))
                .await?;
            let names: Vec<_> = names
                .iter()
                .map(|name| [b"./", &name[..]].concat())
                .collect();
            let mut words = vec![archive.as_bytes(), b"-C", folder.as_bytes()];
            words.extend(names.iter().map(Vec::as_slice));
            let packed = run(&files.server, command("tar -czf", &words)).await;
            if packed.is_err() {
                // Half an archive looks like a whole one.
                let _ = files.sftp.remove_file(archive.as_bytes()).await;
            }
            packed?;
            Ok(archive.name().unwrap_or_default().to_vec())
        })
    }

    /// Free and all bytes of the disk with this folder. `None` when the server does not tell.
    pub fn room(
        &self,
        folder: &RemotePath,
    ) -> impl Future<Output = Result<Option<(u64, u64)>, FileError>> + Send + use<> {
        let (sftp, folder) = (self.sftp.clone(), folder.clone());
        on_net(async move {
            let disk = sftp.fs_info(folder.as_bytes()).await?;
            Ok(disk.map(|disk| {
                let bytes = |blocks: u64| blocks.saturating_mul(disk.fragment_size);
                (bytes(disk.blocks_avail), bytes(disk.blocks))
            }))
        })
    }

    async fn free_name(&self, path: &RemotePath) -> Result<RemotePath, FileError> {
        for number in 1.. {
            let path = numbered(path, number);
            if !is_there(&self.sftp, &path).await? {
                return Ok(path);
            }
        }
        Err(FileError::Exists)
    }

    /// Links are followed first: they may lead back.
    async fn not_into_itself(
        &self,
        from: &RemotePath,
        folder: &RemotePath,
    ) -> Result<(), FileError> {
        let folder = self.sftp.canonicalize(folder.as_bytes()).await?;
        let above = match from.parent() {
            Some(above) => self.sftp.canonicalize(above.as_bytes()).await?.into_bytes(),
            None => Vec::new(),
        };
        let from = RemotePath::new(above).join(from.name().unwrap_or_default());
        let rest = folder.as_bytes().strip_prefix(from.as_bytes());
        match rest {
            Some(rest) if rest.is_empty() || rest[0] == b'/' => {
                let why = "A folder cannot go into itself".to_owned();
                Err(FileError::Io(why))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_names_stay_one_word() {
        assert_eq!(quoted(b"a b"), b"'a b'");
        assert_eq!(quoted(b"$(rm -rf /)\n;"), b"'$(rm -rf /)\n;'");
        assert_eq!(quoted(b"it's"), br"'it'\''s'");
        // In fish a backslash means something between the quotes, too.
        assert_eq!(quoted(br"a\b"), br"'a'\\'b'");
        assert_eq!(quoted(br"\'; id"), br"''\\''\''; id'");
        assert_eq!(quoted(b"caf\xe9"), b"'caf\xe9'");
        assert_eq!(command("cp -a", &[b"/a b", b"/c"]), b"cp -a '/a b' '/c'");
    }
}
