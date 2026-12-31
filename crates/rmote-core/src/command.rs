//! What the user may do with the services and containers of a server, and what those have written.

use std::time::Duration;

use crate::{Raised, Session, Unraised};

/// Some services take their time to stop.
const PATIENCE: Duration = Duration::from_secs(60);
const LOG_PATIENCE: Duration = Duration::from_secs(15);
/// Lines and letters of what they have written.
const LINES: usize = 400;
const LETTERS: usize = 60_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Thing {
    /// Of systemd, without `.service`.
    Service(String),
    Container {
        /// `docker` or `podman`
        tool: String,
        id: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Start,
    Stop,
    Restart,
}

impl Act {
    fn word(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }
}

/// Why nothing came of it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Undone {
    /// Root could do it.
    #[error("{0}")]
    NeedsRoot(String),
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Unraised(Unraised),
    /// It may still happen.
    #[error("The server did not answer in time")]
    Unknown,
}

/// What a service or a container has written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub text: String,
    /// The server keeps something back from this user.
    pub is_partial: bool,
}

impl Thing {
    /// `None` for a name that no service and no container has. It would be a word of the shell.
    fn is_sound(&self) -> Option<()> {
        let fits = |name: &str, signs: &str| {
            let is_fine = |it: char| it.is_ascii_alphanumeric() || signs.contains(it);
            !name.is_empty() && !name.starts_with('-') && name.chars().all(is_fine)
        };
        let is_sound = match self {
            Self::Service(name) => fits(name, "@._:-\\"),
            Self::Container { tool, id } => {
                ["docker", "podman"].contains(&&**tool) && fits(id, "_.-")
            }
        };
        is_sound.then_some(())
    }

    fn acting(&self, act: Act) -> Option<String> {
        self.is_sound()?;
        let word = act.word();
        let command = match self {
            Self::Service(name) => format!("systemctl --no-ask-password {word} '{name}.service'"),
            Self::Container { tool, id } => format!("{tool} {word} '{id}'"),
        };
        Some(format!(
            "export LC_ALL=C\nsaid=$({command} 2>&1)\ncode=$?\n\
             printf '\\n@code\\n%s\\n@said\\n%s\\n' \"$code\" \"$said\"\n"
        ))
    }

    fn reading(&self) -> Option<String> {
        self.is_sound()?;
        let command = match self {
            Self::Service(name) => {
                format!("journalctl -u '{name}.service' -n {LINES} --no-pager -o short-iso")
            }
            Self::Container { tool, id } => format!("{tool} logs --tail {LINES} '{id}'"),
        };
        Some(format!(
            "export LC_ALL=C\nprintf '\\n@log\\n'\n{command} 2>&1 | tail -c {LETTERS}\n"
        ))
    }
}

fn wants_root(said: &str) -> bool {
    const SIGNS: [&str; 6] = [
        "nteractive authentication required",
        "uthentication is required",
        "ccess denied",
        "ermission denied",
        "peration not permitted",
        "not seeing messages",
    ];
    SIGNS.iter().any(|sign| said.contains(sign))
}

/// From the answer of [`Thing::acting`]. Whatever a shell says before is not part of it.
fn done(said: &str) -> Result<(), Undone> {
    let (_, rest) = said.rsplit_once("\n@code\n").ok_or(Undone::Unknown)?;
    let (code, why) = rest.split_once("\n@said\n").ok_or(Undone::Unknown)?;
    if code.trim() == "0" {
        return Ok(());
    }
    let mut lines = why.lines().map(str::trim).filter(|line| !line.is_empty());
    let line = lines.next().unwrap_or("It gave no reason").to_owned();
    Err(if wants_root(why) {
        Undone::NeedsRoot(line)
    } else {
        Undone::Refused(line)
    })
}

fn written(said: &str) -> Option<Written> {
    let (_, text) = said.split_once("\n@log\n")?;
    let is_hint = |line: &&str| line.starts_with("Hint:") || line.starts_with("      ");
    let is_partial = text.lines().take(4).any(wants_root);
    // The hint of the journal is told by the window in its own words.
    let hints = if is_partial {
        text.lines().take_while(is_hint).count()
    } else {
        0
    };
    let lines: Vec<_> = text.lines().skip(hints).collect();
    Some(Written {
        text: lines.join("\n").trim_end().to_owned(),
        is_partial,
    })
}

impl Session {
    pub fn act(
        &self,
        thing: &Thing,
        act: Act,
        raised: Option<&Raised>,
    ) -> impl Future<Output = Result<(), Undone>> + Send + use<> {
        let asking = thing
            .acting(act)
            .map(|script| self.run_as(script, PATIENCE, raised));
        async move {
            let Some(asking) = asking else {
                return Err(Undone::Refused("Its name is not a usual one".to_owned()));
            };
            done(
                &asking
                    .await
                    .map_err(Undone::Unraised)?
                    .ok_or(Undone::Unknown)?,
            )
        }
    }

    /// The last lines.
    pub fn written_by(
        &self,
        thing: &Thing,
        raised: Option<&Raised>,
    ) -> impl Future<Output = Result<Written, Undone>> + Send + use<> {
        let asking = thing
            .reading()
            .map(|script| self.run_as(script, LOG_PATIENCE, raised));
        async move {
            let Some(asking) = asking else {
                return Err(Undone::Refused("Its name is not a usual one".to_owned()));
            };
            let said = asking.await.map_err(Undone::Unraised)?;
            said.as_deref().and_then(written).ok_or(Undone::Unknown)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_name_becomes_a_command() {
        let service = |name: &str| Thing::Service(name.to_owned()).acting(Act::Stop);
        for name in ["", "-H", "a b", "a;reboot", "a'b", "$(id)", "a\nb", "a/b"] {
            assert_eq!(service(name), None, "{name}");
        }
        assert!(
            service("getty@tty1")
                .unwrap()
                .contains(" stop 'getty@tty1.service'")
        );
        assert!(service("dev-disk-by\\x2duuid").is_some());
        let container = |tool: &str, id: &str| {
            let (tool, id) = (tool.to_owned(), id.to_owned());
            Thing::Container { tool, id }.reading()
        };
        assert_eq!(container("rm", "abc"), None);
        assert_eq!(container("docker", "a b"), None);
        assert!(
            container("podman", "0af3")
                .unwrap()
                .contains("podman logs --tail 400 '0af3'")
        );
    }

    #[test]
    fn why_it_did_not_work() {
        assert_eq!(done("hello\n@code\n0\n@said\n\n"), Ok(()));
        let said = "\n@code\n1\n@said\nFailed to stop nginx.service: Interactive authentication \
                    required.\nSee system logs\n";
        assert!(matches!(done(said), Err(Undone::NeedsRoot(why)) if why.contains("nginx")));
        let said = "\n@code\n5\n@said\nFailed to start x.service: Unit x.service not found.\n";
        assert!(matches!(done(said), Err(Undone::Refused(_))));
        assert_eq!(done("command not found"), Err(Undone::Unknown));
    }

    #[test]
    fn what_the_journal_keeps_back() {
        let said = "\n@log\nHint: You are currently not seeing messages from other users and the \
                    system.\n      Users in groups 'adm' can see all messages.\n\
                    2026-12-31T10:00:00 web nginx[7]: started\n";
        let log = written(said).unwrap();
        assert!(log.is_partial);
        assert_eq!(log.text, "2026-12-31T10:00:00 web nginx[7]: started");
        let log = written("\n@log\nHint: this is a program\n@log\nmore\n").unwrap();
        assert_eq!((log.text.lines().count(), log.is_partial), (3, false));
        assert_eq!(written("nothing"), None);
    }
}
