//! Asks a second, unseen shell what a command line could go on with.

use std::{collections::HashSet, fmt::Write as _, pin::Pin, sync::Weak, time::Duration};

use russh::{ChannelMsg, Sig};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

use crate::session::Server;

/// The shell of the user hands over to it, whatever that shell is.
pub(crate) const COMMAND: &str = "exec bash --norc --noprofile";
const SCRIPT: &str = include_str!("completion.bash");
/// For its beginning, with all the rules that it reads.
const START: Duration = Duration::from_secs(5);
/// Nobody waits longer for an answer.
const PATIENCE: Duration = Duration::from_secs(1);
/// So often in a row it may begin anew after a rule that hangs.
const TRIES: usize = 3;
/// So many are offered.
const MOST: usize = 300;
/// An answer that has more bytes is none.
const LONGEST: usize = 1024 * 1024;
/// With these the shell would begin another command, or put something else in their place.
const RUNS: &[char] = &[';', '|', '&', '<', '>', '(', ')', '$', '`', '\n', '\r'];
/// The rules of these connect to other computers.
const ELSEWHERE: &[&str] = &[
    "scp",
    "rsync",
    "sftp",
    "ssh",
    "sshfs",
    "ssh-copy-id",
    "mosh",
];

/// One command, without anything that stands before or after it on the line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// Without their quotes. The name of the command is the first one.
    pub words: Vec<String>,
    /// Which of them is being typed. It ends where the cursor is.
    pub at: usize,
    /// Where the shell is.
    pub folder: Option<Vec<u8>>,
    /// The command takes files, even if its rule does not say so.
    pub takes_files: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offered {
    pub text: String,
    /// Folders end with a slash.
    pub is_file: bool,
}

impl Asked {
    /// Some rules run what looks like a command, and some connect to the server in the line.
    fn is_harmless(&self) -> bool {
        let is_plain = |word: &String| !word.contains(RUNS);
        let runs = ["$(", "`", "<(", ">("];
        let is_data = |word: &String| runs.iter().all(|sign| !word.contains(sign));
        let name = self.words.first().map_or("", String::as_str);
        let name = name.rsplit('/').next().unwrap_or_default();
        let leads_away = ELSEWHERE.contains(&name)
            && self.words[1..].iter().any(|word| word.contains([':', '@']));
        self.words.first().is_some_and(is_plain)
            && self.words.get(self.at).is_some_and(is_plain)
            && self.words.iter().all(is_data)
            && !leads_away
    }

    fn line(&self, number: u64) -> String {
        let folder = coded(self.folder.as_deref().unwrap_or_default());
        let mut line = format!(
            "{number} {folder} {} {}",
            self.at,
            u8::from(self.takes_files)
        );
        for word in &self.words {
            line.push(' ');
            // Some rules give an earlier word to the shell once more.
            line.push_str(&coded(word.replace(RUNS, "_").as_bytes()));
        }
        line.push('\n');
        line
    }
}

/// Letters and digits as they are, and every other byte by its number. The sign in front keeps an
/// empty word visible.
fn coded(bytes: &[u8]) -> String {
    let mut coded = "=".to_owned();
    for byte in bytes {
        if byte.is_ascii_alphanumeric() {
            coded.push(char::from(*byte));
        } else {
            let _ = write!(coded, "\\x{byte:02x}");
        }
    }
    coded
}

/// A program somewhere. It ends when this is dropped.
pub(crate) struct Pipe {
    pub to: mpsc::UnboundedSender<Vec<u8>>,
    pub from: mpsc::Receiver<Vec<u8>>,
}

type Opening = Pin<Box<dyn Future<Output = Option<Pipe>> + Send>>;
pub(crate) type Open = Box<dyn Fn() -> Opening + Send + Sync>;

/// Answers one question after the other. Ends when it is dropped.
#[derive(Clone)]
pub struct Helper {
    asks: mpsc::UnboundedSender<Waiting>,
    has_rules: bool,
}

struct Waiting {
    asked: Asked,
    answer: oneshot::Sender<Option<Vec<Offered>>>,
}

impl Helper {
    /// Whether the server knows more than names of programs and files.
    pub fn has_rules(&self) -> bool {
        self.has_rules
    }

    /// `None` when there is no answer: too late, or not to be asked. A newer question takes the
    /// place of one that still waits.
    pub fn complete(
        &self,
        asked: Asked,
    ) -> impl Future<Output = Option<Vec<Offered>>> + Send + use<> {
        let (answer, said) = oneshot::channel();
        if asked.is_harmless() {
            let _ = self.asks.send(Waiting { asked, answer });
        }
        async move { said.await.ok().flatten() }
    }

    /// `None` without a bash there.
    pub(crate) async fn begin(open: Open) -> Option<Self> {
        let (talk, has_rules) = Talk::begin(&open).await?;
        let (asks, waiting) = mpsc::unbounded_channel();
        tokio::spawn(serve(open, talk, waiting));
        Some(Self { asks, has_rules })
    }
}

