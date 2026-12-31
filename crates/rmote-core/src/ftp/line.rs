//! One connection to a server of FTP. It does one thing at a time, and the bytes of files have a
//! connection of their own, for every file a new one.

use std::{
    io,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use rustls::{ClientConfig, pki_types::ServerName};
use socket2::{SockRef, TcpKeepalive};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
    sync::watch,
    time::timeout,
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use zeroize::Zeroizing;

use super::{
    list::{self, Entry},
    reply::{Nonsense, Reading, Reply},
    tls::{self, Judge},
};
use crate::{
    FileError, Kind, Proxy, RemotePath, Secret, SeenCertificate, route, route::Refusal,
    storage::About,
};

/// A longer list is not read.
const LIST: usize = 64 * 1024 * 1024;
/// How often a quiet connection is used, so that nobody on the way forgets it.
const AWAKE: Duration = Duration::from_secs(30);
/// Until a server has let go of the last file.
const LETTING_GO: Duration = Duration::from_secs(5);

/// So many times the usual a server may be busy before it begins.
const PATIENCE: u32 = 4;

/// How the server is spoken to, once that is clear. It never becomes less by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Secure {
    Explicit,
    Implicit,
    No,
}

/// Everything that a further connection to the same server needs.
#[derive(Clone)]
pub(crate) struct Dial {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) secure: Secure,
    pub(crate) config: Option<ClientConfig>,
    pub(crate) judge: Option<Arc<Judge>>,
    pub(crate) proxy: Option<(Proxy, Option<Secret>)>,
    /// Until it is connected.
    pub(crate) connect: Duration,
    /// Until it answers.
    pub(crate) answer: Duration,
    /// Everything ends at once.
    pub(crate) closing: watch::Receiver<bool>,
}

#[derive(Debug)]
pub(crate) enum Trouble {
    Io(io::Error),
    Late,
    /// It speaks something else.
    Nonsense,
    /// It ends the connection, or does not want one, in its own words.
    Says(String),
    /// It cannot encrypt.
    Open,
    Untrusted(Box<SeenCertificate>),
    Tls(String),
    Proxy(Refusal),
    Closed,
    /// The password was right before.
    Wrong,
    /// It would be a second command.
    Name,
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<Nonsense> for Trouble {
    fn from(_: Nonsense) -> Self {
        Self::Nonsense
    }
}

impl From<Trouble> for FileError {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Late => Self::Io("The server did not answer in time".to_owned()),
            Trouble::Untrusted(_) => {
                Self::Refused("it shows another certificate for its files".to_owned())
            }
            Trouble::Tls(said) => Self::Refused(said),
            Trouble::Name => Self::Refused("FTP cannot tell a name with a line break".to_owned()),
            Trouble::Wrong => Self::Refused("it does not accept the password any more".to_owned()),
            _ => Self::Lost,
        }
    }
}

pub(crate) enum Stream {
    Open(TcpStream),
    Secret(Box<TlsStream<TcpStream>>),
}

impl Stream {
    async fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Open(stream) => stream.read(bytes).await,
            Self::Secret(stream) => stream.read(bytes).await,
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Open(stream) => stream.write_all(bytes).await,
            Self::Secret(stream) => {
                stream.write_all(bytes).await?;
                stream.flush().await
            }
        }
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        match self {
            Self::Open(stream) => stream.shutdown().await,
            Self::Secret(stream) => stream.shutdown().await,
        }
    }
}

/// What this server can do. Whatever it does not know is not asked for again.
#[derive(Clone, Copy, Debug)]
struct Abilities {
    facts: bool,
    size: bool,
    time: bool,
    extended: bool,
    all: bool,
}

pub(crate) enum Login {
    In,
    /// In its own words.
    Wrong(String),
    /// It lets nobody more in for now.
    Full(String),
    /// Whatever the password is.
    No(String),
}

