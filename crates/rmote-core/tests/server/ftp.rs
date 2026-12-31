//! A server of FTP over the same files, as strict or as odd as a test wants it.

use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::Duration,
};

use russh_sftp::protocol::StatusCode;
use rustls::{
    HandshakeKind, ServerConfig, ServerConnection, StreamOwned,
    crypto::ring,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    server::ServerSessionMemoryCache,
};

use super::sftp::{Tree, What};

/// What everything is dated, in the ways of FTP.
const STAMP: &str = "20231114221320";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Safety {
    None,
    Explicit,
    Implicit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speech {
    /// `MLSD`, as newer ones do.
    Facts,
    /// `LIST` like `ls`.
    Unix,
    /// `LIST` like `dir`, and no option for it.
    Dos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Certificate {
    One,
    Two,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The connection of the file breaks, and the server says so.
    Told,
    /// The server believes that all is well.
    Untold,
    /// Everything breaks.
    All,
    /// Nothing more comes, and nobody says why.
    Silent,
}

#[derive(Clone)]
pub struct Rules {
    pub tree: Tree,
    pub safety: Safety,
    pub speech: Speech,
    pub certificate: Certificate,
    /// Another one for the files.
    pub other_for_files: bool,
    /// Files have to go on with the session of the commands, as `vsftpd` wants it.
    pub wants_same_session: bool,
    /// More connections are sent away.
    pub most: usize,
    /// It is said instead of an answer to any password.
    pub full: Option<&'static str>,
    /// Whoever tells one is cut off without a word.
    pub hangs_up_on_passwords: bool,
    pub knows_epsv: bool,
    /// What `PASV` tells instead of the own address.
    pub place: &'static str,
    /// Files break off after so many bytes.
    pub ends: Option<(usize, End)>,
    /// Links are shown as what they lead to.
    pub hides_links: bool,
    /// So many seconds are none: whoever thinks before the password is sent away.
    pub hurries: Option<Duration>,
    /// Said together with the yes to encryption.
    pub slips_in: &'static str,
    /// Instead of the first words.
    pub hello: &'static str,
    /// Between two pieces of a file.
    pub pause: Duration,
    pub password: &'static str,
    /// Said to a name, before any password.
    pub not_you: Option<&'static str>,
    /// This cannot be deleted.
    pub guards: &'static str,
    /// `MLST` tells of a link itself.
    pub tells_links: bool,
    pub knows_sizes: bool,
    /// Everything that is asked about a file fails for now.
    pub is_moody: bool,
    /// `LIST -a` looks for a file with that name, and finds none.
    pub knows_no_dash: bool,
    /// A line in every list that means nothing.
    pub murmurs: &'static str,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            tree: Tree::default(),
            safety: Safety::Explicit,
            speech: Speech::Facts,
            certificate: Certificate::One,
            other_for_files: false,
            wants_same_session: true,
            most: 10,
            full: None,
            hangs_up_on_passwords: false,
            knows_epsv: true,
            place: "127,0,0,1",
            ends: None,
            hides_links: false,
            hurries: None,
            slips_in: "",
            hello: "220 Welcome",
            pause: Duration::ZERO,
            password: "right",
            not_you: None,
            guards: "",
            tells_links: false,
            knows_sizes: true,
            is_moody: false,
            knows_no_dash: false,
            murmurs: "",
        }
    }
}

struct State {
    rules: Rules,
    said: Vec<String>,
    lines: Vec<(usize, TcpStream)>,
    most: usize,
    is_down: bool,
}

pub struct FtpServer {
    pub port: u16,
    state: Arc<Mutex<State>>,
}

