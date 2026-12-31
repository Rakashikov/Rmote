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

/// What a command may say that runs beside the terminals, and how long it may take.
const SAID: usize = 64 * 1024;
const PATIENCE: Duration = Duration::from_secs(3);

pub(crate) enum Order {
    /// `None` when it took too long.
    RunAsRoot {
        raised: Raised,
        script: String,
        patience: Duration,
        said: oneshot::Sender<Result<Option<Vec<u8>>, Unraised>>,
    },
    Answer(Answer),
    Reconnect,
    Close,
    /// Is dropped without an answer when there is no connection.
    Shell {
        start: Start,
        opened: oneshot::Sender<Result<Opened, Error>>,
    },
    /// The same.
    Raise {
        raised: Raised,
        opened: oneshot::Sender<Result<Files, Unraised>>,
    },
    Files {
        opened: oneshot::Sender<Result<Files, FileError>>,
    },
    /// The same.
    Look {
        seen: oneshot::Sender<Option<Health>>,
    },
    /// The same.
    Ask {
        command: String,
        answer: oneshot::Sender<Option<Vec<u8>>>,
    },
    /// The same.
    Pulse {
        begun: oneshot::Sender<Pulse>,
    },
    Run {
        script: String,
        patience: Duration,
        said: oneshot::Sender<Vec<u8>>,
    },
    Helper {
        begun: oneshot::Sender<Option<Helper>>,
    },
}

type Opened = (Shell, Receiver<Said>);

/// What runs in a terminal of a server, and how large it is.
#[derive(Clone, Debug)]
pub struct Start {
    pub columns: u16,
    pub lines: u16,
    /// What programs may expect, such as `xterm-256color`.
    pub kind: String,
    /// Instead of a shell.
    pub command: Option<String>,
    /// A shell follows the command.
    pub stays_open: bool,
    /// It outlives the connection, if the server can do that.
    pub hold: Option<Hold>,
}

impl Start {
    pub fn new(columns: u16, lines: u16) -> Self {
        Self {
            columns,
            lines,
            kind: TERM.to_owned(),
            command: None,
            stays_open: false,
            hold: None,
        }
    }
}

/// Ends with everything in it when it is dropped.
pub struct Session {
    orders: mpsc::UnboundedSender<Order>,
    wanted: Arc<Mutex<Settings>>,
    offers: Receiver<Offer>,
    transfers: Transfers,
    tunnels: Tunnels,
}

impl Session {
    /// Never waits. The status tells how it goes.
    pub fn connect(address: Address, settings: Settings) -> (Self, Receiver<Status>) {
        let wanted = Arc::new(Mutex::new(settings.clone()));
        let (orders, ordered) = mpsc::unbounded_channel();
        let (told, status) = async_channel::unbounded();
        let (offering, offers) = async_channel::unbounded();
        let transfers = Transfers::new(settings.times.connect, settings.times.files);
        let (tunnels, leads) = Tunnels::new(settings.times.connect);
        match net() {
            Some(net) => {
                let worker = Worker {
                    me: Me::new(address, &settings.vault, &offering),
                    by: None,
                    hops: Vec::new(),
                    gate: None,
                    offering,
                    wanted: wanted.clone(),
                    settings,
                    goes_open: false,
                    orders: ordered,
                    told,
                    transfers: transfers.shared(),
                    tunnels: leads,
                };
                net.spawn(worker.run());
            }
            None => {
                let reason = "Windows does not let RMote use the network".to_owned();
                let _ = told.try_send(Status::Refused { reason });
            }
        }
        let this = Self {
            orders,
            wanted,
            offers,
            transfers,
            tunnels,
        };
        (this, status)
    }

    /// From the next time on. What is there now stays.
    pub fn settle(&self, settings: Settings) {
        *self.wanted.lock().unwrap_or_else(PoisonError::into_inner) = settings;
    }

    /// What the user may want to remember. One listener gets each of them.
    pub fn offers(&self) -> Receiver<Offer> {
        self.offers.clone()
    }

