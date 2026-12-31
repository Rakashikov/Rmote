//! Ports that lead through the connection to one server. They outlive a lost connection.

use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use russh::{Channel, ChannelOpenFailure, client};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf, copy_bidirectional},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::{Notify, mpsc, watch},
    task::{JoinHandle, JoinSet},
    time::{sleep, timeout},
};

use crate::{
    session::{Aborted, Server, net},
    socks,
};

/// So many may be on their way through one tunnel.
const MOST: usize = 512;
/// Between two reports.
const PAUSE: Duration = Duration::from_millis(200);
/// How far to look for a port that nobody has.
const NEAR: u16 = 200;
/// Until the server is asked once more for a port that it did not open. Then twice as long, and so on.
const AGAIN: Duration = Duration::from_secs(2);
const LONGEST: Duration = Duration::from_secs(60);
/// To take back what the server was asked for.
const TIDYING: Duration = Duration::from_secs(2);

/// Who can reach what.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Course {
    /// A service of the server, from this computer.
    #[default]
    Local,
    /// A service of this computer, from the server.
    Remote,
    /// Anything that the server can reach, from this computer.
    Dynamic,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct End {
    pub host: String,
    pub port: u16,
}

impl End {
    pub fn local(port: u16) -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port,
        }
    }
}

impl std::fmt::Display for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tunnel {
    pub id: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default)]
    pub course: Course,
    /// On this computer. It listens there, unless the course is [`Course::Remote`].
    pub here: End,
    /// As the server sees it. Without a meaning for [`Course::Dynamic`].
    pub there: End,
    /// Others in the network may use it as well.
    #[serde(default)]
    pub is_shared: bool,
    #[serde(default)]
    pub is_on: bool,
}

