//! What the window can want of a connection.

use super::*;

/// What a command may say that runs beside the terminals, and how long it may take.
pub(super) const SAID: usize = 64 * 1024;

pub(super) const PATIENCE: Duration = Duration::from_secs(3);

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

pub(super) type Opened = (Shell, Receiver<Said>);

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

/// Ends with everything in it when it is dropped.
pub struct Session {
    pub(super) orders: mpsc::UnboundedSender<Order>,
    pub(super) wanted: Arc<Mutex<Settings>>,
    pub(super) offers: Receiver<Offer>,
    pub(super) transfers: Transfers,
    pub(super) tunnels: Tunnels,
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