    pub fn answer(&self, answer: Answer) {
        let _ = self.orders.send(Order::Answer(answer));
    }

    /// Now, when it is lost, refused or closed.
    pub fn reconnect(&self) {
        let _ = self.orders.send(Order::Reconnect);
    }

    /// One more terminal in this connection. Only when it works.
    pub fn shell(
        &self,
        start: Start,
    ) -> impl Future<Output = Result<Opened, Error>> + Send + use<> {
        let (opened, answer) = oneshot::channel();
        let _ = self.orders.send(Order::Shell { start, opened });
        async move { answer.await.unwrap_or(Err(Error::Lost)) }
    }

    /// A look at the files of the server, without signing in once more. Only when it works.
    pub fn files(&self) -> impl Future<Output = Result<Files, FileError>> + Send + use<> {
        let (opened, answer) = oneshot::channel();
        let _ = self.orders.send(Order::Files { opened });
        async move { answer.await.unwrap_or(Err(FileError::Lost)) }
    }

    /// The same as root, as far as `sudo` lets the user. Only when it works.
    pub fn raise(
        &self,
        raised: &Raised,
    ) -> impl Future<Output = Result<Files, Unraised>> + Send + use<> {
        let (opened, answer) = oneshot::channel();
        let raised = raised.clone();
        let _ = self.orders.send(Order::Raise { raised, opened });
        let lost = || Err(Unraised::Files(FileError::Lost));
        async move { answer.await.unwrap_or_else(|_| lost()) }
    }

    /// How the server is. Takes a few seconds at most.
    pub fn health(&self) -> impl Future<Output = Option<Health>> + Send + use<> {
        let (seen, answer) = oneshot::channel();
        let _ = self.orders.send(Order::Look { seen });
        async move { answer.await.unwrap_or(None) }
    }

    /// What a command says that runs beside the terminals. Takes a few seconds at most.
    pub fn ask(&self, command: &str) -> impl Future<Output = Option<Vec<u8>>> + Send + use<> {
        let (answer, said) = oneshot::channel();
        let command = command.to_owned();
        let _ = self.orders.send(Order::Ask { command, answer });
        async move { said.await.unwrap_or(None) }
    }

    /// What RMote has left there, the one that wrote last first. Empty also without an answer.
    pub fn kept(&self) -> impl Future<Output = Vec<KeptSession>> + Send + use<> {
        let said = self.ask(&kept::list());
        async move { tmux::read_list(&said.await.unwrap_or_default()) }
    }

    /// Ends one of them, with all that runs in it. Whether it is done.
    pub fn end_kept(&self, word: &str) -> impl Future<Output = bool> + Send + use<> {
        let said = kept::ending(word).map(|command| self.ask(&command));
        async move {
            let said = match said {
                Some(said) => said.await,
                None => None,
            };
            said.is_some_and(|said| said.starts_with(b"done"))
        }
    }

    /// Somebody there who knows what a command line can go on with. `None` when there is no bash.
    pub fn helper(&self) -> impl Future<Output = Option<Helper>> + Send + use<> {
        let (begun, helper) = oneshot::channel();
        let _ = self.orders.send(Order::Helper { begun });
        async move { helper.await.unwrap_or(None) }
    }

    /// Somebody there who tells how the server works, moment by moment. `None` without a
    /// connection.
    pub fn pulse(&self) -> impl Future<Output = Option<Pulse>> + Send + use<> {
        let (begun, pulse) = oneshot::channel();
        let _ = self.orders.send(Order::Pulse { begun });
        async move { pulse.await.ok() }
    }

    /// Lets the plainest shell do it, and gives what it has said. `None` when it did not come to an
    /// end in that time, or there is no connection.
    pub(crate) fn run(
        &self,
        script: String,
        patience: Duration,
    ) -> impl Future<Output = Option<String>> + Send + use<> {
        let (said, saying) = oneshot::channel();
        let _ = self.orders.send(Order::Run {
            script,
            patience,
            said,
        });
        async move {
            let said = saying.await.ok()?;
            Some(health::text(&said))
        }
    }

