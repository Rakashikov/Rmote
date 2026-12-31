//! One connection to one server: getting there, staying there, and coming back.

use std::{
    borrow::Cow,
    env,
    future::Future,
    io,
    path::PathBuf,
    pin::pin,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    thread,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use russh::{
    Disconnect, Preferred,
    client::{self, DisconnectReason, Handle},
    compression,
    keys::{Algorithm, HashAlg, PublicKey, PublicKeyOrCertificate},
};
use tokio::{
    net::TcpStream,
    runtime,
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{sleep, sleep_until, timeout},
};

use crate::{
    Address, Credential, Entry, Error, FileError, Files, FtpSettings, Hold, Hop, KeptSession,
    Known, KnownHosts, Offer, Proxy, Raised, Route, Said, Secret, SeenCertificate, Shell, TERM,
    Unraised, Vault, Way, With,
    completion::{self, Helper},
    file_work, files,
    health::{self, Health},
    kept,
    pulse::Pulse,
    raise, remote,
    route::{self, Line, Refusal},
    secrets::Secrets,
    tmux,
    transfers::{self, Transfers},
    tunnels::{self, Guests, Tunnels},
};

mod orders;
mod reaching;
mod waiting;
mod work;

pub(crate) use orders::Order;
use orders::{PATIENCE, SAID};
pub use orders::{Session, Start};
pub(crate) use reaching::{Ears, Loss};

/// Signs of life that may stay without an answer.
const UNANSWERED: usize = 3;
/// Until the end of a connection is known, once it shows.
const GONE: Duration = Duration::from_millis(200);
/// Bytes that a server may send to one terminal before it has to wait.
const WINDOW: u32 = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Settings {
    pub known_hosts: KnownHosts,
    /// Files of keys to try, in this order.
    pub keys: Vec<PathBuf>,
    pub agent: Agent,
    pub times: Times,
    pub vault: Vault,
    pub way: Way,
    /// The number of the one in the vault to sign in with. It counts more than the way and the name.
    pub credential: Option<u64>,
    pub route: Route,
    pub compression: bool,
    /// Speaks FTP instead of SSH.
    pub ftp: Option<FtpSettings>,
}

/// Who keeps the keys that are unlocked already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Agent {
    /// The one of Windows, or else Pageant.
    OfTheUser,
    Pipe(String),
    None,
}

#[derive(Clone, Debug)]
pub struct Times {
    /// Until the server has to answer the first time.
    pub connect: Duration,
    /// Between two signs of life.
    pub alive: Duration,
    /// Until a server has to answer a question about files, in whole seconds.
    pub files: Duration,
    /// Before it tries again after a loss. The last one repeats.
    pub again: Vec<Duration>,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(15),
            alive: Duration::from_secs(15),
            files: Duration::from_secs(30),
            again: [5, 10, 30].map(Duration::from_secs).into(),
        }
    }
}