/// Those of one server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelList {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub list: Vec<Tunnel>,
    /// Those that are on begin together with the connection.
    pub starts: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TunnelState {
    Off,
    /// For the connection.
    Waits,
    Works {
        /// Who is on the way through it now.
        visitors: usize,
        /// In both directions, since it was switched on.
        bytes: u64,
        /// Why the last one got nowhere.
        trouble: Option<String>,
    },
    Failed(Obstacle),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Obstacle {
    /// Another program of this computer has the port.
    Taken {
        port: u16,
        free: Option<u16>,
    },
    /// The server does not open this port.
    Forbidden(u16),
    /// The server allows no tunnels at all.
    Refused,
    Other(String),
}

/// All of them end when it is dropped.
pub struct Tunnels {
    orders: mpsc::UnboundedSender<Vec<Tunnel>>,
    changes: Receiver<Vec<(u64, TunnelState)>>,
}

impl Tunnels {
    pub(crate) fn new(wait: Duration) -> (Self, Arc<Shared>) {
        let (orders, ordered) = mpsc::unbounded_channel();
        let (told, changes) = async_channel::unbounded();
        let shared = Arc::new(Shared {
            line: watch::channel(None).0,
            guests: Arc::default(),
            changed: Notify::new(),
            wait,
        });
        if let Some(net) = net() {
            net.spawn(manage(shared.clone(), ordered, told));
        }
        (Self { orders, changes }, shared)
    }

    /// These, and no others. Those that stay the same are not disturbed.
    pub fn set(&self, tunnels: Vec<Tunnel>) {
        let _ = self.orders.send(tunnels);
    }

    /// One listener gets how all of them are, whenever something is different.
    pub fn changes(&self) -> Receiver<Vec<(u64, TunnelState)>> {
        self.changes.clone()
    }
}

pub(crate) struct Shared {
    line: watch::Sender<Option<Arc<Server>>>,
    guests: Arc<Guests>,
    changed: Notify,
    wait: Duration,
}

impl Shared {
    pub(crate) fn has_line(&self, server: Option<Arc<Server>>) {
        self.line.send_replace(server);
        self.changed.notify_one();
    }

    pub(crate) fn guests(&self) -> Arc<Guests> {
        self.guests.clone()
    }
}

/// Somebody at the server, who wants to come here.
pub(crate) type Guest = (Channel<client::Msg>, client::ChannelOpenHandle);

/// The ports of the server that were asked for. Nobody comes in by another one.
#[derive(Default)]
pub(crate) struct Guests(Mutex<HashMap<u32, mpsc::UnboundedSender<Guest>>>);

impl Guests {
    /// Not when another tunnel has it.
    fn open(&self, port: u32, door: mpsc::UnboundedSender<Guest>) -> bool {
        let mut doors = lock(&self.0);
        let is_free = !doors.contains_key(&port);
        if is_free {
            doors.insert(port, door);
        }
        is_free
    }

    pub(crate) async fn receive(&self, port: u32, guest: Guest) {
        let door = lock(&self.0).get(&port).cloned();
        let refused = match door {
            Some(door) => door.send(guest).err().map(|error| error.0),
            None => Some(guest),
        };
        if let Some((_, reply)) = refused {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What is known of one tunnel.
#[derive(Default)]
struct Told {
    is_ready: Mutex<bool>,
    obstacle: Mutex<Option<Obstacle>>,
    trouble: Mutex<Option<String>>,
    visitors: AtomicUsize,
    bytes: AtomicU64,
}

impl Told {
    fn state(&self) -> TunnelState {
        if let Some(obstacle) = &*lock(&self.obstacle) {
            return TunnelState::Failed(obstacle.clone());
        }
        if !*lock(&self.is_ready) {
            return TunnelState::Waits;
        }
        TunnelState::Works {
            visitors: self.visitors.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
            trouble: lock(&self.trouble).clone(),
        }
    }
}

struct Job {
    tunnel: Tunnel,
    told: Arc<Told>,
    /// Without one it is off.
    running: Option<(watch::Sender<bool>, Aborted<()>)>,
}

/// What it is called does not matter to the one that runs.
fn is_same(one: &Tunnel, other: &Tunnel) -> bool {
    let nameless = |tunnel: &Tunnel| Tunnel {
        name: String::new(),
        ..tunnel.clone()
    };
    nameless(one) == nameless(other)
}

async fn manage(
    shared: Arc<Shared>,
    mut ordered: mpsc::UnboundedReceiver<Vec<Tunnel>>,
    told: Sender<Vec<(u64, TunnelState)>>,
) {
    let mut jobs: Vec<Job> = Vec::new();
    let mut last = Vec::new();
    loop {
        tokio::select! {
            order = ordered.recv() => {
                let Some(tunnels) = order else {
                    return;
                };
                let mut before = std::mem::take(&mut jobs);
                let mut kept = Vec::new();
                before.retain_mut(|job| {
                    let stays = tunnels.iter().any(|one| is_same(one, &job.tunnel));
                    if stays {
                        kept.push(Job {
                            tunnel: job.tunnel.clone(),
                            told: job.told.clone(),
                            running: job.running.take(),
                        });
                    }
                    !stays
                });
                // Their ports may be wanted again at once.
                let ending: Vec<_> = before.into_iter().filter_map(|job| job.running).collect();
                for (stop, _) in &ending {
                    stop.send_replace(true);
                }
                for (_, mut task) in ending {
                    let _ = timeout(TIDYING + PAUSE, &mut task.0).await;
                }
                jobs = tunnels.into_iter().map(|tunnel| {
                    let same = kept.iter().position(|job| is_same(&job.tunnel, &tunnel));
                    match same {
                        Some(ix) => Job { tunnel, ..kept.swap_remove(ix) },
                        None => begin(tunnel, &shared),
                    }
                }).collect();
            }
            () = shared.changed.notified() => {}
        }
        let now: Vec<_> = jobs
            .iter()
            .map(|job| {
                let state = match job.running {
                    Some(_) => job.told.state(),
                    None => TunnelState::Off,
                };
                (job.tunnel.id, state)
            })
            .collect();
        if now != last {
            if told.send(now.clone()).await.is_err() {
                return;
            }
            last = now;
            // A stream of bytes would report without an end.
            sleep(PAUSE).await;
        }
    }
}

fn begin(tunnel: Tunnel, shared: &Arc<Shared>) -> Job {
    let told = Arc::<Told>::default();
    let running = tunnel.is_on.then(|| {
        let (stop, stopped) = watch::channel(false);
        let way = Way {
            tunnel: tunnel.clone(),
            told: told.clone(),
            shared: shared.clone(),
        };
        let task: JoinHandle<()> = tokio::spawn(way.run(stopped));
        (stop, Aborted(task))
    });
    Job {
        tunnel,
        told,
        running,
    }
}

#[derive(Clone)]
struct Way {
    tunnel: Tunnel,
    told: Arc<Told>,
    shared: Arc<Shared>,
}

/// Counts as long as it is there.
struct Visit(Way);

impl Visit {
    /// `None` when there are too many.
    fn begin(way: &Way) -> Option<Self> {
        if way.told.visitors.fetch_add(1, Ordering::Relaxed) >= MOST {
            way.told.visitors.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        way.shared.changed.notify_one();
        Some(Self(way.clone()))
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        self.0.told.visitors.fetch_sub(1, Ordering::Relaxed);
        self.0.shared.changed.notify_one();
    }
}

impl Way {
    async fn run(self, mut stopped: watch::Receiver<bool>) {
        let stop = async move {
            let _ = stopped.wait_for(|stop| *stop).await;
        };
        match self.tunnel.course {
            Course::Local | Course::Dynamic => tokio::select! {
                () = self.listen_here() => {}
                () = stop => {}
            },
            Course::Remote => self.listen_there(stop).await,
        }
    }

    fn fails(&self, obstacle: Option<Obstacle>) {
        *lock(&self.told.obstacle) = obstacle;
        self.shared.changed.notify_one();
    }

    fn is_ready(&self, is_ready: bool) {
        *lock(&self.told.is_ready) = is_ready;
        self.shared.changed.notify_one();
    }

    fn trouble(&self, trouble: Option<String>) {
        *lock(&self.told.trouble) = trouble;
        self.shared.changed.notify_one();
    }

    async fn listen_here(&self) {
        let port = self.tunnel.here.port;
        let listener = match listen(port, self.tunnel.is_shared) {
            Ok(listener) => listener,
            Err(error) => {
                let is_taken = matches!(
                    error.kind(),
                    // Windows says the second for ports that it keeps for itself.
                    io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                );
                self.fails(Some(if is_taken {
                    let free = near(port);
                    Obstacle::Taken { port, free }
                } else {
                    Obstacle::Other(error.to_string())
                }));
                return std::future::pending().await;
            }
        };
        let mut line = self.shared.line.subscribe();
        let mut visits = JoinSet::new();
        loop {
            self.is_ready(line.borrow_and_update().is_some());
            tokio::select! {
                changed = line.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    // The next server, or the same with other rules, may say something else.
                    self.fails(None);
                }
                Some(_) = visits.join_next(), if !visits.is_empty() => {}
                visitor = listener.accept() => match visitor {
                    Ok((stream, from)) => {
                        if let Some(visit) = Visit::begin(self) {
                            visits.spawn(visit.lead_there(stream, from));
                        }
                    }
                    // Without a pause it would do nothing else.
                    Err(_) => sleep(PAUSE).await,
                }
            }
        }
    }

    async fn listen_there(&self, stop: impl Future<Output = ()>) {
        let port = u32::from(self.tunnel.there.port);
        let address = if self.tunnel.is_shared {
            "0.0.0.0"
        } else {
            "localhost"
        };
        let (door, mut guests) = mpsc::unbounded_channel();
        // Before the server is asked: the first guest may come with the answer.
        if !self.shared.guests.open(port, door) {
            self.fails(Some(Obstacle::Forbidden(self.tunnel.there.port)));
            return stop.await;
        }
        let mut line = self.shared.line.subscribe();
        let mut visits = JoinSet::new();
        let mut open: Option<Arc<Server>> = None;
        let work = async {
            let mut rest = AGAIN;
            let mut is_again = false;
            loop {
                let server = line.borrow_and_update().clone();
                self.is_ready(false);
                if !is_again {
                    self.fails(None);
                    rest = AGAIN;
                }
                open = None;
                let mut again = None;
                if let Some(server) = server {
                    // It may open the port after nobody waits for it any more.
                    open = Some(server.clone());
                    let asked = server.tcpip_forward(address, port);
                    match timeout(self.shared.wait, asked).await {
                        Ok(Ok(_)) => {
                            self.fails(None);
                            self.is_ready(true);
                        }
                        Ok(Err(russh::Error::RequestDenied)) => {
                            open = None;
                            self.fails(Some(Obstacle::Forbidden(self.tunnel.there.port)));
                            // Our own lost connection may have it, until the server sees that.
                            again = Some(rest);
                            rest = (rest * 2).min(LONGEST);
                        }
                        // The connection is lost, and the next one is asked again.
                        Ok(Err(_)) => open = None,
                        Err(_) => {
                            let why = "The server did not answer in time".to_owned();
                            self.fails(Some(Obstacle::Other(why)));
                        }
                    }
                }
                let time = async {
                    match again {
                        Some(rest) => sleep(rest).await,
                        None => std::future::pending().await,
                    }
                };
                tokio::pin!(time);
                loop {
                    tokio::select! {
                        changed = line.changed() => {
                            if changed.is_err() {
                                return;
                            }
                            is_again = false;
                            break;
                        }
                        () = &mut time => {
                            is_again = true;
                            break;
                        }
                        Some(_) = visits.join_next(), if !visits.is_empty() => {}
                        Some(guest) = guests.recv() => {
                            // Dropping the answer refuses it.
                            if let Some(visit) = Visit::begin(self) {
                                visits.spawn(visit.lead_here(guest));
                            }
                        }
                    }
                }
            }
        };
        tokio::select! {
            () = work => {}
            () = stop => {}
        }
        lock(&self.shared.guests.0).remove(&port);
        if let Some(server) = open {
            let _ = timeout(TIDYING, server.cancel_tcpip_forward(address, port)).await;
        }
    }

    /// The connection it is on is over.
    async fn is_lost(&self, server: &Arc<Server>) {
        let mut line = self.shared.line.subscribe();
        let is_other =
            |now: &Option<Arc<Server>>| now.as_ref().is_none_or(|now| !Arc::ptr_eq(now, server));
        let _ = line.wait_for(is_other).await;
    }
}

impl Visit {
    async fn lead_there(self, stream: TcpStream, from: SocketAddr) {
        let way = &self.0;
        let _ = stream.set_nodelay(true);
        let mut stream = Counted {
            stream,
            way: way.clone(),
        };
        let is_proxy = way.tunnel.course == Course::Dynamic;
        let end = if is_proxy {
            match timeout(way.shared.wait, socks::listen(&mut stream)).await {
                Ok(Ok(end)) => end,
                _ => return,
            }
        } else {
            way.tunnel.there.clone()
        };
        let mut line = way.shared.line.subscribe();
        // It may be back in a moment.
        let server = timeout(way.shared.wait, line.wait_for(Option::is_some)).await;
        let Some(server) = server.ok().and_then(|it| it.ok()?.clone()) else {
            return;
        };
        let opening = server.channel_open_direct_tcpip(
            &*end.host,
            end.port.into(),
            from.ip().to_string(),
            from.port().into(),
        );
        let (reply, trouble) = match timeout(way.shared.wait, opening).await {
            Ok(Ok(channel)) => {
                way.fails(None);
                way.trouble(None);
                if is_proxy
                    && socks::answer(&mut stream, socks::Reply::Done)
                        .await
                        .is_err()
                {
                    return;
                }
                let mut channel = channel.into_stream();
                tokio::select! {
                    _ = copy_bidirectional(&mut stream, &mut channel) => {}
                    () = way.is_lost(&server) => {}
                }
                return;
            }
            Ok(Err(russh::Error::ChannelOpenFailure(
                ChannelOpenFailure::AdministrativelyProhibited,
            ))) => {
                // For a proxy it can be about this one address.
                if is_proxy {
                    way.trouble(Some(format!(
                        "The server refused the way to {end}. If all fail, it allows no tunnels \
                         (AllowTcpForwarding)"
                    )));
                } else {
                    way.fails(Some(Obstacle::Refused));
                }
                (socks::Reply::Forbidden, None)
            }
            Ok(Err(russh::Error::ChannelOpenFailure(_))) => (
                socks::Reply::Refused,
                Some(format!("Nobody answers at {end} there")),
            ),
            // The connection is lost, and the strip above the terminal says so.
            Ok(Err(_)) => (socks::Reply::Refused, None),
            Err(_) => (
                socks::Reply::Refused,
                Some(format!("{end} did not answer in time")),
            ),
        };
        if is_proxy {
            // Pages with an address that is gone are usual.
            let _ = socks::answer(&mut stream, reply).await;
        } else if trouble.is_some() {
            way.trouble(trouble);
        }
    }

    async fn lead_here(self, (channel, reply): Guest) {
        let way = &self.0;
        let here = &way.tunnel.here;
        let connecting = TcpStream::connect((&*here.host, here.port));
        let Ok(Ok(stream)) = timeout(way.shared.wait, connecting).await else {
            way.trouble(Some(format!("Nobody answers at {here} on this computer")));
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return;
        };
        let Some(server) = way.shared.line.borrow().clone() else {
            return;
        };
        reply.accept().await;
        way.trouble(None);
        let _ = stream.set_nodelay(true);
        let mut stream = Counted {
            stream,
            way: way.clone(),
        };
        let mut channel = channel.into_stream();
        tokio::select! {
            _ = copy_bidirectional(&mut stream, &mut channel) => {}
            () = way.is_lost(&server) => {}
        }
    }
}

/// Everybody else would still answer at the same port of the other addresses, and Windows would not
/// say so. Nobody listens for that, so the firewall does not ask.
fn is_free(port: u16) -> io::Result<()> {
    TcpSocket::new_v4()?.bind((Ipv4Addr::UNSPECIFIED, port).into())?;
    let there = TcpSocket::new_v6().and_then(|it| it.bind((Ipv6Addr::UNSPECIFIED, port).into()));
    match there {
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => Err(error),
        // A computer without IPv6.
        _ => Ok(()),
    }
}

fn listen(port: u16, is_shared: bool) -> io::Result<TcpListener> {
    is_free(port)?;
    let address = if is_shared {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let socket = TcpSocket::new_v4()?;
    socket.bind((address, port).into())?;
    socket.listen(128)
}

fn near(port: u16) -> Option<u16> {
    let mut ports = (port..=u16::MAX).skip(1).take(NEAR.into());
    ports.find(|port| listen(*port, false).is_ok())
}

/// The first one from here on that nobody has.
pub fn free_port(from: u16) -> impl Future<Output = Option<u16>> + Send + use<> {
    let task = net().map(|net| {
        net.spawn(async move {
            if listen(from, false).is_ok() {
                Some(from)
            } else {
                near(from)
            }
        })
    });
    async move { task?.await.ok()? }
}

/// Tells how much has gone through.
struct Counted {
    stream: TcpStream,
    way: Way,
}

impl Counted {
    fn add(&self, count: usize) {
        self.way
            .told
            .bytes
            .fetch_add(count as u64, Ordering::Relaxed);
        self.way.shared.changed.notify_one();
    }
}

impl AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let read = Pin::new(&mut self.stream).poll_read(cx, buffer);
        let count = buffer.filled().len() - before;
        if count > 0 {
            self.add(count);
        }
        read
    }
}

impl AsyncWrite for Counted {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(cx, bytes);
        if let Poll::Ready(Ok(count)) = &written {
            self.add(*count);
        }
        written
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