    /// The same as root with `raised`. `Ok(None)` when there was no answer.
    pub(crate) fn run_as(
        &self,
        script: String,
        patience: Duration,
        raised: Option<&Raised>,
    ) -> impl Future<Output = Result<Option<String>, Unraised>> + Send + use<> {
        let (said, saying) = oneshot::channel();
        let raising = raised.cloned();
        let plain = if let Some(raised) = raising {
            let _ = self.orders.send(Order::RunAsRoot {
                raised,
                script,
                patience,
                said,
            });
            None
        } else {
            Some(self.run(script, patience))
        };
        async move {
            if let Some(plain) = plain {
                return Ok(plain.await);
            }
            let said = saying.await.unwrap_or(Ok(None))?;
            Ok(said.map(|said| health::text(&said)))
        }
    }

    /// They wait while there is no connection.
    pub fn transfers(&self) -> &Transfers {
        &self.transfers
    }

    /// They wait as well, and come back with it.
    pub fn tunnels(&self) -> &Tunnels {
        &self.tunnels
    }

    pub fn close(&self) {
        let _ = self.orders.send(Order::Close);
    }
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

    /// Until it is time to try again. `false` when nobody needs the session any more.
    async fn rest(&mut self, mut next: Option<Instant>) -> bool {
        loop {
            let time = async {
                match next {
                    Some(next) => sleep_until(next.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = time => return true,
                order = self.orders.recv() => match order {
                    None => return false,
                    Some(Order::Reconnect) => return true,
                    Some(Order::Close) => {
                        if next.take().is_some() {
                            self.begin_anew();
                            self.tell(Status::Closed);
                        }
                    }
                    Some(
                        Order::Answer(_)
                        | Order::Shell { .. }
                        | Order::Files { .. }
                        | Order::Raise { .. }
                        | Order::Look { .. }
                        | Order::Ask { .. }
                        | Order::Helper { .. }
                        | Order::Pulse { .. }
                        | Order::Run { .. }
                        | Order::RunAsRoot { .. },
                    ) => {}
                }
            }
        }
    }

    /// Does something that takes time, unless the user closes the session.
    pub(crate) async fn unless_closed<T>(
        &mut self,
        work: impl Future<Output = T>,
    ) -> Result<T, Stop> {
        let mut work = pin!(work);
        loop {
            tokio::select! {
                done = &mut work => return Ok(done),
                order = self.orders.recv() => {
                    if matches!(order, None | Some(Order::Close)) {
                        return Err(Stop::Closed);
                    }
                }
            }
        }
    }

    pub(crate) async fn ask(&mut self, question: &Question) -> Result<Answer, Stop> {
        self.tell(Status::Asks {
            question: question.clone(),
            by: self.by.clone(),
        });
        loop {
            match self.orders.recv().await {
                None | Some(Order::Close | Order::Answer(Answer::Cancel)) => {
                    return Err(Stop::Closed);
                }
                Some(Order::Answer(answer)) => return Ok(answer),
                Some(
                    Order::Reconnect
                    | Order::Shell { .. }
                    | Order::Files { .. }
                    | Order::Raise { .. }
                    | Order::Look { .. }
                    | Order::Ask { .. }
                    | Order::Helper { .. }
                    | Order::Pulse { .. }
                    | Order::Run { .. }
                    | Order::RunAsRoot { .. },
                ) => {}
            }
        }
    }

    pub(crate) fn has_late(&self, question: &Question) -> bool {
        self.me
            .late
            .as_ref()
            .is_some_and(|(asked, _)| asked.is_like(question))
    }

    /// People need longer for an answer than some servers wait. Then the answer is kept for the next
    /// connection, once.
    pub(crate) async fn ask_beside(
        &mut self,
        server: Option<&Server>,
        question: Question,
    ) -> Result<Answer, Stop> {
        self.me.given = None;
        if let Some((_, answer)) = self.me.late.take_if(|(asked, _)| asked.is_like(&question)) {
            return Ok(answer);
        }
        let answer = self.ask(&question).await?;
        if server.is_some_and(Server::is_closed) {
            self.me.late = Some((question, answer));
            return Err(Stop::Again);
        }
        self.tell(match server {
            Some(_) => Status::SigningIn,
            None => Status::Connecting,
        });
        self.me.given = Some((question, answer.clone()));
        Ok(answer)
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

    /// Gets as far as the key of the server, and no further if it is not the right one.
    async fn open(
        &mut self,
        before: Option<(String, Arc<Server>)>,
    ) -> Result<(Server, oneshot::Receiver<Loss>), Stop> {
        let Address { host, port, .. } = self.me.address.clone();
        let known_hosts = self.settings.known_hosts.clone();
        let kinds = {
            let (known_hosts, host) = (known_hosts.clone(), host.clone());
            self.unless_closed(aside(move || known_hosts.kinds(&host, port)))
                .await?
        };
        let kinds = kinds.map_err(|error| Stop::Refused(unreadable(&error)))?;
        let mut config = client::Config::default();
        config.preferred = preferred(&kinds);
        config.preferred.compression = Cow::Borrowed(if self.settings.compression {
            &[
                compression::ZLIB_LEGACY,
                compression::ZLIB,
                compression::NONE,
            ]
        } else {
            &[compression::NONE]
        });
        config.keepalive_interval = Some(self.settings.times.alive);
        config.keepalive_max = UNANSWERED;
        config.nodelay = true;
        // The library stops the whole connection when the queue of one channel is full. The window of
        // SSH has to be full before that, even if every byte came alone.
        config.window_size = WINDOW;
        config.channel_buffer_size = WINDOW as usize;
        let config = Arc::new(config);
        let shown = Arc::new(Mutex::new(None));
        let (lost, is_lost) = oneshot::channel();
        let ears = Ears {
            host: host.clone(),
            port,
            known_hosts,
            shown: shown.clone(),
            lost: Some(lost),
            // One on the way has nothing to bring.
            guests: self.by.is_none().then(|| self.tunnels.guests()),
        };
        let way: Option<Box<dyn Line>> = match (before, self.gate.take()) {
            (Some((name, before)), gate) => {
                self.gate = gate;
                let opening = before.channel_open_direct_tcpip(&*host, port.into(), "127.0.0.1", 0);
                let opening = timeout(self.settings.times.connect, opening);
                match self.unless_closed(opening).await? {
                    Ok(Ok(channel)) => Some(Box::new(channel.into_stream())),
                    Ok(Err(russh::Error::ChannelOpenFailure(_))) => {
                        return Err(Stop::Failed(format!("{name} does not reach {host}")));
                    }
                    Ok(Err(error)) => return Err(Stop::Failed(self.words(&error))),
                    Err(_) => {
                        return Err(Stop::Failed(format!("{host} did not answer in time")));
                    }
                }
            }
            (None, Some(gate)) => {
                let (gate, stream) = self.pass(gate, &host, port).await;
                self.gate = Some(gate);
                Some(Box::new(stream?))
            }
            (None, None) => None,
        };
        let connecting = timeout(self.settings.times.connect, async {
            if let Some(way) = way {
                return client::connect_stream(config, way, ears).await;
            }
            let stream = TcpStream::connect((host.as_str(), port)).await?;
            stream.set_nodelay(true)?;
            client::connect_stream(config, stream, ears).await
        });
        let connected = self.unless_closed(connecting).await?;
        let shown = shown.lock().unwrap_or_else(PoisonError::into_inner).take();
        match (connected, shown) {
            (Ok(Ok(server)), _) => Ok((server, is_lost)),
            (_, Some(shown)) => Err(self.judge(shown).await),
            (Ok(Err(error)), None) => Err(Stop::Failed(self.words(&error))),
            (Err(_), None) => Err(Stop::Failed(format!("{host} did not answer in time"))),
        }
    }

    /// Through the proxy. It may want a password of its own.
    pub(crate) async fn pass(
        &mut self,
        mut gate: Gate,
        host: &str,
        port: u16,
    ) -> (Gate, Result<TcpStream, Stop>) {
        let by = self.by.replace(gate.proxy.address.host.clone());
        std::mem::swap(&mut self.me, &mut gate.me);
        let passed = self.pass_as_guest(&gate.proxy, &mut gate.secret, host, port);
        let passed = passed.await;
        std::mem::swap(&mut self.me, &mut gate.me);
        self.by = by;
        (gate, passed)
    }

    async fn pass_as_guest(
        &mut self,
        proxy: &Proxy,
        kept: &mut Option<Secret>,
        host: &str,
        port: u16,
    ) -> Result<TcpStream, Stop> {
        let name = &proxy.address.host;
        let entry = Entry::password(&proxy.address);
        let mut is_again = false;
        loop {
            if let (Some(user), None) = (&proxy.address.user, &kept) {
                let was_kept = self.me.secrets.is_wrong(&entry);
                let question = Question::Password {
                    user: user.clone(),
                    is_again: is_again && !was_kept,
                    was_kept,
                    is_free: false,
                    said: None,
                };
                *kept = Some(self.secret(None, &entry, question).await?);
            }
            let patience = self.settings.times.connect;
            let reaching = route::reach(proxy, kept.as_ref(), host, port, patience);
            let reaching = timeout(patience * 2, reaching);
            return match self.unless_closed(reaching).await? {
                Ok(Ok(stream)) => {
                    self.me.secrets.settle().await;
                    Ok(stream)
                }
                Ok(Err(Refusal::Login)) if kept.take().is_some() => {
                    self.me.secrets.was_wrong();
                    is_again = true;
                    continue;
                }
                Ok(Err(Refusal::Login)) => Err(Stop::Refused(format!(
                    "The proxy {name} wants a user name and a password"
                ))),
                Ok(Err(Refusal::Says(said))) => {
                    // It listens to those it knows, so the password was not the reason.
                    self.me.secrets.is_innocent();
                    Err(Stop::Failed(format!(
                        "The proxy {name} does not help: {said}"
                    )))
                }
                Ok(Err(Refusal::Unreached(error))) => {
                    self.me.secrets.is_innocent();
                    let said = words(&error.into(), name, proxy.address.port);
                    Err(Stop::Failed(format!("Proxy: {said}")))
                }
                Ok(Err(Refusal::Failed(error))) => {
                    let said = words(&error.into(), name, proxy.address.port);
                    Err(Stop::Failed(format!("Proxy: {said}")))
                }
                Err(_) => Err(Stop::Failed(format!(
                    "The proxy {name} did not answer in time"
                ))),
            };
        }
    }

    /// The connection is closed by now: no server has to wait until the fingerprint is compared.
    async fn judge(&mut self, shown: Shown) -> Stop {
        let Shown { key, known } = shown;
        let now = key.fingerprint(HashAlg::Sha256).to_string();
        let (question, is_new) = match known {
            Ok(Known::New) => (
                Question::NewKey {
                    kind: kind(&key.algorithm()),
                    fingerprint: now,
                },
                true,
            ),
            Ok(Known::Changed { before }) => (Question::ChangedKey { before, now }, false),
            Ok(Known::Revoked) => {
                return Stop::Refused(format!(
                    "The key of {} was revoked in known_hosts",
                    self.me.address.host
                ));
            }
            // Is not kept, or the connection would have gone on.
            Ok(Known::Yes) => return Stop::Again,
            Err(reason) => return Stop::Refused(reason),
        };
        // It was meant for the server with the other key.
        self.me.late = None;
        match self.ask(&question).await {
            Ok(Answer::Trust) => {}
            Ok(_) => return Stop::Closed,
            Err(stop) => return stop,
        }
        let Address { host, port, .. } = self.me.address.clone();
        let known_hosts = self.settings.known_hosts.clone();
        let written = aside(move || {
            if is_new {
                known_hosts.remember(&host, port, &key)
            } else {
                known_hosts.replace(&host, port, &key)
            }
        });
        match self.unless_closed(written).await {
            // The key is checked once more there. It may be another one again.
            Ok(Ok(())) => Stop::Again,
            Ok(Err(error)) => Stop::Refused(format!("known_hosts cannot be written: {error}")),
            Err(stop) => stop,
        }
    }

    async fn work(&mut self, server: Server, mut lost: oneshot::Receiver<Loss>) -> Stop {
        let server = Arc::new(server);
        self.transfers
            .has_line(Some(transfers::Line::Ssh(Arc::downgrade(&server))));
        self.tunnels.has_line(Some(server.clone()));
        self.tell(Status::Works { answers_in: None });
        let (timed, mut times) = mpsc::unbounded_channel();
        let _pings = Aborted(tokio::spawn(ping(
            server.clone(),
            self.settings.times.alive,
            timed,
        )));
        loop {
            tokio::select! {
                reason = &mut lost => {
                    let gone = || format!("{} closed the connection", self.me.address.host);
                    let reason = reason.map_or_else(|_| gone(), |loss| loss.reason);
                    return self.blame(Stop::Failed(reason)).await;
                }
                Some(time) = times.recv() => {
                    self.tell(Status::Works { answers_in: Some(time) });
                }
                order = self.orders.recv() => match order {
                    order @ (None | Some(Order::Close)) => {
                        if order.is_none() {
                            // Half finished files need the connection once more.
                            self.transfers.stop().await;
                        }
                        let bye = server.disconnect(Disconnect::ByApplication, "", "");
                        let _ = timeout(Duration::from_secs(1), bye).await;
                        return Stop::Closed;
                    }
                    Some(Order::Shell { start, opened }) => {
                        let (server, name) = (server.clone(), self.me.address.host.clone());
                        // The server may take its time. The session goes on meanwhile.
                        tokio::spawn(async move {
                            let open = match start.hold.clone() {
                                Some(hold) => kept::open(server, name, start, hold).await,
                                None => remote::open(server, name, start).await,
                            };
                            let open = open.map(|(remote, said)| (Shell::from(remote), said));
                            let _ = opened.send(open);
                        });
                    }
                    Some(Order::Files { opened }) => {
                        let (server, wait) = (server.clone(), self.settings.times.connect);
                        let answer = self.settings.times.files;
                        tokio::spawn(async move {
                            let _ = opened.send(files::open(server, wait, answer).await);
                        });
                    }
                    Some(Order::Raise { raised, opened }) => {
                        let (server, answer) = (server.clone(), self.settings.times.files);
                        tokio::spawn(async move {
                            let _ = opened.send(raise::open(server, raised, answer).await);
                        });
                    }
                    Some(Order::Look { seen }) => {
                        let server = server.clone();
                        tokio::spawn(async move {
                            let _ = seen.send(health::ask(server).await);
                        });
                    }
                    Some(Order::Ask { command, answer }) => {
                        let server = Arc::downgrade(&server);
                        tokio::spawn(async move {
                            let asking = file_work::answer(&server, command.into_bytes(), SAID);
                            let said = timeout(PATIENCE, asking).await;
                            let _ = answer.send(said.ok().and_then(Result::ok).map(|it| it.1));
                        });
                    }
                    Some(Order::Pulse { begun }) => {
                        let _ = begun.send(Pulse::begin(Arc::downgrade(&server)));
                    }
                    Some(Order::Run { script, patience, mut said }) => {
                        let server = server.clone();
                        tokio::spawn(async move {
                            tokio::select! {
                                (all, is_whole) = health::run(server, &script, patience) => {
                                    if is_whole {
                                        let _ = said.send(all);
                                    }
                                }
                                () = said.closed() => {}
                            }
                        });
                    }
                    Some(Order::RunAsRoot { raised, script, patience, said }) => {
                        let server = Arc::downgrade(&server);
                        tokio::spawn(async move {
                            let asking = raised.say(&server, script.as_bytes(), SAID);
                            let told = match timeout(patience, asking).await {
                                Ok(told) => told.map(Some),
                                Err(_) => Ok(None),
                            };
                            let _ = said.send(told);
                        });
                    }
                    Some(Order::Helper { begun }) => {
                        let server = Arc::downgrade(&server);
                        let open: completion::Open =
                            Box::new(move || Box::pin(completion::open(server.clone())));
                        tokio::spawn(async move {
                            let _ = begun.send(Helper::begin(open).await);
                        });
                    }
                    Some(Order::Answer(_) | Order::Reconnect) => {}
                }
            }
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

async fn ping(server: Arc<Server>, pause: Duration, timed: mpsc::UnboundedSender<Duration>) {
    loop {
        let start = Instant::now();
        if server.send_ping().await.is_err() || server.is_closed() {
            return;
        }
        if timed.send(start.elapsed()).is_err() {
            return;
        }
        sleep(pause).await;
    }
}

fn unreadable(error: &io::Error) -> String {
    format!("known_hosts cannot be read: {error}")
}

/// As ssh-keygen calls it.
fn kind(algorithm: &Algorithm) -> String {
    match algorithm {
        Algorithm::Ed25519 => "ED25519".to_owned(),
        Algorithm::Ecdsa { .. } => "ECDSA".to_owned(),
        Algorithm::Rsa { .. } => "RSA".to_owned(),
        other => other.as_str().to_uppercase(),
    }
}

/// Asks for a key of a kind that is known already. Others would look like a changed key.
fn preferred(known: &[Algorithm]) -> Preferred {
    let is_known = |algorithm: &Algorithm| {
        known.iter().any(|known| match (known, algorithm) {
            // The same key, whatever it signs with.
            (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
            (known, algorithm) => known == algorithm,
        })
    };
    let usual = Preferred::default();
    let mut key = usual.key.to_vec();
    key.sort_by_key(|algorithm| !is_known(algorithm));
    Preferred {
        key: Cow::Owned(key),
        ..usual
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

/// The end of a connection.
pub(crate) struct Loss {
    reason: String,
    /// The server took its leave. Otherwise the network failed, or the server did.
    is_said: bool,
}

/// The key of the server, when it is not simply the right one.
struct Shown {
    key: PublicKey,
    known: Result<Known, String>,
}

/// Hears what the server says beside the terminals.
pub(crate) struct Ears {
    host: String,
    port: u16,
    known_hosts: KnownHosts,
    shown: Arc<Mutex<Option<Shown>>>,
    lost: Option<oneshot::Sender<Loss>>,
    guests: Option<Arc<Guests>>,
}

impl client::Handler for Ears {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Certificates are never asked for.
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        let (known_hosts, host, port) = (self.known_hosts.clone(), self.host.clone(), self.port);
        let checked = key.clone();
        let known = aside(move || known_hosts.check(&host, port, &checked)).await;
        if matches!(known, Ok(Known::Yes)) {
            return Ok(true);
        }
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(Shown {
            key: key.clone(),
            known: known.map_err(|error| unreadable(&error)),
        });
        Ok(false)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // Whatever is dropped here is refused.
        if let Some(guests) = &self.guests {
            guests.receive(port, (channel, reply)).await;
        }
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        let is_said = matches!(reason, DisconnectReason::ReceivedDisconnect(_));
        let (reason, result) = match reason {
            DisconnectReason::ReceivedDisconnect(_) => {
                (format!("{} closed the connection", self.host), Ok(()))
            }
            DisconnectReason::Error(error) => (words(&error, &self.host, self.port), Err(error)),
        };
        if let Some(lost) = self.lost.take() {
            let _ = lost.send(Loss { reason, is_said });
        }
        result
    }
}