impl Settings {
    /// Everything where `ssh` has it. `None` without a home folder.
    pub fn of_the_user() -> Option<Self> {
        let folder = env::home_dir()?.join(".ssh");
        Some(Self {
            known_hosts: KnownHosts::of_the_user()?,
            keys: ["id_ed25519", "id_ecdsa", "id_rsa"]
                .map(|name| folder.join(name))
                .into(),
            agent: Agent::OfTheUser,
            times: Times::default(),
            vault: Vault::of_the_user(),
            way: Way::Any,
            credential: None,
            route: Route::default(),
            compression: false,
            ftp: None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    /// The server is known. Now it has to know the user.
    SigningIn,
    Works {
        /// How long the server took to answer last time.
        answers_in: Option<Duration>,
    },
    /// Goes on with [`Session::answer`].
    Asks {
        question: Question,
        /// Not the server itself, but one on the way there.
        by: Option<String>,
    },
    Lost {
        reason: String,
        /// When it tries again.
        next: Instant,
    },
    /// Does not try again by itself.
    Refused {
        reason: String,
    },
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Nobody has said who signs in.
    User {
        /// Those that are likely, and at least one. The first is the best guess.
        names: Vec<String>,
        /// Whose password is remembered.
        kept: Vec<String>,
    },
    /// The master password. An empty answer goes on without what is remembered, or says that the
    /// vault is unlocked by now.
    Unlock {
        is_again: bool,
    },
    NewKey {
        kind: String,
        fingerprint: String,
    },
    ChangedKey {
        before: Vec<String>,
        now: String,
    },
    Password {
        user: String,
        is_again: bool,
        /// The one that was remembered is not right any more.
        was_kept: bool,
        /// The name was typed, so [`Answer::Else`] can take it back.
        is_free: bool,
        /// Why the last one was refused, in the words of the server.
        said: Option<String>,
    },
    /// An empty answer passes over the key.
    Passphrase {
        file: PathBuf,
        is_again: bool,
        was_kept: bool,
    },
    /// Everybody on the way can read the password and the files.
    Unencrypted {
        /// It could do better before.
        did_encrypt: bool,
    },
    NewCertificate(SeenCertificate),
    ChangedCertificate {
        /// The fingerprint until now. Without one, no question was needed: it was in order.
        before: Option<String>,
        now: SeenCertificate,
    },
    /// In the words of the server, without signs that could play tricks.
    Server {
        name: String,
        text: String,
        prompts: Vec<Prompt>,
        is_again: bool,
    },
}

impl Question {
    /// Whether the same answer fits, first try or not.
    fn is_like(&self, other: &Self) -> bool {
        let first = |question: &Self| {
            let mut question = question.clone();
            match &mut question {
                Self::Password {
                    is_again,
                    was_kept,
                    said,
                    ..
                } => {
                    (*is_again, *was_kept) = (false, false);
                    *said = None;
                }
                Self::Passphrase {
                    is_again, was_kept, ..
                } => (*is_again, *was_kept) = (false, false),
                Self::Server { is_again, .. } | Self::Unlock { is_again } => *is_again = false,
                Self::User { names, kept } => {
                    names.clear();
                    kept.clear();
                }
                Self::NewKey { .. }
                | Self::ChangedKey { .. }
                | Self::Unencrypted { .. }
                | Self::NewCertificate(_)
                | Self::ChangedCertificate { .. } => {}
            }
            question
        };
        first(self) == first(other)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub is_shown: bool,
}

#[derive(Clone, Debug)]
pub enum Answer {
    Trust,
    User(String),
    Secret(Secret),
    Secrets(Vec<Secret>),
    /// Somebody else signs in than was said before.
    Else,
    Cancel,
}

/// One thread for all servers. It never works long on anything.
pub(crate) fn net() -> Option<&'static runtime::Handle> {
    static NET: OnceLock<Option<runtime::Handle>> = OnceLock::new();
    NET.get_or_init(|| {
        let runtime = runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        let handle = runtime.handle().clone();
        thread::Builder::new()
            .name("rmote-net".to_owned())
            .spawn(move || runtime.block_on(std::future::pending::<()>()))
            .ok()?;
        Some(handle)
    })
    .as_ref()
}

/// Why an attempt or a connection came to its end.
pub(crate) enum Stop {
    /// The user wants it.
    Closed,
    /// It makes no sense to try the same once more.
    Refused(String),
    /// The network failed.
    Failed(String),
    /// Something is different now: once more, at once.
    Again,
}

pub(crate) type Server = Handle<Ears>;

/// What there is to know about one server while signing in there. Those in between have their own.
pub(crate) struct Me {
    pub(crate) address: Address,
    pub(crate) user: String,
    pub(crate) way: Way,
    pub(crate) keys: Vec<PathBuf>,
    pub(crate) agent: Agent,
    pub(crate) secrets: Secrets,
    /// Who signs in, if the user had to say it. Stays as long as the connection comes back.
    pub(crate) typed: Option<String>,
    /// The one before.
    pub(crate) last: Option<String>,
    pub(crate) credential: Option<Credential>,
    /// Given when the server had already hung up. The next connection uses it.
    pub(crate) late: Option<(Question, Answer)>,
    /// What the server has said to the last wrong one.
    pub(crate) refusal: Option<String>,
    /// The last answer, until the server has said something to it.
    pub(crate) given: Option<(Question, Answer)>,
    /// How many keys earlier connections have tried. A server takes only a few in each.
    pub(crate) passed: usize,
}

impl Me {
    fn new(address: Address, vault: &Vault, offering: &Sender<Offer>) -> Self {
        Self {
            user: address.user.clone().unwrap_or_default(),
            address,
            way: Way::Any,
            keys: Vec::new(),
            agent: Agent::None,
            secrets: Secrets::new(vault.clone(), offering.clone()),
            typed: None,
            last: None,
            credential: None,
            late: None,
            refusal: None,
            given: None,
            passed: 0,
        }
    }

    /// The next attempt is a wish of the user.
    fn begin_anew(&mut self) {
        self.last = self.typed.take().or(self.last.take());
        self.secrets.begin_anew();
    }
}

/// A server on the way.
struct Passage {
    hop: Hop,
    me: Me,
    line: Option<(Arc<Server>, oneshot::Receiver<Loss>)>,
}

/// The proxy, and its password as long as one attempt goes on.
pub(crate) struct Gate {
    pub(crate) proxy: Proxy,
    me: Me,
    pub(crate) secret: Option<Secret>,
}

pub(crate) struct Worker {
    /// The server that is spoken to now: the last one, or one on the way.
    pub(crate) me: Me,
    /// The name of the one on the way.
    by: Option<String>,
    /// The nearest first.
    hops: Vec<Passage>,
    pub(crate) gate: Option<Gate>,
    /// The user has allowed FTP without encryption, for as long as this session lives.
    pub(crate) goes_open: bool,
    pub(crate) settings: Settings,
    /// Counts from the next attempt on.
    wanted: Arc<Mutex<Settings>>,
    offering: Sender<Offer>,
    pub(crate) orders: mpsc::UnboundedReceiver<Order>,
    told: Sender<Status>,
    pub(crate) transfers: Arc<transfers::Shared>,
    tunnels: Arc<tunnels::Shared>,
}

impl Worker {
    async fn run(mut self) {
        // An address that never worked is probably wrong, so only a loss is repaired without asking.
        let mut has_worked = false;
        let mut losses = 0;
        loop {
            let stop = if self.settings.ftp.is_some() {
                match self.sign_on_ftp().await {
                    Ok(ftp) => {
                        has_worked = true;
                        losses = 0;
                        let stop = self.work_ftp(&ftp).await;
                        self.transfers.has_line(None);
                        ftp.close();
                        stop
                    }
                    Err(stop) => stop,
                }
            } else {
                match self.sign_on().await {
                    Ok((server, lost)) => {
                        has_worked = true;
                        losses = 0;
                        let stop = self.work(server, lost).await;
                        self.transfers.has_line(None);
                        self.tunnels.has_line(None);
                        stop
                    }
                    Err(stop) => stop,
                }
            };
            if !matches!(stop, Stop::Again) {
                for me in self.everybody() {
                    me.late = None;
                    me.passed = 0;
                }
                if let Some(gate) = &mut self.gate {
                    gate.secret = None;
                }
            }
            let next = match stop {
                Stop::Again => continue,
                Stop::Failed(reason) if has_worked => {
                    let pauses = &self.settings.times.again;
                    let pause = pauses.get(losses).or(pauses.last()).copied();
                    losses += 1;
                    let next = Instant::now() + pause.unwrap_or(Duration::from_secs(30));
                    self.tell(Status::Lost { reason, next });
                    Some(next)
                }
                Stop::Failed(reason) | Stop::Refused(reason) => {
                    self.begin_anew();
                    self.tell(Status::Refused { reason });
                    None
                }
                Stop::Closed => {
                    self.begin_anew();
                    self.tell(Status::Closed);
                    None
                }
            };
            if !self.rest(next).await {
                return;
            }
        }
    }

    fn everybody(&mut self) -> impl Iterator<Item = &mut Me> {
        let hops = self.hops.iter_mut().map(|passage| &mut passage.me);
        let gate = self.gate.iter_mut().map(|gate| &mut gate.me);
        hops.chain(gate).chain([&mut self.me])
    }

    fn begin_anew(&mut self) {
        for me in self.everybody() {
            me.begin_anew();
        }
        // Without the last one there is no use for those on the way.
        for passage in &mut self.hops {
            passage.line = None;
        }
    }

    pub(crate) fn tell(&self, status: Status) {
        let _ = self.told.try_send(status);
    }

    /// Whoever wants only one of them gets only that.
    pub(crate) async fn choose_way(
        &mut self,
        mut way: Way,
        credential: Option<u64>,
    ) -> Result<(), Stop> {
        self.me.credential = match credential {
            // Looked up every time: the user may have changed it.
            Some(id) => {
                let vault = self.settings.vault.clone();
                let looking = aside(move || {
                    let list = vault.rules().map_err(io::Error::other)?;
                    Ok(list.credential(id).cloned())
                });
                self.unless_closed(looking).await?.ok().flatten()
            }
            None => None,
        };
        match &self.me.credential {
            Some(Credential {
                with: With::Key(file),
                ..
            }) => way = Way::Key(file.clone()),
            Some(_) => way = Way::Password,
            None => {}
        }
        if way != self.me.way {
            self.me.passed = 0;
            self.me.late = None;
        }
        let (mut keys, mut agent) = (self.settings.keys.clone(), self.settings.agent.clone());
        match &way {
            Way::Any => {}
            Way::Key(file) => (keys, agent) = (vec![file.clone()], Agent::None),
            Way::Agent => keys.clear(),
            Way::Password => (keys, agent) = (Vec::new(), Agent::None),
        }
        self.me.keys = keys;
        self.me.agent = agent;
        self.me.way = way;
        Ok(())
    }

    /// Takes over what the user has changed since the last attempt.
    pub(crate) fn look_at_wishes(&mut self) {
        let wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        self.settings.clone_from(&wanted);
        drop(wanted);
        let (vault, offering) = (&self.settings.vault, &self.offering);
        let hops = &self.settings.route.hops;
        if !self.hops.iter().map(|passage| &passage.hop).eq(hops) {
            let passage = |hop: &Hop| Passage {
                hop: hop.clone(),
                me: Me::new(hop.address.clone(), vault, offering),
                line: None,
            };
            self.hops = hops.iter().map(passage).collect();
        }
        let proxy = self.settings.route.proxy.as_ref();
        if self.gate.as_ref().map(|gate| &gate.proxy) != proxy {
            self.gate = proxy.map(|proxy| Gate {
                proxy: proxy.clone(),
                me: Me::new(proxy.address.clone(), vault, offering),
                secret: None,
            });
            for passage in &mut self.hops {
                passage.line = None;
            }
        }
        // Behind one that is gone there is nothing any more.
        let mut is_open = true;
        for passage in &mut self.hops {
            let line = passage.line.take();
            passage.line = line.filter(|(server, _)| is_open && !server.is_closed());
            is_open = passage.line.is_some();
        }
    }

    /// All the way: first to those in between, as far as they are not there still.
    async fn sign_on(&mut self) -> Result<(Server, oneshot::Receiver<Loss>), Stop> {
        self.tell(Status::Connecting);
        self.look_at_wishes();
        if let Some(problem) = &self.settings.route.problem {
            return Err(Stop::Refused(problem.clone()));
        }
        let mut before = None;
        for ix in 0..self.hops.len() {
            if self.hops[ix].line.is_none() {
                let hop = self.hops[ix].hop.clone();
                self.by = Some(hop.name);
                std::mem::swap(&mut self.me, &mut self.hops[ix].me);
                let done = self.arrive(before, hop.way, hop.credential).await;
                std::mem::swap(&mut self.me, &mut self.hops[ix].me);
                self.by = None;
                let (server, lost) = match done {
                    Ok(done) => done,
                    Err(stop) => return Err(self.blame(stop).await),
                };
                self.hops[ix].line = Some((Arc::new(server), lost));
                self.tell(Status::Connecting);
            }
            let Passage { hop, line, .. } = &self.hops[ix];
            let line = line.as_ref();
            before = line.map(|(server, _)| (hop.name.clone(), server.clone()));
        }
        let (way, credential) = (self.settings.way.clone(), self.settings.credential);
        match self.arrive(before, way, credential).await {
            Ok(done) => Ok(done),
            Err(stop) => Err(self.blame(stop).await),
        }
    }

    /// When one on the way is gone, everything behind it seems to be gone.
    async fn blame(&mut self, stop: Stop) -> Stop {
        let Stop::Failed(reason) = stop else {
            return stop;
        };
        for passage in &mut self.hops {
            if let Some((_, lost)) = &mut passage.line
                && let Ok(loss) = timeout(GONE, lost).await
            {
                passage.line = None;
                let gone = || format!("{} closed the connection", passage.hop.name);
                return Stop::Failed(loss.map_or_else(|_| gone(), |loss| loss.reason));
            }
        }
        Stop::Failed(reason)
    }

    async fn arrive(
        &mut self,
        before: Option<(String, Arc<Server>)>,
        way: Way,
        credential: Option<u64>,
    ) -> Result<(Server, oneshot::Receiver<Loss>), Stop> {
        self.choose_way(way, credential).await?;
        let (mut server, mut lost) = self.open(before).await?;
        self.tell(Status::SigningIn);
        let result = self.sign_in(&mut server).await;
        let given = self.me.given.take();
        if let Err(stop) = result {
            return Err(self.why(stop, given, &mut lost).await);
        }
        self.me.late = None;
        self.me.passed = 0;
        self.me.secrets.settle().await;
        Ok((server, lost))
    }

    /// The library calls it a refusal, too, when the connection breaks while the server thinks.
    async fn why(
        &mut self,
        stop: Stop,
        given: Option<(Question, Answer)>,
        lost: &mut oneshot::Receiver<Loss>,
    ) -> Stop {
        if matches!(stop, Stop::Closed | Stop::Again) {
            return stop;
        }
        match timeout(GONE, lost).await {
            // The connection is still there, or the server has ended it in due form.
            Err(_) | Ok(Ok(Loss { is_said: true, .. })) => stop,
            // It may have been gone before the answer came. An answer that was kept already has
            // had its second chance.
            Ok(_) if given.is_some() => {
                self.me.late = given;
                Stop::Again
            }
            Ok(Ok(Loss { reason, .. })) => Stop::Failed(reason),
            Ok(Err(_)) => stop,
        }
    }

    pub(crate) fn words(&self, error: &russh::Error) -> String {
        words(error, &self.me.address.host, self.me.address.port)
    }
}

/// Files and hard sums must not hold up the other servers.
pub(crate) async fn aside<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)))
}