pub(crate) struct Line {
    stream: Stream,
    reading: Reading,
    /// Where the bytes of files go. What the server says about that does not count.
    place: String,
    proxy: Option<(Proxy, Option<Secret>)>,
    tls: Option<(Arc<ClientConfig>, ServerName<'static>)>,
    judge: Option<Arc<Judge>>,
    /// It is about to say something that belongs to nothing.
    is_spoiled: bool,
    /// The password has gone out at the last login.
    pub(crate) has_told: bool,
    can: Abilities,
    connect: Duration,
    answer: Duration,
    closing: watch::Receiver<bool>,
}

async fn patiently<T>(
    closing: &mut watch::Receiver<bool>,
    time: Duration,
    work: impl Future<Output = io::Result<T>>,
) -> Result<T, Trouble> {
    tokio::select! {
        biased;
        _ = closing.wait_for(|is_closing| *is_closing) => Err(Trouble::Closed),
        done = timeout(time, work) => match done {
            Ok(done) => Ok(done?),
            Err(_) => Err(Trouble::Late),
        },
    }
}

/// A network of its own needs its number, too: there is the same address behind every card.
fn place_of(peer: &SocketAddr) -> String {
    match peer {
        SocketAddr::V6(peer) if peer.scope_id() != 0 => {
            format!("{}%{}", peer.ip(), peer.scope_id())
        }
        peer => peer.ip().to_string(),
    }
}

/// While a large file is on its way nothing is said here, and a router might forget the way.
fn keep_awake(stream: &TcpStream) {
    let keep = TcpKeepalive::new().with_time(AWAKE).with_interval(AWAKE);
    // It works without as well, mostly.
    let _ = SockRef::from(stream).set_tcp_keepalive(&keep);
}

async fn reach(
    proxy: Option<&(Proxy, Option<Secret>)>,
    host: &str,
    port: u16,
    connect: Duration,
    closing: &mut watch::Receiver<bool>,
) -> Result<TcpStream, Trouble> {
    let Some((proxy, secret)) = proxy else {
        let stream = patiently(closing, connect, TcpStream::connect((host, port))).await?;
        stream.set_nodelay(true)?;
        return Ok(stream);
    };
    let reaching = async { Ok(route::reach(proxy, secret.as_ref(), host, port, connect).await) };
    let reached = patiently(closing, connect * 2, reaching).await?;
    reached.map_err(Trouble::Proxy)
}

async fn encrypt(
    config: &Arc<ClientConfig>,
    judge: Option<&Arc<Judge>>,
    name: &ServerName<'static>,
    stream: TcpStream,
    connect: Duration,
    closing: &mut watch::Receiver<bool>,
) -> Result<Stream, Trouble> {
    let connecting = TlsConnector::from(config.clone()).connect(name.clone(), stream);
    match patiently(closing, connect, connecting).await {
        Ok(stream) => Ok(Stream::Secret(Box::new(stream))),
        Err(Trouble::Io(error)) => {
            if let Some(seen) = judge.and_then(|judge| judge.shown()) {
                return Err(Trouble::Untrusted(Box::new(seen)));
            }
            let is_tls = error
                .get_ref()
                .is_some_and(|inner| inner.is::<rustls::Error>());
            Err(if is_tls {
                Trouble::Tls(format!("its encryption does not work: {error}"))
            } else {
                Trouble::Io(error)
            })
        }
        Err(trouble) => Err(trouble),
    }
}

impl Line {
    /// As far as nobody has to say who they are.
    pub(crate) async fn open(dial: &Dial) -> Result<Self, Trouble> {
        let mut closing = dial.closing.clone();
        let proxy = dial.proxy.as_ref();
        let stream = reach(proxy, &dial.host, dial.port, dial.connect, &mut closing).await?;
        let place = match stream.peer_addr() {
            Ok(peer) if proxy.is_none() => place_of(&peer),
            _ => dial.host.clone(),
        };
        keep_awake(&stream);
        // The number of a network card is no part of a name.
        let name = dial.host.split('%').next().unwrap_or_default().to_owned();
        let tls = match &dial.config {
            Some(config) => {
                let name = ServerName::try_from(name);
                let name = name.map_err(|error| Trouble::Tls(error.to_string()))?;
                Some((tls::of_its_own(config), name))
            }
            None => None,
        };
        let judge = dial.judge.clone();
        let stream = match (&tls, dial.secure) {
            (Some((config, name)), Secure::Implicit) => {
                let judge = judge.as_ref();
                encrypt(config, judge, name, stream, dial.connect, &mut closing).await?
            }
            _ => Stream::Open(stream),
        };
        let mut line = Self {
            stream,
            reading: Reading::default(),
            place,
            proxy: dial.proxy.clone(),
            tls,
            judge,
            is_spoiled: false,
            has_told: false,
            can: Abilities {
                facts: false,
                size: true,
                time: true,
                extended: true,
                all: true,
            },
            connect: dial.connect,
            answer: dial.connect,
            closing,
        };
        let mut hello = line.hear().await?;
        // It is busy, and says so before it begins.
        let since = Instant::now();
        while hello.code == 120 {
            if since.elapsed() > dial.connect * PATIENCE {
                return Err(Trouble::Late);
            }
            hello = line.hear().await?;
        }
        if hello.code != 220 {
            return Err(Trouble::Says(hello.text()));
        }
        if dial.secure == Secure::Explicit {
            line = line.begin_encryption().await?;
        }
        line.answer = dial.answer;
        Ok(line)
    }

