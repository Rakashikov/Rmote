//! A shell that outlives the connection: a window in a tmux on the server, which nobody but RMote uses.
//!
//! It is spoken to in the control mode of tmux, so the terminal gets the very bytes of the programs and
//! needs to know nothing about it. After a loss tmux tells what is on its screen now.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use async_channel::{Receiver, Sender};
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf, client::Msg};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep_until, timeout},
};

use crate::{
    Error, Said, Start,
    file_work::quoted,
    remote::{self, Order, Remote, confirmed},
    session::Server,
    shell::{PIECE, PIECES},
    tmux::{self, ABOUT, About, Control, Heard, NAME, is_word},
};

/// Which session a terminal belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    /// Letters and numbers. The marks of its shell carry the same word.
    pub word: String,
    /// It is there already. If not, a new one begins, and that is told.
    pub comes_back: bool,
    /// So many rows of the terminal are taken before the shell begins. tmux has to know, or programs
    /// would write in the wrong places.
    pub above: u16,
}

/// Everything that a pane of tmux shows and remembers. Lines have their colours in them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    /// From the oldest to the last row of the screen, each as long as it was written. Without the
    /// screen while something fills it.
    pub lines: Vec<Vec<u8>>,
    /// The rows of the usual screen.
    pub rows: Vec<Vec<u8>>,
    /// Those of a program that fills the screen.
    pub full: Option<Vec<Vec<u8>>>,
    /// Column and row.
    pub cursor: (u16, u16),
    /// What brings a terminal into the same state.
    pub modes: Vec<u8>,
}

/// The one of RMote. Nothing that the user has set for tmux counts there, and nothing is changed in it.
const TMUX: &str = "tmux -L rmote -f /dev/null -u";
/// Where programs may be that no login shell has told of.
const PATH: &str = "PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin\"; export PATH; ";
/// Until the script has said what there is.
const PATIENCE: Duration = Duration::from_secs(15);
/// tmux tells programs of another size only so often. Faster, and they would not hear of it.
const BREATH: Duration = Duration::from_millis(350);