pub(crate) struct Aborted<T>(pub(crate) JoinHandle<T>);

impl<T> Drop for Aborted<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) fn words(error: &russh::Error, host: &str, port: u16) -> String {
    match error {
        russh::Error::IO(error) => match error.kind() {
            io::ErrorKind::ConnectionRefused => {
                format!("{host} does not accept connections on port {port}")
            }
            io::ErrorKind::TimedOut => format!("{host} did not answer in time"),
            io::ErrorKind::HostUnreachable | io::ErrorKind::NetworkUnreachable => {
                format!("There is no way to {host} from here")
            }
            io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof => format!("{host} closed the connection"),
            // The numbers of Windows for names that nobody knows.
            _ if matches!(error.raw_os_error(), Some(11001 | 11004)) => {
                format!("There is no server called {host}")
            }
            _ => format!("{host}: {error}"),
        },
        russh::Error::KeepaliveTimeout | russh::Error::ConnectionTimeout => {
            format!("{host} stopped answering")
        }
        russh::Error::HUP | russh::Error::Disconnect | russh::Error::SendError => {
            format!("{host} closed the connection")
        }
        russh::Error::Version => format!("{host} does not speak SSH on port {port}"),
        russh::Error::NoCommonAlgo { .. } => {
            format!("{host} is too old or too new: {error}")
        }
        _ => format!("{host}: {error}"),
    }
}