    async fn begin_encryption(mut self) -> Result<Self, Trouble> {
        let said = self.ask(b"AUTH TLS", None).await?;
        if !matches!(said.code, 234 | 334) {
            return Err(Trouble::Open);
        }
        // Whatever is here already has come in the open, perhaps from somebody else.
        let (Stream::Open(stream), true) = (self.stream, self.reading.is_empty()) else {
            return Err(Trouble::Nonsense);
        };
        let Some((config, name)) = &self.tls else {
            return Err(Trouble::Open);
        };
        let judge = self.judge.as_ref();
        self.stream = encrypt(config, judge, name, stream, self.connect, &mut self.closing).await?;
        Ok(self)
    }

    pub(crate) async fn login(&mut self, user: &str, secret: &Secret) -> Result<Login, Trouble> {
        self.has_told = false;
        let mut said = self.ask(b"USER", Some(user.as_bytes())).await?;
        let is_asked = said.code == 331;
        if is_asked {
            let secret = Zeroizing::new(secret.text().as_bytes().to_vec());
            self.has_told = true;
            said = self.ask(b"PASS", Some(&secret)).await?;
        }
        let small = said.text().to_lowercase();
        let is_full = ["too many", "maximum", "limit"]
            .iter()
            .any(|word| small.contains(word));
        // Some say goodbye at once instead of the usual no.
        let is_no = ["incorrect", "password", "login failed", "authentication"]
            .iter()
            .any(|word| small.contains(word));
        Ok(match said.code {
            200..300 => Login::In,
            332 => Login::No("it also wants an account, which RMote cannot tell".to_owned()),
            _ if is_full => Login::Full(said.text()),
            // Before it has heard a password, none can be wrong.
            430 | 530 | 501 if is_asked => Login::Wrong(said.text()),
            _ if is_asked && is_no => Login::Wrong(said.text()),
            _ => Login::No(said.text()),
        })
    }

    /// After the login. The folder where it begins.
    pub(crate) async fn settle(&mut self) -> Result<RemotePath, Trouble> {
        if self.tls.is_some() && matches!(self.stream, Stream::Secret(_)) {
            self.ask(b"PBSZ", Some(b"0")).await?;
            let said = self.ask(b"PROT", Some(b"P")).await?;
            if !said.is_fine() {
                return Err(Trouble::Tls(format!(
                    "it would send files without encryption: {}",
                    said.text()
                )));
            }
        }
        let said = self.ask(b"FEAT", None).await?;
        if said.is_fine() {
            let has = |what: &[u8]| {
                said.lines.iter().any(|line| {
                    let word = line.trim_ascii().split(|byte| *byte == b' ').next();
                    word.is_some_and(|word| word.eq_ignore_ascii_case(what))
                })
            };
            self.can.facts = has(b"MLST") || has(b"MLSD");
            if has(b"UTF8") {
                self.ask(b"OPTS", Some(b"UTF8 ON")).await?;
            }
        }
        let said = self.ask(b"TYPE", Some(b"I")).await?;
        if !said.is_fine() {
            return Err(Trouble::Says(said.text()));
        }
        let said = self.ask(b"PWD", None).await?;
        let home = said.folder().filter(|home| home.starts_with(b"/"));
        Ok(RemotePath::new(home.unwrap_or_else(|| b"/".to_vec())))
    }

    async fn hear(&mut self) -> Result<Reply, Trouble> {
        self.hear_for(self.answer).await
    }