/// For any shell of a user, also for fish.
fn script(text: &str) -> Vec<u8> {
    let mut command = b"exec sh -c ".to_vec();
    command.extend(quoted(text.as_bytes()));
    command
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Says what there is, and becomes tmux.
fn beginning(start: &Start, hold: &Hold) -> Vec<u8> {
    let name = format!("{NAME}{}", hold.word);
    let (columns, lines) = (start.columns, start.lines);
    let command = start.command.as_ref();
    let command = command.filter(|command| !command.trim().is_empty());
    let shell = match command {
        Some(command) if start.stays_open => {
            let both = format!("{command}\nexec \"$SHELL\" -l");
            format!("\"$SHELL\" -c {}", quote(&both))
        }
        Some(command) => format!("\"$SHELL\" -c {}", quote(command)),
        None => "\"$SHELL\" -l".to_owned(),
    };
    let above = "\\n".repeat(hold.above.into());
    let above = if above.is_empty() {
        above
    } else {
        format!("printf '{above}'; ")
    };
    // A tmux of the user works inside, too.
    let inside = format!(
        "{above}exec env -u TMUX -u TMUX_PANE TERM={} {shell}",
        quote(&start.kind)
    );
    let back = if hold.comes_back {
        format!(
            "if {TMUX} has-session -t {there} 2>/dev/null; then echo rmote-back; \
             exec {TMUX} -C attach-session -d -t {there}; fi; ",
            there = quote(&format!("={name}"))
        )
    } else {
        String::new()
    };
    script(&format!(
        "{PATH}v=$(tmux -V 2>/dev/null) || {{ . /etc/os-release 2>/dev/null; \
         echo \"rmote-none $ID $ID_LIKE\"; exit 0; }}; \
         case \"$v\" in 'tmux '[012].*|'tmux '3.[01]|'tmux '3.[01][a-z]*) \
         echo \"rmote-old $v\"; exit 0;; esac; {back}echo rmote-new; \
         exec {TMUX} -C start-server \\; set-option -g history-limit 10000 \\; \
         set-option -g destroy-unattached off \\; set-option -g exit-unattached off \\; \
         set-option -g automatic-rename off \\; \
         new-session -s {name} -x {columns} -y {lines} {}",
        quote(&inside)
    ))
}

/// The time there, and all that are there.
pub(crate) fn list() -> String {
    let format = "#{session_name}|#{session_attached}|#{session_created}|#{session_activity}|\
                  #{pane_current_command}|#{pane_current_path}";
    let text = format!("{PATH}date +%s; {TMUX} list-sessions -F '{format}' 2>/dev/null");
    String::from_utf8_lossy(&script(&text)).into_owned()
}

/// Ends the programs in it. `None` for what is no word.
pub(crate) fn ending(word: &str) -> Option<String> {
    let text = format!("{PATH}{TMUX} kill-session -t '={NAME}{word}' && echo done");
    is_word(word).then(|| String::from_utf8_lossy(&script(&text)).into_owned())
}

/// How to get it, in the words of the system there.
fn missing(systems: &str) -> String {
    let has = |names: &[&str]| systems.split(' ').any(|one| names.contains(&one));
    let how = if has(&["debian", "ubuntu"]) {
        "sudo apt install tmux"
    } else if has(&["fedora", "rhel", "centos"]) {
        "sudo dnf install tmux"
    } else if has(&["alpine"]) {
        "sudo apk add tmux"
    } else if has(&["arch"]) {
        "sudo pacman -S tmux"
    } else if has(&["suse", "opensuse"]) {
        "sudo zypper install tmux"
    } else {
        ""
    };
    let what = "This server has no tmux, so the session ends with the connection";
    if how.is_empty() {
        format!("{what}. Install tmux 3.2 or newer there to keep it.")
    } else {
        format!("{what}. To keep it, install tmux there: {how}")
    }
}

pub(crate) async fn open(
    server: Arc<Server>,
    name: String,
    mut start: Start,
    hold: Hold,
) -> Result<(Remote, Receiver<Said>), Error> {
    if !is_word(&hold.word) {
        return remote::open(server, name, start).await;
    }
    let mut channel = match server.channel_open_session().await {
        Ok(channel) => channel,
        Err(error @ russh::Error::ChannelOpenFailure(_)) => {
            let reason = error.to_string();
            return Err(Error::NotStarted { name, reason });
        }
        Err(_) => return Err(Error::Lost),
    };
    let asked = channel.exec(true, beginning(&start, &hold)).await;
    asked.map_err(|_| Error::Lost)?;
    let begun = timeout(PATIENCE, first_words(&mut channel)).await;
    let (word, control, heard) = match begun {
        Ok(begun) => begun?,
        Err(_) => (String::new(), Control::default(), Vec::new()),
    };
    let why = match word.split_once(' ').unwrap_or((&word, "")) {
        ("back" | "new", _) => {
            let is_back = word == "back";
            let (output, said) = async_channel::bounded(PIECES);
            if !is_back && hold.comes_back {
                let _ = output.try_send(Said::Anew);
            }
            if !is_back && hold.above > 0 {
                // Its empty rows go over those that are taken, and change nothing in them.
                let _ = output.try_send(Said::Bytes(b"\x1b[H".to_vec()));
            }
            let (orders, ordered) = mpsc::unbounded_channel();
            let (is_needed, needed) = watch::channel(());
            let (wants, wanted) = mpsc::unbounded_channel();
            let (from, to) = channel.split();
            let ear = Ear {
                output,
                wants,
                stage: if is_back { Stage::Asks } else { Stage::Begins },
                pane: None,
                has_size: false,
            };
            let mouth = Mouth {
                to,
                size: (start.columns, start.lines),
                pane: None,
                breath: None,
            };
            let anywhere = format!("={NAME}{}:", hold.word);
            tokio::spawn(ear.listen(from, control, heard, anywhere, needed.clone()));
            tokio::spawn(mouth.speak(ordered, wanted, needed));
            return Ok((Remote::new(orders, is_needed), said));
        }
        ("none", systems) => missing(systems),
        ("old", version) => format!(
            "The {} of this server is too old to keep sessions. It takes 3.2 or newer.",
            version.trim()
        ),
        _ => {
            "This server does not say whether it has tmux, so the session ends with the connection."
                .to_owned()
        }
    };
    let _ = channel.close().await;
    start.hold = None;
    let (remote, said) = remote::open(server, name, start).await?;
    // Room for it is there: nobody has read anything yet, and the shell waits for its reader.
    let (output, passed) = async_channel::bounded(1);
    tokio::spawn(async move {
        if output.send(Said::NotKept(why)).await.is_err() {
            return;
        }
        while let Ok(one) = said.recv().await {
            if output.send(one).await.is_err() {
                return;
            }
        }
    });
    Ok((remote, passed))
}

type Begun = (String, Control, Vec<Heard>);

/// What the script has said, and whatever came right behind it. Anything before may be a greeting.
async fn first_words(channel: &mut Channel<Msg>) -> Result<Begun, Error> {
    let nothing = || (String::new(), Control::default(), Vec::new());
    let Some(early) = confirmed(channel).await? else {
        return Ok(nothing());
    };
    let mut control = Control::default();
    let mut early = VecDeque::from(early);
    loop {
        let bytes = match early.pop_front() {
            Some(bytes) => bytes,
            None => match channel.wait().await {
                Some(ChannelMsg::Data { data }) => data.to_vec(),
                Some(ChannelMsg::Close) => return Ok(nothing()),
                Some(_) => continue,
                None => return Err(Error::Lost),
            },
        };
        let mut heard = control.feed(&bytes);
        let at = heard.iter().position(|one| matches!(one, Heard::Script(_)));
        if let Some(at) = at {
            let mut rest = heard.split_off(at);
            if let Heard::Script(word) = rest.remove(0) {
                for bytes in early {
                    rest.extend(control.feed(&bytes));
                }
                return Ok((word, control, rest));
            }
        }
    }
}

/// How far it is with a session.
enum Stage {
    /// A new one: everything counts, and only the name of its pane is missing.
    Begins,
    /// One that was there. What it says now is in the picture, too.
    Asks,
    Draws {
        about: About,
        answers: Vec<Vec<Vec<u8>>>,
    },
    Runs,
}

/// What tmux shall hear besides the keys.
enum Want {
    Say(String),
    /// Keys go there from now on. After a return the program has to draw itself once more.
    Pane {
        pane: String,
        is_back: bool,
    },
}

/// What it means when tmux lets go of us.
fn end(why: &str) -> Said {
    let ends = ["exited", "server exited"];
    if why.is_empty() || ends.iter().any(|end| why.starts_with(end)) {
        Said::Ended { code: None }
    } else if why.starts_with("too far behind") {
        Said::Behind
    } else {
        // Not even an unknown reason may give up programs that may still run.
        Said::Taken
    }
}

struct Ear {
    output: Sender<Said>,
    wants: mpsc::UnboundedSender<Want>,
    stage: Stage,
    /// The others are not of RMote.
    pane: Option<String>,
    /// tmux has answered to the first command, which is about the size.
    has_size: bool,
}

impl Ear {
    async fn listen(
        mut self,
        mut from: ChannelReadHalf,
        mut control: Control,
        early: Vec<Heard>,
        anywhere: String,
        mut needed: watch::Receiver<()>,
    ) {
        let hearing = async {
            self.say(format!("{ABOUT}\n"));
            if let Some(end) = self.take(early, &anywhere).await? {
                return Some(end);
            }
            loop {
                match from.wait().await {
                    Some(ChannelMsg::Data { data }) => {
                        // Waits when nobody reads. Then tmux has to wait, too.
                        for piece in data.chunks(PIECE) {
                            let heard = control.feed(piece);
                            if let Some(end) = self.take(heard, &anywhere).await? {
                                return Some(end);
                            }
                        }
                    }
                    Some(ChannelMsg::Close) => return Some(Said::Ended { code: None }),
                    Some(_) => {}
                    None => return Some(Said::Lost),
                }
            }
        };
        let end = tokio::select! {
            end = hearing => end,
            _ = needed.changed() => None,
        };
        if let Some(end) = end {
            let _ = self.output.send(end).await;
        }
    }

    fn say(&self, text: String) {
        let _ = self.wants.send(Want::Say(text));
    }

    fn has_pane(&mut self, pane: String, is_back: bool) {
        self.stage = Stage::Runs;
        let _ = self.wants.send(Want::Pane { pane, is_back });
    }

    /// `None` when nobody needs it any more.
    async fn take(&mut self, heard: Vec<Heard>, anywhere: &str) -> Option<Option<Said>> {
        let mut bytes = Vec::new();
        for one in heard {
            match one {
                Heard::Output(pane, said) => {
                    let is_ours = self.pane.as_ref().is_none_or(|ours| *ours == pane);
                    if is_ours && matches!(self.stage, Stage::Begins | Stage::Runs) {
                        bytes.extend(said);
                    }
                }
                Heard::Answer { is_fine, lines } => {
                    if let Some(picture) = self.answered(is_fine, lines, anywhere) {
                        self.output.send(Said::Back(Box::new(picture))).await.ok()?;
                    }
                }
                Heard::Exit(why) => {
                    self.pass(bytes).await?;
                    return Some(Some(end(&why)));
                }
                Heard::Script(_) => {}
            }
        }
        self.pass(bytes).await?;
        Some(None)
    }

    async fn pass(&self, bytes: Vec<u8>) -> Option<()> {
        for piece in bytes.chunks(PIECE) {
            self.output.send(Said::Bytes(piece.to_vec())).await.ok()?;
        }
        Some(())
    }

    fn answered(&mut self, is_fine: bool, lines: Vec<Vec<u8>>, anywhere: &str) -> Option<Picture> {
        match &mut self.stage {
            // To the size.
            _ if !std::mem::replace(&mut self.has_size, true) => None,
            Stage::Begins => {
                let about = About::read(&lines).filter(|_| is_fine);
                self.pane = about.map(|about| about.pane);
                let pane = self.pane.clone().unwrap_or_else(|| anywhere.to_owned());
                self.has_pane(pane, false);
                None
            }
            Stage::Asks => {
                if let Some(about) = About::read(&lines).filter(|_| is_fine) {
                    self.say(tmux::picture(&about));
                    self.pane = Some(about.pane.clone());
                    self.stage = Stage::Draws {
                        about,
                        answers: Vec::new(),
                    };
                } else {
                    // Better without what was missed than not at all.
                    self.has_pane(anywhere.to_owned(), true);
                }
                None
            }
            Stage::Draws { about, answers } => {
                answers.push(lines);
                if answers.len() < 4 {
                    return None;
                }
                let now = About::read(&answers[0]).unwrap_or_else(|| about.clone());
                if now.is_full_screen != about.is_full_screen {
                    // A program came or went between the two questions.
                    answers.clear();
                    let again = tmux::picture(&now);
                    *about = now;
                    self.say(again);
                    return None;
                }
                let mut answers = std::mem::take(answers).into_iter().skip(1);
                let mut next = || answers.next().unwrap_or_default();
                let (mut lines, rows, hidden) = (next(), next(), next());
                let picture = if now.is_full_screen {
                    if !now.has_history {
                        lines.clear();
                    }
                    Picture {
                        lines,
                        rows: hidden,
                        full: Some(rows),
                        cursor: now.cursor,
                        modes: now.modes,
                    }
                } else {
                    Picture {
                        lines,
                        rows,
                        full: None,
                        cursor: now.cursor,
                        modes: now.modes,
                    }
                };
                self.has_pane(now.pane, true);
                Some(picture)
            }
            Stage::Runs => None,
        }
    }
}

struct Mouth {
    to: ChannelWriteHalf<Msg>,
    size: (u16, u16),
    /// Keys wait until it is known.
    pane: Option<String>,
    /// Until when the window is wider than it should be.
    breath: Option<Instant>,
}

impl Mouth {
    async fn speak(
        mut self,
        mut ordered: mpsc::UnboundedReceiver<Order>,
        mut wanted: mpsc::UnboundedReceiver<Want>,
        mut needed: watch::Receiver<()>,
    ) {
        let speaking = async {
            // A client without a size would not count.
            self.say(tmux::size(self.size.0, self.size.1)).await?;
            loop {
                let breath = self.breath;
                let rest = async {
                    match breath {
                        Some(until) => sleep_until(until).await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    biased;
                    Some(want) = wanted.recv() => match want {
                        Want::Say(text) => self.say(text).await?,
                        Want::Pane { pane, is_back } => {
                            self.pane = Some(pane);
                            if is_back {
                                let (columns, lines) = self.size;
                                self.say(tmux::size(columns.saturating_add(1), lines)).await?;
                                self.breath = Some(Instant::now() + BREATH);
                            }
                        }
                    },
                    () = rest => {
                        self.breath = None;
                        self.say(tmux::size(self.size.0, self.size.1)).await?;
                    }
                    order = ordered.recv(), if self.pane.is_some() => match order? {
                        Order::Write(bytes) => {
                            let pane = self.pane.as_deref().unwrap_or_default();
                            self.say(tmux::keys(pane, &bytes)).await?;
                        }
                        Order::Resize(columns, lines) => {
                            self.size = (columns, lines);
                            if self.breath.is_none() {
                                self.say(tmux::size(columns, lines)).await?;
                            }
                        }
                    },
                }
            }
            #[expect(unreachable_code, reason = "it tells what `?` returns")]
            Some(())
        };
        tokio::select! {
            _ = speaking => {}
            _ = needed.changed() => {}
        }
        // The programs stay.
        let _ = self.to.close().await;
    }

    async fn say(&self, text: String) -> Option<()> {
        if text.is_empty() {
            return Some(());
        }
        self.to.data_bytes(text.into_bytes()).await.ok()
    }
}