async fn serve(open: Open, talk: Talk, mut waiting: mpsc::UnboundedReceiver<Waiting>) {
    let (mut talk, mut tries, mut number) = (Some(talk), TRIES, 0);
    while let Some(mut next) = waiting.recv().await {
        while let Ok(newer) = waiting.try_recv() {
            next = newer;
        }
        if talk.is_none() && tries > 0 {
            tries -= 1;
            talk = Talk::begin(&open).await.map(|(talk, _)| talk);
        }
        let Some(one) = &mut talk else {
            continue;
        };
        number += 1;
        let answer = timeout(PATIENCE, one.ask(number, &next.asked)).await;
        let answer = answer.ok().flatten();
        if answer.is_none() {
            // It hangs, or is gone. Its answer would come when nobody wants it any more.
            talk = None;
        } else {
            tries = TRIES;
        }
        let _ = next.answer.send(answer);
    }
}

struct Talk {
    pipe: Pipe,
    heard: Vec<u8>,
}

impl Talk {
    async fn begin(open: &Open) -> Option<(Self, bool)> {
        let begin = async {
            let pipe = open().await?;
            pipe.to.send(SCRIPT.as_bytes().to_vec()).ok()?;
            let heard = Vec::new();
            let mut talk = Self { pipe, heard };
            // The shell of the user may have something to say before.
            while !talk.next().await?.ends_with("rmote-ready") {}
            let has_rules = talk.next().await? == "1";
            Some((talk, has_rules))
        };
        timeout(START, begin).await.ok().flatten()
    }

    /// Up to the next zero.
    async fn next(&mut self) -> Option<String> {
        let mut looked = 0;
        loop {
            if let Some(at) = self.heard[looked..].iter().position(|byte| *byte == 0) {
                let rest = self.heard.split_off(looked + at + 1);
                let mut word = std::mem::replace(&mut self.heard, rest);
                word.pop();
                return Some(String::from_utf8_lossy(&word).into_owned());
            }
            looked = self.heard.len();
            if looked > LONGEST {
                return None;
            }
            self.heard.extend(self.pipe.from.recv().await?);
        }
    }

    async fn ask(&mut self, number: u64, asked: &Asked) -> Option<Vec<Offered>> {
        self.pipe.to.send(asked.line(number).into_bytes()).ok()?;
        let sign = format!("#{number}");
        while self.next().await? != sign {}
        let count: usize = self.next().await?.parse().ok()?;
        let begun = asked.words[asked.at].as_str();
        let (mut seen, mut all) = (HashSet::new(), Vec::new());
        for _ in 0..count {
            let told = self.next().await?;
            let is_file = told.starts_with('f');
            let text = told.get(1..).unwrap_or_default().trim_end();
            let is_plain = !text.is_empty() && !text.contains(char::is_control);
            let fits = is_plain && text.starts_with(begun);
            if all.len() < MOST && fits && seen.insert(text.to_owned()) {
                let text = text.to_owned();
                all.push(Offered { text, is_file });
            }
        }
        Some(all)
    }
}

/// A channel of its own beside the terminal.
pub(crate) async fn open(server: Weak<Server>) -> Option<Pipe> {
    let channel = server.upgrade()?.channel_open_session().await.ok()?;
    let mut channel = channel;
    channel.exec(true, COMMAND).await.ok()?;
    let (to, mut asks) = mpsc::unbounded_channel::<Vec<u8>>();
    let (tell, from) = mpsc::channel(16);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                heard = channel.wait() => match heard {
                    Some(ChannelMsg::Data { data }) => {
                        if tell.send(data.to_vec()).await.is_err() {
                            break;
                        }
                    }
                    Some(ChannelMsg::Failure | ChannelMsg::Close) | None => return,
                    Some(_) => {}
                },
                ask = asks.recv() => {
                    let Some(ask) = ask else {
                        break;
                    };
                    if channel.data_bytes(ask).await.is_err() {
                        return;
                    }
                }
            }
        }
        // Whatever hangs there must not stay.
        let _ = channel.signal(Sig::KILL).await;
        let _ = channel.close().await;
    });
    Some(Pipe { to, from })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(words: &[&str]) -> Asked {
        Asked {
            words: words.iter().map(|word| (*word).to_owned()).collect(),
            at: words.len() - 1,
            ..Asked::default()
        }
    }

    #[test]
    fn a_line_that_would_run_something_is_never_sent() {
        for word in ["$(touch x)", "a`id`", "<(ls)", ">(ls)"] {
            assert!(!asked(&["cat", word]).is_harmless(), "{word}");
            assert!(!asked(&[word, ""]).is_harmless(), "{word}");
        }
        for word in ["$HOME/a", "a;b", "a|b", "a&b", "a>b", "a\nb", "(a"] {
            assert!(!asked(&["cat", word]).is_harmless(), "{word}");
        }
        assert!(asked(&["cat", "a b*'\""]).is_harmless());
        assert!(!Asked::default().is_harmless());
    }

    #[test]
    fn rules_that_connect_elsewhere_are_not_asked() {
        for words in [
            ["scp", "web:/etc/", ""],
            ["/usr/bin/rsync", "me@web", ""],
            ["ssh", "me@", ""],
        ] {
            assert!(!asked(&words).is_harmless(), "{words:?}");
        }
        assert!(asked(&["scp", "a.txt", "-"]).is_harmless());
        assert!(asked(&["git", "log", "me@"]).is_harmless());
    }

    #[test]
    fn words_go_as_data() {
        let mut asked = asked(&["cat", "a b;$HOME\n'", ""]);
        asked.folder = Some("/ф".into());
        assert_eq!(
            asked.line(7),
            // What a rule could run in another word is taken out of it.
            "7 =\\x2f\\xd1\\x84 2 0 =cat =a\\x20b\\x5f\\x5fHOME\\x5f\\x27 =\n"
        );
    }
}