impl FtpServer {
    pub fn start(rules: Rules) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State {
            rules,
            said: Vec::new(),
            lines: Vec::new(),
            most: 0,
            is_down: false,
        }));
        let shared = state.clone();
        thread::spawn(move || {
            for (id, stream) in listener.incoming().enumerate() {
                let (state, stream) = (shared.clone(), stream.unwrap());
                thread::spawn(move || {
                    let _ = serve(id, stream, &state);
                    state.lock().unwrap().lines.retain(|(one, _)| *one != id);
                });
            }
        });
        Self { port, state }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn change(&self, change: impl FnOnce(&mut Rules)) {
        change(&mut self.lock().rules);
    }

    /// Every command, passwords as well.
    pub fn said(&self) -> Vec<String> {
        self.lock().said.clone()
    }

    pub fn has_heard(&self, start: &str) -> usize {
        let said = self.said();
        said.iter().filter(|said| said.starts_with(start)).count()
    }

    /// The most connections that were there at once.
    pub fn most(&self) -> usize {
        self.lock().most
    }

    pub fn now(&self) -> usize {
        self.lock().lines.len()
    }

    /// Nobody gets in any more.
    pub fn go_down(&self, is_down: bool) {
        self.lock().is_down = is_down;
        if is_down {
            self.cut();
        }
    }

    pub fn cut(&self) {
        for (_, line) in self.lock().lines.drain(..) {
            let _ = line.shutdown(Shutdown::Both);
        }
    }
}

enum Wire {
    Open(TcpStream),
    Secret(Box<StreamOwned<ServerConnection, TcpStream>>),
}

impl Read for Wire {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Open(stream) => stream.read(bytes),
            Self::Secret(stream) => stream.read(bytes),
        }
    }
}

impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Open(stream) => stream.write(bytes),
            Self::Secret(stream) => stream.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Open(stream) => stream.flush(),
            Self::Secret(stream) => stream.flush(),
        }
    }
}

impl Wire {
    fn socket(&self) -> &TcpStream {
        match self {
            Self::Open(stream) => stream,
            Self::Secret(stream) => &stream.sock,
        }
    }

    fn end(mut self) {
        if let Self::Secret(stream) = &mut self {
            stream.conn.send_close_notify();
            let _ = stream.flush();
        }
        let _ = self.socket().shutdown(Shutdown::Write);
    }
}

fn config(certificate: Certificate) -> Arc<ServerConfig> {
    let (certificate, key): (&[u8], &[u8]) = match certificate {
        Certificate::One => (
            include_bytes!("tls/one.crt.der"),
            include_bytes!("tls/one.key.der"),
        ),
        Certificate::Two => (
            include_bytes!("tls/two.crt.der"),
            include_bytes!("tls/two.key.der"),
        ),
    };
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key));
    #[allow(deprecated, reason = "the same as in the program")]
    let provider = Arc::new(ring::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(certificate)], key)
        .unwrap();
    // Every connection has its own, so nobody comes with the session of another.
    config.session_storage = ServerSessionMemoryCache::new(32);
    Arc::new(config)
}

fn encrypt(config: &Arc<ServerConfig>, mut stream: TcpStream) -> io::Result<(Wire, bool)> {
    let mut connection = ServerConnection::new(config.clone()).unwrap();
    while connection.is_handshaking() {
        connection.complete_io(&mut stream)?;
    }
    let is_resumed = connection.handshake_kind() == Some(HandshakeKind::Resumed);
    let stream = StreamOwned::new(connection, stream);
    Ok((Wire::Secret(Box::new(stream)), is_resumed))
}

fn command(wire: &mut Wire) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    let mut byte = [0];
    loop {
        if wire.read(&mut byte)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        match byte[0] {
            b'\n' => return Ok(line),
            b'\r' => {}
            byte => line.push(byte),
        }
    }
}

struct Talk<'a> {
    wire: Wire,
    state: &'a Mutex<State>,
    config: Arc<ServerConfig>,
    other: Arc<ServerConfig>,
    at: Vec<u8>,
    data: Option<TcpListener>,
    is_private: bool,
    is_in: bool,
    from: Vec<u8>,
}