    async fn hear_for(&mut self, time: Duration) -> Result<Reply, Trouble> {
        let (stream, reading) = (&mut self.stream, &mut self.reading);
        let hearing = async {
            let mut piece = [0; 4096];
            loop {
                match reading.next() {
                    Ok(Some(reply)) => return Ok(Ok(reply)),
                    Ok(None) => {}
                    Err(nonsense) => return Ok(Err(nonsense)),
                }
                let size = stream.read(&mut piece).await?;
                if size == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                reading.push(&piece[..size]);
            }
        };
        let reply = patiently(&mut self.closing, time, hearing).await??;
        if reply.code == 421 {
            return Err(Trouble::Says(reply.text()));
        }
        Ok(reply)
    }

    async fn say(&mut self, verb: &[u8], what: Option<&[u8]>) -> Result<(), Trouble> {
        // It would be taken for the answer.
        if !self.reading.is_empty() {
            return Err(Trouble::Nonsense);
        }
        let mut words = Zeroizing::new(verb.to_vec());
        if let Some(what) = what {
            // It would be a second command.
            if what.iter().any(|byte| matches!(byte, b'\r' | b'\n' | 0)) {
                return Err(Trouble::Name);
            }
            words.push(b' ');
            words.extend_from_slice(what);
        }
        words.extend_from_slice(b"\r\n");
        let saying = self.stream.write(&words);
        patiently(&mut self.closing, self.answer, saying).await
    }

    async fn ask(&mut self, verb: &[u8], what: Option<&[u8]>) -> Result<Reply, Trouble> {
        self.say(verb, what).await?;
        self.hear().await
    }

    /// Whatever it says next is an answer to what it is asked next.
    pub(crate) fn is_clean(&self) -> bool {
        !self.is_spoiled && self.reading.is_empty()
    }

    /// Only whether it is there still.
    pub(crate) async fn is_alive(&mut self) -> Result<(), Trouble> {
        self.ask(b"NOOP", None).await.map(|_| ())
    }

    async fn data(&mut self) -> Result<TcpStream, FileError> {
        let mut port = None;
        if self.can.extended {
            let said = self.ask(b"EPSV", None).await?;
            if said.code == 229 {
                port = said.extended();
            } else {
                self.can.extended = false;
            }
        }
        if port.is_none() {
            let said = self.ask(b"PASV", None).await?;
            if said.code != 227 {
                return Err(refused(&said));
            }
            port = said.passive();
        }
        let port = port.ok_or(FileError::Lost)?;
        let proxy = self.proxy.as_ref();
        let reached = reach(proxy, &self.place, port, self.connect, &mut self.closing).await;
        reached.map_err(|trouble| match trouble {
            Trouble::Closed => FileError::Lost,
            _ => FileError::Io(format!(
                "The server does not let anybody in on port {port}, where it wanted to send files"
            )),
        })
    }

    /// `None` when there is nothing to move, and all is said.
    pub(crate) async fn begin(
        &mut self,
        verb: &[u8],
        what: Option<&[u8]>,
    ) -> Result<Option<Stream>, FileError> {
        let stream = self.data().await?;
        let said = self.ask(verb, what).await?;
        match said.code {
            100..200 => {}
            200..300 => return Ok(None),
            _ => return Err(refused(&said)),
        }
        let Some((config, name)) = &self.tls else {
            return Ok(Some(Stream::Open(stream)));
        };
        let judge = self.judge.as_ref();
        let closing = &mut self.closing;
        let done = encrypt(config, judge, name, stream, self.connect, closing).await;
        // It says itself how that went, some time.
        self.is_spoiled = done.is_err();
        done.map(Some).map_err(FileError::from)
    }

    /// The next piece. `0` is the end, and the server agrees.
    pub(crate) async fn read(
        &mut self,
        data: &mut Stream,
        piece: &mut [u8],
    ) -> Result<usize, FileError> {
        let reading = async {
            match data.read(piece).await {
                // Many servers simply hang up. Their answer tells whether that was all.
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
                read => read,
            }
        };
        match patiently(&mut self.closing, self.answer * 2, reading).await {
            Ok(0) => {
                let said = self.hear().await?;
                if said.is_fine() {
                    Ok(0)
                } else {
                    Err(refused(&said))
                }
            }
            Ok(size) => Ok(size),
            Err(Trouble::Io(_)) => Err(self.reason().await),
            // As if it were cut: whoever moves the file begins again.
            Err(_) => Err(FileError::Lost),
        }
    }

