//! The rights of root, through `sudo` and without a terminal. The password goes in only when `sudo`
//! asks for it, and never into a command: others on the server can read those.

use std::{
    fmt,
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use russh::{Channel, ChannelMsg, client::Msg};
use russh_sftp::client::{Config, SftpSession};
use tokio::time::timeout;

use crate::{
    FileError, Files, Secret,
    file_work::{collect, quoted},
    session::Server,
    storage::Storage,
};

/// What `sudo` says when it wants the password.
const ASKS: &[u8] = b"rmote-asks";
/// What the script says first, as root.
const READY: &[u8] = b"rmote-ready\n";
const NO_FILES: &str = "rmote-none";
/// Some wait a while after a wrong password.
const PATIENCE: Duration = Duration::from_secs(20);
/// Letters of what it says that are kept.
const SAID: usize = 4096;
/// Where systems keep the program that `sshd` starts for files.
const PROGRAMS: &str = "/usr/lib/openssh/sftp-server /usr/libexec/openssh/sftp-server \
    /usr/lib/ssh/sftp-server /usr/libexec/sftp-server /usr/lib/sftp-server \
    /usr/local/libexec/sftp-server /usr/libexec/ssh/sftp-server";

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unraised {
    #[error("sudo asks for a password")]
    NeedsPassword,
    #[error("sudo did not take this password")]
    WrongPassword,
    #[error("You may not use sudo on this server")]
    NotAllowed,
    #[error("sudo on this server works only in a terminal")]
    NeedsTerminal,
    #[error("There is no sudo on this server")]
    NoSudo,
    #[error("The server has no program that gives files to root")]
    NoFiles,
    #[error("{0}")]
    Files(FileError),
}

impl From<Unraised> for FileError {
    fn from(why: Unraised) -> Self {
        match why {
            Unraised::Files(error) => error,
            other => Self::Io(other.to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    Shell,
    /// Where nothing but `su` is allowed.
    Su,
}

struct Inner {
    password: Option<Secret>,
    by: OnceLock<By>,
    /// Too many wrong ones, and some servers lock the user out.
    is_wrong: AtomicBool,
}

/// How to become root on one server. Clones are the same.
#[derive(Clone)]
pub struct Raised(Arc<Inner>);

impl fmt::Debug for Raised {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Raised(…)")
    }
}

impl Raised {
    pub fn new(password: Option<Secret>) -> Self {
        Self(Arc::new(Inner {
            password,
            by: OnceLock::new(),
            is_wrong: AtomicBool::new(false),
        }))
    }

    /// Whether somebody has become root with it. Until then the password may be a wrong one.
    pub fn has_worked(&self) -> bool {
        self.0.by.get().is_some()
    }

    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Runs `script` as root. Gives the channel when it has begun, and what it has said since.
    async fn begin(
        &self,
        server: &Server,
        by: By,
        script: &[u8],
    ) -> Result<(Channel<Msg>, Vec<u8>), Unraised> {
        let lost = || Unraised::Files(FileError::Lost);
        let mut channel = match server.channel_open_session().await {
            Ok(channel) => channel,
            Err(error @ russh::Error::ChannelOpenFailure(_)) => {
                return Err(Unraised::Files(FileError::Refused(error.to_string())));
            }
            Err(_) => return Err(lost()),
        };
        let shell: &[u8] = match by {
            By::Shell => b"sh -c ",
            By::Su => b"su -c ",
        };
        let start = b"env LC_ALL=C sudo -S -p rmote-asks ";
        let command = [&start[..], shell, &quoted(script)].concat();
        channel.exec(true, command).await.map_err(|_| lost())?;
        let (mut said, mut code, mut is_sent) = (Vec::new(), None, false);
        loop {
            match channel.wait().await {
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    said.extend_from_slice(&data);
                    if let Some(at) = find(&said, READY) {
                        return Ok((channel, said.split_off(at + READY.len())));
                    }
                    if let Some(at) = find(&said, ASKS) {
                        said.drain(..at + ASKS.len());
                        if is_sent {
                            self.0.is_wrong.store(true, Ordering::SeqCst);
                        }
                        if let Err(why) = self.is_worth_a_try() {
                            // `sudo` would wait there for another one.
                            let _ = channel.close().await;
                            return Err(why);
                        }
                        let Some(password) = &self.0.password else {
                            let _ = channel.close().await;
                            return Err(Unraised::NeedsPassword);
                        };
                        let line = zeroize::Zeroizing::new(format!("{}\n", password.text()));
                        let sent = channel.data(line.as_bytes()).await;
                        sent.map_err(|_| lost())?;
                        is_sent = true;
                    }
                    let extra = said.len().saturating_sub(SAID);
                    said.drain(..extra);
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                Some(ChannelMsg::Failure) => return Err(Unraised::NotAllowed),
                Some(ChannelMsg::Close) => {
                    let why = why(&String::from_utf8_lossy(&said), code);
                    if why == Unraised::WrongPassword {
                        self.0.is_wrong.store(true, Ordering::SeqCst);
                    }
                    return Err(why);
                }
                Some(_) => {}
                None => return Err(lost()),
            }
        }
    }

    fn is_worth_a_try(&self) -> Result<(), Unraised> {
        if self.0.is_wrong.load(Ordering::SeqCst) {
            return Err(Unraised::WrongPassword);
        }
        Ok(())
    }

    async fn run(
        &self,
        server: &Server,
        script: &[u8],
    ) -> Result<(Channel<Msg>, Vec<u8>), Unraised> {
        self.is_worth_a_try()?;
        let known = self.0.by.get().copied();
        let beginning = async {
            let first = self.begin(server, known.unwrap_or(By::Shell), script).await;
            match first {
                Err(Unraised::NotAllowed) if known.is_none() => {
                    let begun = self.begin(server, By::Su, script).await?;
                    let _ = self.0.by.set(By::Su);
                    Ok(begun)
                }
                Ok(begun) => {
                    let _ = self.0.by.set(known.unwrap_or(By::Shell));
                    Ok(begun)
                }
                first => first,
            }
        };
        let late = || FileError::Io("sudo did not answer in time".to_owned());
        let begun = timeout(PATIENCE, beginning).await;
        begun.unwrap_or_else(|_| Err(Unraised::Files(late())))
    }

    /// What a script of root says, whatever becomes of it.
    pub(crate) async fn say(
        &self,
        server: &Weak<Server>,
        script: &[u8],
        most: usize,
    ) -> Result<Vec<u8>, Unraised> {
        let lost = || Unraised::Files(FileError::Lost);
        let server = server.upgrade().ok_or_else(lost)?;
        let script = [b"echo rmote-ready >&2; ", script].concat();
        let (channel, said) = self.run(&server, &script).await?;
        drop(server);
        let said = collect(channel, said, most).await;
        said.map(|(_, said)| said).map_err(Unraised::Files)
    }

    /// How a command ended that root has run, and the beginning of what it said.
    pub(crate) async fn answer(
        &self,
        server: &Weak<Server>,
        command: &[u8],
        most: usize,
    ) -> Result<(Option<u32>, Vec<u8>), FileError> {
        let server = server.upgrade().ok_or(FileError::Lost)?;
        let script = [b"echo rmote-ready >&2; ", command].concat();
        let (channel, said) = self.run(&server, &script).await?;
        // Whoever closes the connection meanwhile must be able to.
        drop(server);
        collect(channel, said, most).await
    }
}

fn find(all: &[u8], part: &[u8]) -> Option<usize> {
    all.windows(part.len()).position(|it| it == part)
}

/// From what `sudo` said before it gave up.
fn why(said: &str, code: Option<u32>) -> Unraised {
    let has = |words: &[&str]| words.iter().any(|it| said.contains(it));
    if has(&[NO_FILES]) {
        return Unraised::NoFiles;
    }
    if has(&["must have a tty", "terminal is required"]) {
        return Unraised::NeedsTerminal;
    }
    if has(&[
        "not in the sudoers",
        "may not run sudo",
        "is not allowed to",
        "Permission denied",
    ]) {
        return Unraised::NotAllowed;
    }
    if has(&["incorrect password", "Sorry, try again"]) {
        return Unraised::WrongPassword;
    }
    if code == Some(127) {
        return Unraised::NoSudo;
    }
    let last = said.lines().rev().map(str::trim).find(|it| !it.is_empty());
    let last = last.unwrap_or("sudo ended without a word");
    Unraised::Files(FileError::Refused(
        crate::shown(last.as_bytes())
            .trim_end_matches('.')
            .to_owned(),
    ))
}

/// The one of the server first. A name without a folder would be looked for where the user can write.
fn script() -> String {
    let own = r#"$(sed -n "s|^[[:space:]]*Subsystem[[:space:]]*sftp[[:space:]]*\(/[^[:space:]]*\).*|\1|p" /etc/ssh/sshd_config 2>/dev/null)"#;
    format!(
        "for f in {own} {PROGRAMS}; do \
         if [ -x \"$f\" ]; then echo rmote-ready >&2; exec \"$f\"; fi; done; \
         echo {NO_FILES} >&2; exit 3"
    )
}

/// A look at the files of the server as root.
pub(crate) async fn open(
    server: Arc<Server>,
    raised: Raised,
    answer: Duration,
) -> Result<Files, Unraised> {
    let (channel, _) = raised.run(&server, script().as_bytes()).await?;
    let config = Config {
        request_timeout_secs: answer.as_secs(),
        ..Config::default()
    };
    let opening = SftpSession::new_with_config(channel.into_stream(), config);
    let sftp = match timeout(PATIENCE, opening).await {
        Ok(Ok(sftp)) => sftp,
        _ if server.is_closed() => return Err(Unraised::Files(FileError::Lost)),
        _ => return Err(Unraised::NoFiles),
    };
    let storage = Arc::new(Storage::Sftp(sftp));
    Ok(Files::new(storage, Arc::downgrade(&server)).by(raised))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_in_the_folder_of_the_user_is_never_started() {
        // `internal-sftp` is what most servers have there.
        assert!(script().contains(r"\(/[^[:space:]]*\)"));
        assert!(PROGRAMS.split_whitespace().all(|it| it.starts_with('/')));
        // It goes through the shell of root, whichever that is.
        assert!(!script().contains('\''));
    }
}