fn serve(id: usize, stream: TcpStream, state: &Mutex<State>) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let (rules, is_full) = {
        let mut state = state.lock().unwrap();
        if state.is_down {
            return Ok(());
        }
        let is_full = state.lines.len() >= state.rules.most;
        state.lines.push((id, stream.try_clone()?));
        if !is_full {
            state.most = state.most.max(state.lines.len());
        }
        (state.rules.clone(), is_full)
    };
    let config = config(rules.certificate);
    let wire = if rules.safety == Safety::Implicit {
        encrypt(&config, stream)?.0
    } else {
        Wire::Open(stream)
    };
    let mut talk = Talk {
        wire,
        state,
        config,
        other: self::config(Certificate::Two),
        at: b"/home/me".to_vec(),
        data: None,
        is_private: false,
        is_in: false,
        from: Vec::new(),
    };
    if is_full {
        return talk.say("421 There are too many connections from your address");
    }
    talk.say(rules.hello)?;
    loop {
        let line = command(&mut talk.wire)?;
        let said = String::from_utf8_lossy(&line).into_owned();
        state.lock().unwrap().said.push(said);
        let space = line.iter().position(|byte| *byte == b' ');
        let (verb, what) = match space {
            Some(space) => (&line[..space], &line[space + 1..]),
            None => (&line[..], &b""[..]),
        };
        let rules = state.lock().unwrap().rules.clone();
        if !talk.hear(verb, what, &rules)? {
            return Ok(());
        }
    }
}