    pub(crate) async fn write(&mut self, data: &mut Stream, piece: &[u8]) -> Result<(), FileError> {
        match patiently(&mut self.closing, self.answer * 2, data.write(piece)).await {
            Err(Trouble::Io(_)) => Err(self.reason().await),
            written => written.map_err(|_| FileError::Lost),
        }
    }

    /// Everything is written. The server says whether it has everything.
    pub(crate) async fn finish(&mut self, mut data: Stream) -> Result<(), FileError> {
        let is_secret = matches!(data, Stream::Secret(_));
        let ending = patiently(&mut self.closing, self.answer * 2, data.shutdown()).await;
        if ending.is_ok() && is_secret {
            // What it has sent meanwhile is needed to go on with this session for the next file.
            let letting_go = async {
                let mut piece = [0; 1024];
                while data.read(&mut piece).await? > 0 {}
                Ok(())
            };
            let _ = patiently(&mut self.closing, LETTING_GO, letting_go).await;
        }
        drop(data);
        // A large file may have to reach the disk first.
        let said = self.hear_for(self.answer * 4).await;
        let said = said.map_err(|_| FileError::Lost)?;
        if said.is_fine() {
            Ok(())
        } else {
            Err(refused(&said))
        }
    }

    /// Why it has stopped in the middle.
    async fn reason(&mut self) -> FileError {
        match self.hear_for(LETTING_GO).await {
            Ok(said) if said.code >= 400 => refused(&said),
            _ => FileError::Lost,
        }
    }

    async fn all(&mut self, verb: &[u8], what: Option<&[u8]>) -> Result<Vec<u8>, FileError> {
        let mut text = Vec::new();
        let Some(mut data) = self.begin(verb, what).await? else {
            return Ok(text);
        };
        let mut piece = vec![0; 64 * 1024];
        loop {
            match self.read(&mut data, &mut piece).await? {
                0 => return Ok(text),
                size if text.len() + size > LIST => return Err(FileError::Lost),
                size => text.extend_from_slice(&piece[..size]),
            }
        }
    }

    /// In the order of the server.
    pub(crate) async fn list(
        &mut self,
        folder: &RemotePath,
        now: i64,
    ) -> Result<Vec<Entry>, FileError> {
        self.go(folder).await?;
        if self.can.facts {
            match self.all(b"MLSD", None).await {
                Err(FileError::Unsupported) => self.can.facts = false,
                text => return lines(&text?, list::entry),
            }
        }
        self.written(now).await
    }

    async fn go(&mut self, folder: &RemotePath) -> Result<(), FileError> {
        self.order(b"CWD", folder).await
    }

    /// Where it is after [`Line::go`]. Most tell the real place, not the one with links in it.
    async fn place(&mut self) -> Result<Option<Vec<u8>>, FileError> {
        let said = self.ask(b"PWD", None).await?;
        Ok(said.folder().filter(|place| place.starts_with(b"/")))
    }

    /// With links and rights, which `MLSD` may keep for itself.
    async fn written(&mut self, now: i64) -> Result<Vec<Entry>, FileError> {
        let read = |line: &[u8]| list::line(line, now);
        if self.can.all {
            match self.all(b"LIST", Some(b"-a")).await {
                Err(FileError::Refused(_) | FileError::Unsupported | FileError::NotFound) => {
                    self.can.all = false;
                }
                text => {
                    let entries = lines(&text?, read)?;
                    if !entries.is_empty() {
                        return Ok(entries);
                    }
                    // Nothing there, or it has looked for something called `-a`.
                }
            }
        }
        match self.all(b"LIST", None).await {
            // Some call an empty folder a failure.
            Err(FileError::Refused(why)) if why.to_lowercase().contains("no files") => {
                Ok(Vec::new())
            }
            text => {
                let entries = lines(&text?, read)?;
                self.can.all &= entries.is_empty();
                Ok(entries)
            }
        }
    }

    /// The links in this folder. `MLSD` may show them as what they lead to.
    pub(crate) async fn links(
        &mut self,
        folder: &RemotePath,
        now: i64,
    ) -> Result<Vec<Vec<u8>>, FileError> {
        if !self.can.facts {
            return Ok(Vec::new());
        }
        self.go(folder).await?;
        let entries = match self.written(now).await {
            Err(error @ (FileError::Lost | FileError::Io(_))) => return Err(error),
            // Whoever deletes something looks once more.
            entries => entries.unwrap_or_default(),
        };
        let links = entries
            .into_iter()
            .filter(|(_, about)| about.kind == Kind::Link);
        Ok(links.map(|(name, _)| name).collect())
    }

