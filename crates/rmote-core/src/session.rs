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
    Address, Credential, Error, FileError, Files, Known, KnownHosts, Offer, Said, Secret, Shell,
    Vault, Way, With, files, remote,
    secrets::Secrets,
    transfers::{self, Transfers},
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
    Asks(Question),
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
    },
    /// An empty answer passes over the key.
    Passphrase {
        file: PathBuf,
        is_again: bool,
        was_kept: bool,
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
                    is_again, was_kept, ..
                }
                | Self::Passphrase {
                    is_again, was_kept, ..
                } => (*is_again, *was_kept) = (false, false),
                Self::Server { is_again, .. } | Self::Unlock { is_again } => *is_again = false,
                Self::User { names } => names.clear(),
                Self::NewKey { .. } | Self::ChangedKey { .. } => {}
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
    Cancel,
}

enum Order {
    Answer(Answer),
    Reconnect,
    Close,
    /// Is dropped without an answer when there is no connection.
    Shell {
        columns: u16,
        lines: u16,
        opened: oneshot::Sender<Result<Opened, Error>>,
    },
    /// The same.
    Files {
        opened: oneshot::Sender<Result<Files, FileError>>,
    },
}

type Opened = (Shell, Receiver<Said>);
/// How to sign in, and with which credential.
type Ways = (Way, Option<u64>);

/// Ends with everything in it when it is dropped.
pub struct Session {
    orders: mpsc::UnboundedSender<Order>,
    way: Arc<Mutex<Ways>>,
    offers: Receiver<Offer>,
    transfers: Transfers,
}