impl Talk<'_> {
    fn say(&mut self, text: &str) -> io::Result<()> {
        self.wire.write_all(format!("{text}\r\n").as_bytes())?;
        self.wire.flush()
    }

    fn path(&self, what: &[u8]) -> Vec<u8> {
        if what.starts_with(b"/") {
            what.to_vec()
        } else {
            [&self.at, &b"/"[..], what].concat()
        }
    }

    /// `false` ends the connection.
    fn hear(&mut self, verb: &[u8], what: &[u8], rules: &Rules) -> io::Result<bool> {
        let tree = rules.tree.clone();
        let is_first = matches!(verb, b"AUTH" | b"USER" | b"PASS" | b"FEAT" | b"QUIT");
        if !is_first && !self.is_in {
            self.say("530 Please login with USER and PASS.")?;
            return Ok(true);
        }
        match verb {
            b"AUTH" if rules.safety == Safety::Explicit => {
                self.say(&format!("234 Proceed.{}", rules.slips_in))?;
                let Wire::Open(stream) = &self.wire else {
                    return Ok(false);
                };
                self.wire = encrypt(&self.config, stream.try_clone()?)?.0;
            }
            b"USER" if rules.not_you.is_some() => self.say(rules.not_you.unwrap())?,
            b"MLST" | b"SIZE" | b"CWD" if rules.is_moody => {
                self.say("450 Busy, try again later.")?;
            }
            b"SIZE" if !rules.knows_sizes => self.say("500 Unknown command.")?,
            b"DELE" if what == rules.guards.as_bytes() => {
                self.say("550 Permission denied.")?;
            }
            b"USER" => {
                if let Some(time) = rules.hurries {
                    self.wire.socket().set_read_timeout(Some(time))?;
                }
                self.from = what.to_vec();
                self.say("331 Please specify the password.")?;
            }
            b"PASS" if rules.hangs_up_on_passwords => return Ok(false),
            b"PASS" => {
                if let Some(full) = rules.full {
                    self.say(full)?;
                    return Ok(true);
                }
                let is_guest = self.from == b"anonymous" && what.contains(&b'@');
                self.is_in = is_guest
                    || (matches!(&*self.from, b"me" | b"ftp") && what == rules.password.as_bytes());
                self.say(if self.is_in {
                    "230-Hello\r\n 530 is no answer here\r\n230 Login successful."
                } else {
                    "530 Login incorrect."
                })?;
            }
            b"PBSZ" if rules.safety != Safety::None => self.say("200 PBSZ=0")?,
            b"PROT" if rules.safety != Safety::None => {
                self.is_private = what == b"P";
                self.say("200 Protection set")?;
            }
            b"FEAT" => self.say(match rules.speech {
                Speech::Facts => "211-Features:\r\n MLST type*;size*;modify*;\r\n UTF8\r\n211 End",
                _ => "211-Features:\r\n UTF8\r\n SIZE\r\n211 End",
            })?,
            b"OPTS" | b"TYPE" | b"NOOP" => self.say("200 OK")?,
            b"PWD" => {
                let at = String::from_utf8_lossy(&self.at).replace('"', "\"\"");
                self.say(&format!("257 \"{at}\" is the current directory"))?;
            }
            b"CWD" => {
                let path = self.path(what);
                let real = tree.lock().real(&path, true).unwrap_or(path);
                let is_folder = matches!(
                    tree.lock().node(&real).map(|node| node.what.clone()),
                    Ok(What::Folder)
                );
                if is_folder {
                    self.at = real;
                    self.say("250 Directory successfully changed.")?;
                } else {
                    self.say("550 Failed to change directory.")?;
                }
            }
            b"EPSV" if rules.knows_epsv => {
                let port = self.listen()?;
                self.say(&format!("229 Entering Extended Passive Mode (|||{port}|)"))?;
            }
            b"PASV" => {
                let (port, place) = (self.listen()?, rules.place);
                let (high, low) = (port / 256, port % 256);
                self.say(&format!(
                    "227 Entering Passive Mode ({place},{high},{low})."
                ))?;
            }
            b"MLST" if rules.speech == Speech::Facts => {
                let path = self.path(what);
                match facts(&tree, &path, !rules.tells_links) {
                    Some(mut facts) => {
                        if !rules.knows_sizes {
                            facts = facts.replace("size=", "x.size=");
                        }
                        let name = String::from_utf8_lossy(what).into_owned();
                        self.say(&format!("250-Listing\r\n {facts} {name}\r\n250 End"))?;
                    }
                    None => self.say("550 No such file or directory")?,
                }
            }
            b"MLSD" if rules.speech == Speech::Facts => {
                let mut text = "type=cdir;modify=20231114221320; .\r\n"
                    .to_owned()
                    .into_bytes();
                for name in names(&tree, &self.at) {
                    let path = [&self.at, &b"/"[..], &name].concat();
                    let facts = facts(&tree, &path, rules.hides_links)
                        .or_else(|| facts(&tree, &path, false))
                        .unwrap();
                    text.extend_from_slice(facts.as_bytes());
                    text.push(b' ');
                    text.extend_from_slice(&name);
                    text.extend_from_slice(b"\r\n");
                }
                return self.send(
                    &text,
                    &Rules {
                        ends: None,
                        ..rules.clone()
                    },
                );
            }
            b"LIST" if rules.speech == Speech::Dos && !what.is_empty() => {
                self.say("550 The system cannot find the file specified.")?;
            }
            b"LIST" => {
                let mut text = b"total 0\r\n".to_vec();
                if rules.speech == Speech::Dos {
                    text.clear();
                }
                if !(rules.knows_no_dash && what == b"-a") {
                    for name in names(&tree, &self.at) {
                        text.extend(listed(&tree, &self.at, &name, rules.speech));
                    }
                    text.extend_from_slice(rules.murmurs.as_bytes());
                }
                return self.send(
                    &text,
                    &Rules {
                        ends: None,
                        ..rules.clone()
                    },
                );
            }
            b"SIZE" => match content(&tree, &self.path(what)) {
                Some(bytes) => self.say(&format!("213 {}", bytes.len()))?,
                None => self.say("550 Could not get file size.")?,
            },
            b"MDTM" => self.say(&format!("213 {STAMP}"))?,
            b"RETR" => match content(&tree, &self.path(what)) {
                Some(bytes) => return self.send(&bytes, rules),
                None => self.say("550 Failed to open file.")?,
            },
            b"STOR" => return self.receive(&self.path(what), rules),
            b"DELE" => self.change(what, &tree, |inner, path| {
                let is_folder = matches!(inner.node(&path)?.what, What::Folder);
                if is_folder {
                    return Err(StatusCode::Failure);
                }
                inner.nodes.remove(&path);
                Ok(())
            })?,
            b"RMD" => self.change(what, &tree, |inner, path| {
                let is_folder = matches!(inner.node(&path)?.what, What::Folder);
                if !is_folder || !inner.children(&path).is_empty() {
                    return Err(StatusCode::Failure);
                }
                inner.nodes.remove(&path);
                Ok(())
            })?,
            b"MKD" => self.change(what, &tree, |inner, path| {
                if inner.nodes.contains_key(&path) {
                    return Err(StatusCode::Failure);
                }
                inner.put(&path, What::Folder, 0o755);
                Ok(())
            })?,
            b"RNFR" => {
                self.from = self.path(what);
                self.say("350 Ready for RNTO.")?;
            }
            b"RNTO" => {
                let from = self.from.clone();
                // As on Unix: what is there is gone.
                self.change(what, &tree, |inner, path| inner.rename(&from, &path, true))?;
            }
            b"SITE" if what.starts_with(b"CHMOD ") => {
                let mut parts = what[6..].splitn(2, |byte| *byte == b' ');
                let mode = String::from_utf8_lossy(parts.next().unwrap()).into_owned();
                let mode = u32::from_str_radix(&mode, 8).unwrap();
                self.change(parts.next().unwrap(), &tree, |inner, path| {
                    let node = inner.nodes.get_mut(&path);
                    node.ok_or(StatusCode::NoSuchFile)?.mode = mode;
                    Ok(())
                })?;
            }
            b"QUIT" => {
                self.say("221 Goodbye.")?;
                return Ok(false);
            }
            _ => self.say("500 Unknown command.")?,
        }
        Ok(true)
    }

    fn change(
        &mut self,
        what: &[u8],
        tree: &Tree,
        change: impl FnOnce(&mut super::sftp::Inner, Vec<u8>) -> Result<(), StatusCode>,
    ) -> io::Result<()> {
        let path = self.path(what);
        let done = {
            let mut inner = tree.lock();
            let real = inner.real(&path, false);
            real.and_then(|path| {
                inner.may_change(&path)?;
                change(&mut inner, path)
            })
        };
        self.say(match done {
            Ok(()) => "250 Done.",
            Err(StatusCode::PermissionDenied) => "550 Permission denied.",
            Err(_) => "550 Operation failed.",
        })
    }

    fn listen(&mut self) -> io::Result<u16> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        self.data = Some(listener);
        Ok(port)
    }

    /// `None` when it has said already what is wrong.
    fn open(&mut self, rules: &Rules) -> io::Result<Option<Wire>> {
        let Some(listener) = self.data.take() else {
            self.say("425 Use PASV first.")?;
            return Ok(None);
        };
        if rules.safety != Safety::None && !self.is_private {
            self.say("522 Files need encryption.")?;
            return Ok(None);
        }
        self.say("150 Here it comes.")?;
        let (stream, _) = listener.accept()?;
        if rules.safety == Safety::None {
            return Ok(Some(Wire::Open(stream)));
        }
        let config = if rules.other_for_files {
            &self.other
        } else {
            &self.config
        };
        let Ok((wire, is_resumed)) = encrypt(config, stream) else {
            self.say("426 No encryption.")?;
            return Ok(None);
        };
        if rules.wants_same_session && !rules.other_for_files && !is_resumed {
            wire.end();
            self.say("522 SSL connection failed; session reuse required")?;
            return Ok(None);
        }
        Ok(Some(wire))
    }

    fn send(&mut self, bytes: &[u8], rules: &Rules) -> io::Result<bool> {
        let Some(mut data) = self.open(rules)? else {
            return Ok(true);
        };
        let end = rules
            .ends
            .map_or(bytes.len(), |(end, _)| end.min(bytes.len()));
        for piece in bytes[..end].chunks(64 * 1024) {
            thread::sleep(rules.pause);
            if data.write_all(piece).is_err() {
                self.say("426 Connection closed; transfer aborted.")?;
                return Ok(true);
            }
        }
        self.ended(data, rules, end < bytes.len())
    }

    fn receive(&mut self, path: &[u8], rules: &Rules) -> io::Result<bool> {
        let inner = rules.tree.lock();
        let real = inner.real(path, true);
        let may = real.and_then(|path| inner.may_change(&path).map(|()| path));
        drop(inner);
        let Ok(path) = may else {
            self.say("553 Could not create file.")?;
            return Ok(true);
        };
        let Some(mut data) = self.open(rules)? else {
            return Ok(true);
        };
        let mut bytes = Vec::new();
        let mut piece = vec![0; 64 * 1024];
        let end = rules.ends.map_or(usize::MAX, |(end, _)| end);
        let mut is_whole = false;
        while bytes.len() < end {
            thread::sleep(rules.pause);
            match data.read(&mut piece) {
                Ok(0) => {
                    is_whole = true;
                    break;
                }
                Ok(size) => bytes.extend_from_slice(&piece[..size]),
                Err(_) => break,
            }
            let mut inner = rules.tree.lock();
            inner.written += bytes.len();
            let content = Arc::new(Mutex::new(bytes.clone()));
            inner.put(&path, What::File(content), 0o644);
        }
        if bytes.is_empty() {
            let content = Arc::default();
            rules.tree.lock().put(&path, What::File(content), 0o644);
        }
        if !is_whole && rules.ends.is_none() {
            self.say("426 Failure reading network stream.")?;
            return Ok(true);
        }
        self.ended(data, rules, !is_whole)
    }

    fn ended(&mut self, data: Wire, rules: &Rules, is_early: bool) -> io::Result<bool> {
        let how = rules.ends.map(|(_, how)| how).filter(|_| is_early);
        match how {
            Some(End::All) => Ok(false),
            Some(End::Silent) => {
                while self.state.lock().unwrap().rules.ends.is_some() {
                    thread::sleep(Duration::from_millis(5));
                }
                // Long after everybody has given up.
                thread::sleep(Duration::from_secs(20));
                Ok(false)
            }
            Some(End::Told) => {
                data.end();
                self.say("426 Connection closed; transfer aborted.")?;
                Ok(true)
            }
            Some(End::Untold) | None => {
                data.end();
                self.say("226 Transfer complete.")?;
                Ok(true)
            }
        }
    }
}