    /// `false` as well when nobody can tell.
    pub(crate) async fn is_real_folder(&mut self, path: &RemotePath) -> Result<bool, FileError> {
        let Some((name, above)) = path.name().zip(path.parent()) else {
            return Ok(true);
        };
        let mut places = [None, None];
        for (place, folder) in places.iter_mut().zip([path, &above]) {
            match self.go(folder).await {
                Ok(()) => *place = self.place().await?,
                Err(error @ (FileError::Lost | FileError::Io(_))) => return Err(error),
                Err(_) => {}
            }
        }
        let [Some(inside), Some(above)] = places else {
            return Ok(false);
        };
        let straight = RemotePath::new(above).join(name);
        Ok(inside.eq_ignore_ascii_case(straight.as_bytes()))
    }

    /// The answer of `MLST`, if there is one. A link is told as a link or as what it leads to.
    async fn told(&mut self, path: &RemotePath) -> Result<Option<About>, FileError> {
        if !self.can.facts {
            return Ok(None);
        }
        let said = self.ask(b"MLST", Some(path.as_bytes())).await?;
        if said.is_fine() {
            let facts = said.lines.iter().map(|line| line.trim_ascii_start());
            return Ok(facts.filter_map(list::facts).next().map(|(_, about)| about));
        }
        if said.is_unknown() {
            Ok(None)
        } else {
            Err(missing(&said))
        }
    }

    /// What is there, behind links.
    pub(crate) async fn about(&mut self, path: &RemotePath, now: i64) -> Result<About, FileError> {
        let folder = About {
            kind: Kind::Folder,
            ..About::default()
        };
        let Some((name, above)) = path.name().zip(path.parent()) else {
            return Ok(folder);
        };
        if let Some(about) = self.told(path).await?
            && about.kind != Kind::Link
        {
            return Ok(about);
        }
        let what = Some(path.as_bytes());
        if self.can.size {
            let said = self.ask(b"SIZE", what).await?;
            if said.code == 213 {
                let size = said.text().trim().parse();
                return Ok(About {
                    kind: Kind::File,
                    has_size: size.is_ok(),
                    size: size.unwrap_or(0),
                    modified: self.modified(path).await?,
                    ..About::default()
                });
            }
            if (400..500).contains(&said.code) {
                return Err(missing(&said));
            }
            self.can.size = !said.is_unknown();
        }
        let said = self.ask(b"CWD", what).await?;
        if said.is_fine() {
            return Ok(folder);
        }
        if self.can.size || (400..500).contains(&said.code) {
            return Err(missing(&said));
        }
        let inside = self.list(&above, now).await?;
        let found = inside.into_iter().find(|(one, _)| one == name);
        found.map(|(_, about)| about).ok_or(FileError::NotFound)
    }

    /// The thing itself, if it is a link and the server tells that.
    pub(crate) async fn about_itself(
        &mut self,
        path: &RemotePath,
        now: i64,
    ) -> Result<About, FileError> {
        let told = self.told(path).await?;
        if let Some(about) = told {
            return Ok(about);
        }
        let Some((name, above)) = path.name().zip(path.parent()) else {
            return self.about(path, now).await;
        };
        let inside = self.list(&above, now).await?;
        let found = inside.into_iter().find(|(one, _)| one == name);
        found.map(|(_, about)| about).ok_or(FileError::NotFound)
    }