impl Session {
    /// Never waits. The status tells how it goes.
    pub fn connect(address: Address, settings: Settings) -> (Self, Receiver<Status>) {
        let way = Arc::new(Mutex::new((settings.way.clone(), settings.credential)));
        let (orders, ordered) = mpsc::unbounded_channel();
        let (told, status) = async_channel::unbounded();
        let (offering, offers) = async_channel::unbounded();
        let transfers = Transfers::new(settings.times.connect, settings.times.files);
        match net() {
            Some(net) => {
                let worker = Worker {
                    user: address.user.clone().unwrap_or_default(),
                    address,
                    typed: None,
                    last: None,
                    credential: None,
                    secrets: Secrets::new(settings.vault.clone(), offering),
                    all: (settings.keys.clone(), settings.agent.clone()),
                    way: way.clone(),
                    settings,
                    orders: ordered,
                    told,
                    late: None,
                    given: None,
                    passed: 0,
                    transfers: transfers.shared(),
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
            way,
            offers,
            transfers,
        };
        (this, status)
    }

    /// From the next time on. What is there now stays.
    pub fn sign_in_by(&self, way: Way, credential: Option<u64>) {
        *self.way.lock().unwrap_or_else(PoisonError::into_inner) = (way, credential);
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
        columns: u16,
        lines: u16,
    ) -> impl Future<Output = Result<Opened, Error>> + Send + use<> {
        let (opened, answer) = oneshot::channel();
        let _ = self.orders.send(Order::Shell {
            columns,
            lines,
            opened,
        });
        async move { answer.await.unwrap_or(Err(Error::Lost)) }
    }

    /// A look at the files of the server, without signing in once more. Only when it works.
    pub fn files(&self) -> impl Future<Output = Result<Files, FileError>> + Send + use<> {
        let (opened, answer) = oneshot::channel();
        let _ = self.orders.send(Order::Files { opened });
        async move { answer.await.unwrap_or(Err(FileError::Lost)) }
    }

    /// They wait while there is no connection.
    pub fn transfers(&self) -> &Transfers {
        &self.transfers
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

pub(crate) struct Worker {
    pub(crate) address: Address,
    pub(crate) user: String,
    pub(crate) settings: Settings,
    pub(crate) secrets: Secrets,
    /// Who signs in, if the user had to say it. Stays as long as the connection comes back.
    pub(crate) typed: Option<String>,
    /// The one before.
    pub(crate) last: Option<String>,
    pub(crate) credential: Option<Credential>,
    way: Arc<Mutex<Ways>>,
    /// Every key and the agent, whether the way uses them or not.
    all: (Vec<PathBuf>, Agent),
    orders: mpsc::UnboundedReceiver<Order>,
    told: Sender<Status>,
    /// Given when the server had already hung up. The next connection uses it.
    late: Option<(Question, Answer)>,
    /// The last answer, until the server has said something to it.
    pub(crate) given: Option<(Question, Answer)>,
    /// How many keys earlier connections have tried. A server takes only a few in each.
    pub(crate) passed: usize,
    transfers: Arc<transfers::Shared>,
}

impl Worker {
    async fn run(mut self) {
        // An address that never worked is probably wrong, so only a loss is repaired without asking.
        let mut has_worked = false;
        let mut losses = 0;
        loop {
            let stop = match self.sign_on().await {
                Ok((server, lost)) => {
                    has_worked = true;
                    losses = 0;
                    let stop = self.work(server, lost).await;
                    self.transfers.has_line(None);
                    stop
                }
                Err(stop) => stop,
            };
            if !matches!(stop, Stop::Again) {
                self.late = None;
                self.passed = 0;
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

    /// The next attempt is a wish of the user.
    fn begin_anew(&mut self) {
        self.last = self.typed.take().or(self.last.take());
        self.secrets.begin_anew();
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
                            self.tell(Status::Closed);
                        }
                    }
                    Some(Order::Answer(_) | Order::Shell { .. } | Order::Files { .. }) => {}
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

    async fn ask(&mut self, question: &Question) -> Result<Answer, Stop> {
        self.tell(Status::Asks(question.clone()));
        loop {
            match self.orders.recv().await {
                None | Some(Order::Close | Order::Answer(Answer::Cancel)) => {
                    return Err(Stop::Closed);
                }
                Some(Order::Answer(answer)) => return Ok(answer),
                Some(Order::Reconnect | Order::Shell { .. } | Order::Files { .. }) => {}
            }
        }
    }

    pub(crate) fn has_late(&self, question: &Question) -> bool {
        self.late
            .as_ref()
            .is_some_and(|(asked, _)| asked.is_like(question))
    }

    /// People need longer for an answer than some servers wait. Then the answer is kept for the next
    /// connection, once.
    pub(crate) async fn ask_beside(
        &mut self,
        server: &Server,
        question: Question,
    ) -> Result<Answer, Stop> {
        self.given = None;
        if let Some((_, answer)) = self.late.take_if(|(asked, _)| asked.is_like(&question)) {
            return Ok(answer);
        }
        let answer = self.ask(&question).await?;
        if server.is_closed() {
            self.late = Some((question, answer));
            return Err(Stop::Again);
        }
        self.tell(Status::SigningIn);
        self.given = Some((question, answer.clone()));
        Ok(answer)
    }

    /// Whoever wants only one of them gets only that.
    async fn choose_way(&mut self) -> Result<(), Stop> {
        let ways = {
            let ways = self.way.lock().unwrap_or_else(PoisonError::into_inner);
            ways.clone()
        };
        let (mut way, credential) = ways;
        self.credential = match credential {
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
        match &self.credential {
            Some(Credential {
                with: With::Key(file),
                ..
            }) => way = Way::Key(file.clone()),
            Some(_) => way = Way::Password,
            None => {}
        }
        if way != self.settings.way {
            self.passed = 0;
            self.late = None;
        }
        let (mut keys, mut agent) = self.all.clone();
        match &way {
            Way::Any => {}
            Way::Key(file) => (keys, agent) = (vec![file.clone()], Agent::None),
            Way::Agent => keys.clear(),
            Way::Password => (keys, agent) = (Vec::new(), Agent::None),
        }
        self.settings.keys = keys;
        self.settings.agent = agent;
        self.settings.way = way;
        Ok(())
    }

    async fn sign_on(&mut self) -> Result<(Server, oneshot::Receiver<Loss>), Stop> {
        self.tell(Status::Connecting);
        self.choose_way().await?;
        let (mut server, mut lost) = self.open().await?;
        self.tell(Status::SigningIn);
        let result = self.sign_in(&mut server).await;
        let given = self.given.take();
        if let Err(stop) = result {
            return Err(self.why(stop, given, &mut lost).await);
        }
        self.late = None;
        self.passed = 0;
        self.secrets.settle().await;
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
                self.late = given;
                Stop::Again
            }
            Ok(Ok(Loss { reason, .. })) => Stop::Failed(reason),
            Ok(Err(_)) => stop,
        }
    }

    /// Gets as far as the key of the server, and no further if it is not the right one.
    async fn open(&mut self) -> Result<(Server, oneshot::Receiver<Loss>), Stop> {
        let Address { host, port, .. } = self.address.clone();
        let known_hosts = self.settings.known_hosts.clone();
        let kinds = {
            let (known_hosts, host) = (known_hosts.clone(), host.clone());
            self.unless_closed(aside(move || known_hosts.kinds(&host, port)))
                .await?
        };
        let kinds = kinds.map_err(|error| Stop::Refused(unreadable(&error)))?;
        let mut config = client::Config::default();
        config.preferred = preferred(&kinds);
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
        };
        let connecting = timeout(self.settings.times.connect, async {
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
                    self.address.host
                ));
            }
            // Is not kept, or the connection would have gone on.
            Ok(Known::Yes) => return Stop::Again,
            Err(reason) => return Stop::Refused(reason),
        };
        // It was meant for the server with the other key.
        self.late = None;
        match self.ask(&question).await {
            Ok(Answer::Trust) => {}
            Ok(_) => return Stop::Closed,
            Err(stop) => return stop,
        }
        let Address { host, port, .. } = self.address.clone();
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
        self.transfers.has_line(Some(server.clone()));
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
                    let gone = || format!("{} closed the connection", self.address.host);
                    return Stop::Failed(reason.map_or_else(|_| gone(), |loss| loss.reason));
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
                    Some(Order::Shell { columns, lines, opened }) => {
                        let (server, name) = (server.clone(), self.address.host.clone());
                        // The server may take its time. The session goes on meanwhile.
                        tokio::spawn(async move {
                            let open = remote::open(server, name, columns, lines).await;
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
                    Some(Order::Answer(_) | Order::Reconnect) => {}
                }
            }
        }
    }

    pub(crate) fn words(&self, error: &russh::Error) -> String {
        words(error, &self.address.host, self.address.port)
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

fn words(error: &russh::Error, host: &str, port: u16) -> String {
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