fn names(tree: &Tree, folder: &[u8]) -> Vec<Vec<u8>> {
    let inner = tree.lock();
    let inside = inner.children(folder);
    inside.into_iter().map(|(name, _)| name).collect()
}

fn content(tree: &Tree, path: &[u8]) -> Option<Vec<u8>> {
    let inner = tree.lock();
    let real = inner.real(path, true).ok()?;
    let node = inner.node(&real).ok()?;
    match &node.what {
        What::File(content) if node.mode & 0o400 != 0 => Some(content.lock().unwrap().clone()),
        _ => None,
    }
}

fn facts(tree: &Tree, path: &[u8], follow: bool) -> Option<String> {
    let inner = tree.lock();
    let real = inner.real(path, follow).ok()?;
    let node = inner.node(&real).ok()?;
    let mode = node.mode;
    Some(match &node.what {
        What::Folder => format!("type=dir;modify={STAMP};UNIX.mode=0{mode:o};"),
        What::File(content) => {
            let size = content.lock().unwrap().len();
            format!("type=file;size={size};modify={STAMP};UNIX.mode=0{mode:o};")
        }
        What::Link(_) => format!("type=OS.unix=symlink;modify={STAMP};"),
    })
}

fn listed(tree: &Tree, folder: &[u8], name: &[u8], speech: Speech) -> Vec<u8> {
    let inner = tree.lock();
    let node = &inner.nodes[&[folder, b"/", name].concat()];
    let size = match &node.what {
        What::File(content) => content.lock().unwrap().len(),
        _ => 4096,
    };
    let mut line = match (speech, &node.what) {
        (Speech::Dos, What::Folder) => b"11-14-23  10:13PM       <DIR>          ".to_vec(),
        (Speech::Dos, _) => format!("11-14-23  10:13PM {size:>20} ").into_bytes(),
        (_, what) => {
            let kind = match what {
                What::Folder => 'd',
                What::File(_) => '-',
                What::Link(_) => 'l',
            };
            let letters = |mode: u32| {
                let has = |bit, letter| if mode & bit > 0 { letter } else { '-' };
                String::from_iter([has(4, 'r'), has(2, 'w'), has(1, 'x')])
            };
            let mode = [node.mode >> 6, node.mode >> 3, node.mode].map(letters);
            let mode = mode.concat();
            format!("{kind}{mode}    1 me       users    {size:>8} Nov 14  2023 ").into_bytes()
        }
    };
    line.extend_from_slice(name);
    if let What::Link(to) = &node.what
        && speech != Speech::Dos
    {
        line.extend_from_slice(b" -> ");
        line.extend_from_slice(to);
    }
    line.extend_from_slice(b"\r\n");
    line
}