    /// A link that leads nowhere has its name, too.
    pub(crate) async fn is_there(
        &mut self,
        path: &RemotePath,
        now: i64,
    ) -> Result<bool, FileError> {
        match self.told(path).await {
            Ok(Some(_)) => return Ok(true),
            Ok(None) => {}
            Err(FileError::NotFound) => return Ok(false),
            Err(error) => return Err(error),
        }
        match self.about(path, now).await {
            Ok(_) => Ok(true),
            Err(FileError::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// As it stands in the list of its folder, and where that folder really is.
    pub(crate) async fn line_of(
        &mut self,
        path: &RemotePath,
        now: i64,
    ) -> Result<Option<(RemotePath, About)>, FileError> {
        let Some((name, above)) = path.name().zip(path.parent()) else {
            return Ok(None);
        };
        self.go(&above).await?;
        let place = self.place().await?.map_or(above, RemotePath::new);
        let entries = match self.written(now).await {
            Err(error @ (FileError::Lost | FileError::Io(_))) => return Err(error),
            entries => entries.unwrap_or_default(),
        };
        let found = entries.into_iter().find(|(one, _)| one == name);
        let mut about = found.map(|(_, about)| about);
        if about.as_ref().is_none_or(|about| about.kind != Kind::Link)
            && let Some(told) = self.told(path).await?
            && (told.kind == Kind::Link || about.is_none())
        {
            about = Some(told);
        }
        Ok(about.map(|about| (place, about)))
    }

    async fn modified(&mut self, path: &RemotePath) -> Result<Option<u32>, FileError> {
        if !self.can.time {
            return Ok(None);
        }
        let said = self.ask(b"MDTM", Some(path.as_bytes())).await?;
        self.can.time = !said.is_unknown();
        Ok(list::stamp(said.text().trim().as_bytes()).filter(|_| said.code == 213))
    }

    /// Something that is done or not.
    pub(crate) async fn order(&mut self, verb: &[u8], what: &RemotePath) -> Result<(), FileError> {
        let said = self.ask(verb, Some(what.as_bytes())).await?;
        if said.is_fine() {
            Ok(())
        } else {
            Err(refused(&said))
        }
    }

    pub(crate) async fn rename(
        &mut self,
        from: &RemotePath,
        to: &RemotePath,
    ) -> Result<(), FileError> {
        let said = self.ask(b"RNFR", Some(from.as_bytes())).await?;
        if said.code != 350 {
            return Err(refused(&said));
        }
        self.order(b"RNTO", to).await
    }

    pub(crate) async fn set_mode(&mut self, path: &RemotePath, mode: u32) -> Result<(), FileError> {
        let what = [format!("CHMOD {mode:o} ").as_bytes(), path.as_bytes()].concat();
        let said = self.ask(b"SITE", Some(&what)).await?;
        if said.is_unknown() {
            let why = "it does not let anybody change rights over FTP";
            return Err(FileError::Refused(why.to_owned()));
        }
        if said.is_fine() {
            Ok(())
        } else {
            Err(refused(&said))
        }
    }
}

fn lines(text: &[u8], read: impl Fn(&[u8]) -> Option<Entry>) -> Result<Vec<Entry>, FileError> {
    let mut strange = Vec::new();
    let mut entries = Vec::new();
    for line in text.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let entry = read(line);
        let is_usual = line.is_empty() || line.starts_with(b"total ");
        if entry.is_none() && !is_usual && !is_dots(line) {
            strange.push(line);
        }
        entries.extend(entry);
    }
    // Better no list than one where everything is missing.
    if !strange.is_empty() && entries.is_empty() {
        let why = "it lists files in a way that RMote does not understand";
        return Err(FileError::Refused(why.to_owned()));
    }
    // Something is there, so nobody shall think that these are all. It cannot be moved.
    entries.extend(strange.into_iter().map(|line| {
        let name = line.trim_ascii().iter().map(|byte| match byte {
            b'/' | b'\\' | ..b' ' => b'?',
            byte => *byte,
        });
        let about = About {
            kind: Kind::Other,
            ..About::default()
        };
        (name.collect(), about)
    }));
    Ok(entries)
}

fn is_dots(line: &[u8]) -> bool {
    line.ends_with(b" .") || line.ends_with(b" ..")
}

/// There is one number for everything that fails, so the words have to tell.
fn refused(said: &Reply) -> FileError {
    if said.is_unknown() {
        return FileError::Unsupported;
    }
    let text = said.text();
    let small = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| small.contains(word));
    if has(&[
        "no such",
        "not found",
        "not exist",
        "cannot find",
        "can't find",
    ]) {
        FileError::NotFound
    } else if has(&["exists", "already"]) {
        FileError::Exists
    } else if has(&[
        "denied",
        "permission",
        "not permitted",
        "not allowed",
        "privilege",
    ]) {
        FileError::Denied
    } else {
        FileError::Refused(text)
    }
}

/// Whoever is asked about something and says no for good knows nothing of it.
fn missing(said: &Reply) -> FileError {
    match refused(said) {
        FileError::Denied => FileError::Denied,
        FileError::Refused(_) | FileError::Exists if said.code == 550 => FileError::NotFound,
        error => error,
    }
}
