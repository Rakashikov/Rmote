//! A server of SSH inside the test: it lets in whom it is told to, and can fail on demand.
#![allow(
    dead_code,
    clippy::unwrap_used,
    reason = "every test uses a part of it, and a failed setup must fail the test"
)]

pub mod ftp;
pub mod sftp;
mod sudo;
pub mod tmux;

use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use russh::{
    Channel, ChannelId, ChannelMsg, MethodKind, MethodSet, Pty,
    keys::{Algorithm, HashAlg, PrivateKey, PublicKey},
    server::{
        self, Auth, ChannelOpenHandle, Msg, PublicKeyOffer, Response, Session, VerifiedPublicKey,
    },
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
};

#[derive(Clone)]
pub struct Rules {
    pub password: Option<String>,
    pub keys: Vec<PublicKey>,
    /// Question, whether the answer is shown, and the right answer.
    pub prompts: Vec<(&'static str, bool, &'static str)>,
    /// A key alone is not enough.
    pub needs_both: bool,
    pub tries: usize,
    /// Never says whether a key is right.
    pub holds_keys: bool,
    /// Never says whether there is a shell.
    pub holds_shells: bool,
    /// Without a word.
    pub hangs_up_on_passwords: bool,
    /// After a wrong answer the same question comes again at once.
    pub asks_on: bool,
    /// Without them there is no SFTP.
    pub files: Option<sftp::Tree>,
    /// What the script about the state of the server says.
    pub health: Option<&'static str>,
    /// How it works: what the unseen script says to the question of this number, and to this line.
    pub pulse: Option<Pulses>,
    /// What the other scripts say. The first one with these words in it.
    /// `hangs` never ends by itself.
    pub scripts: Vec<(&'static str, &'static str)>,
    /// So many channels at once, and no more.
    pub most_sessions: usize,
    /// So long it takes to open a port.
    pub opens_after: Duration,
    /// What it says when RMote asks for its shell. Then it can mark its commands as well.
    pub shell: Option<&'static str>,
    /// What the unseen shell answers, a letter for the kind before each. Without it there is no bash.
    pub completes: Option<Completes>,
    /// How long it needs before the first question.
    pub helper_thinks: Duration,
    /// Before anybody types.
    pub prompt: &'static str,
    /// How long every letter needs until it is seen.
    pub echoes_after: Duration,
    /// How long the shell takes for the hidden line.
    pub thinks: Duration,
    /// Takes the hidden line for any other.
    pub ignores_hooks: bool,
    /// Never says whether there are files.
    pub holds_files: bool,
    /// Where it lets others go on to.
    pub leads_on: bool,
    /// Allows tunnels.
    pub tunnels: bool,
    /// Speaks to nobody who does not press his words together.
    pub only_compressed: bool,
    /// Who may become root, and how.
    pub sudo: Option<Sudo>,
    /// Words in a script of root, and what it says then.
    pub root_scripts: Vec<(&'static str, &'static str)>,
    /// Says this instead of being a tmux.
    pub no_tmux: Option<&'static str>,
}

/// How the invented `sudo` behaves. It asks nobody without a password.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sudo {
    pub password: Option<&'static str>,
    /// Refuses everything but `su`.
    pub only_su: bool,
    /// Says this and ends, whatever it is asked.
    pub says: Option<&'static str>,
    /// There is no program for files.
    pub no_files: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            password: Some("right".to_owned()),
            keys: Vec::new(),
            prompts: Vec::new(),
            needs_both: false,
            tries: 6,
            holds_keys: false,
            holds_shells: false,
            hangs_up_on_passwords: false,
            asks_on: false,
            files: None,
            sudo: None,
            root_scripts: Vec::new(),
            health: None,
            pulse: None,
            scripts: Vec::new(),
            most_sessions: usize::MAX,
            opens_after: Duration::ZERO,
            shell: None,
            completes: None,
            helper_thinks: Duration::ZERO,
            prompt: "$ ",
            echoes_after: Duration::ZERO,
            thinks: Duration::ZERO,
            ignores_hooks: false,
            holds_files: false,
            leads_on: true,
            tunnels: true,
            only_compressed: false,
            no_tmux: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Line {
    Flows,
    Silent,
    Cut,
}

/// Without an answer it hangs.
pub type Pulses = fn(usize, &str) -> Option<String>;

/// The words, and which of them is being typed.
pub type Completes = fn(&[String], usize) -> Vec<String>;

struct Shared {
    key: Mutex<PrivateKey>,
    rules: Mutex<Rules>,
    offers: Mutex<Vec<String>>,
    sign_ins: AtomicUsize,
    connections: AtomicUsize,
    is_away: AtomicBool,
    /// Bytes that a shell has got rid of.
    sent: AtomicUsize,
    /// What was started instead of a shell.
    commands: Mutex<Vec<String>>,
    /// How often RMote has asked for the shell, and typed its hidden line.
    questions: AtomicUsize,
    hooks: AtomicUsize,
    /// What the unseen shells were asked, and how many of them began and are still there.
    asked: Mutex<Vec<Vec<String>>>,
    pulses: AtomicUsize,
    open_pulses: AtomicUsize,
    /// Scripts and pulses that have not ended.
    sessions: AtomicUsize,
    looks: AtomicUsize,
    /// Those that were neither about its health nor its pulse.
    scripts: Mutex<Vec<String>>,
    /// Passwords that `sudo` has read.
    sudo_tries: AtomicUsize,
    root_scripts: Mutex<Vec<String>>,
    helpers: AtomicUsize,
    open_helpers: AtomicUsize,
    /// Where others went through here.
    ways: Mutex<Vec<String>>,
    /// The last client, to knock at its door.
    client: Mutex<Option<server::Handle>>,
    /// What the shells were told about their windows.
    sizes: Mutex<Vec<String>>,
    line: Mutex<watch::Sender<Line>>,
    open_shells: AtomicUsize,
    tmux: tmux::Tmuxes,
}

pub struct Server {
    pub port: u16,
    shared: Arc<Shared>,
    _end: tokio::sync::oneshot::Sender<()>,
}

pub fn new_key(kind: Algorithm) -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), kind).unwrap()
}

impl Server {
    pub fn start(rules: Rules) -> Self {
        let shared = Arc::new(Shared {
            key: Mutex::new(new_key(Algorithm::Ed25519)),
            rules: Mutex::new(rules),
            offers: Mutex::default(),
            sign_ins: AtomicUsize::new(0),
            connections: AtomicUsize::new(0),
            is_away: AtomicBool::new(false),
            sent: AtomicUsize::new(0),
            sizes: Mutex::default(),
            commands: Mutex::default(),
            ways: Mutex::default(),
            client: Mutex::default(),
            questions: AtomicUsize::new(0),
            hooks: AtomicUsize::new(0),
            asked: Mutex::default(),
            pulses: AtomicUsize::new(0),
            open_pulses: AtomicUsize::new(0),
            sessions: AtomicUsize::new(0),
            looks: AtomicUsize::new(0),
            scripts: Mutex::default(),
            sudo_tries: AtomicUsize::new(0),
            root_scripts: Mutex::default(),
            helpers: AtomicUsize::new(0),
            open_helpers: AtomicUsize::new(0),
            line: Mutex::new(watch::channel(Line::Flows).0),
            open_shells: AtomicUsize::new(0),
            tmux: tmux::Tmuxes::default(),
        });
        let (port_in, port_out) = std::sync::mpsc::channel();
        let (end, ended) = tokio::sync::oneshot::channel::<()>();
        let state = shared.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
                port_in.send(listener.local_addr().unwrap().port()).unwrap();
                tokio::select! {
                    () = listen(listener, state) => {}
                    _ = ended => {}
                }
            });
        });
        Self {
            port: port_out.recv().unwrap(),
            shared,
            _end: end,
        }
    }

    pub fn key(&self) -> PublicKey {
        self.shared.key.lock().unwrap().public_key().clone()
    }

    pub fn fingerprint(&self) -> String {
        self.key().fingerprint(HashAlg::Sha256).to_string()
    }

    pub fn change_key(&self) {
        *self.shared.key.lock().unwrap() = new_key(Algorithm::Ed25519);
    }

    pub fn rule(&self, change: impl FnOnce(&mut Rules)) {
        change(&mut self.shared.rules.lock().unwrap());
    }

    pub fn files(&self) -> Option<sftp::Tree> {
        self.shared.rules.lock().unwrap().files.clone()
    }

    /// Ends every connection that there is.
    pub fn hang_up(&self) {
        self.shared.line.lock().unwrap().send_replace(Line::Cut);
    }

    /// Keeps the connections, but neither reads nor answers any more.
    pub fn fall_silent(&self) {
        self.shared.line.lock().unwrap().send_replace(Line::Silent);
    }

    /// Whether new connections are ended at once.
    pub fn stay_away(&self, is_away: bool) {
        self.shared.is_away.store(is_away, Ordering::SeqCst);
    }

    /// What the clients have shown so far.
    pub fn offers(&self) -> Vec<String> {
        self.shared.offers.lock().unwrap().clone()
    }

    pub fn root_scripts(&self) -> Vec<String> {
        self.shared.root_scripts.lock().unwrap().clone()
    }

    pub fn sudo_tries(&self) -> usize {
        self.shared.sudo_tries.load(Ordering::SeqCst)
    }

    pub fn sign_ins(&self) -> usize {
        self.shared.sign_ins.load(Ordering::SeqCst)
    }

    pub fn connections(&self) -> usize {
        self.shared.connections.load(Ordering::SeqCst)
    }

    pub fn sent(&self) -> usize {
        self.shared.sent.load(Ordering::SeqCst)
    }

    pub fn sizes(&self) -> Vec<String> {
        self.shared.sizes.lock().unwrap().clone()
    }

    pub fn commands(&self) -> Vec<String> {
        self.shared.commands.lock().unwrap().clone()
    }

    pub fn questions(&self) -> usize {
        self.shared.questions.load(Ordering::SeqCst)
    }

    pub fn asked(&self) -> Vec<Vec<String>> {
        self.shared.asked.lock().unwrap().clone()
    }

    pub fn helpers(&self) -> usize {
        self.shared.helpers.load(Ordering::SeqCst)
    }

    pub fn open_helpers(&self) -> usize {
        self.shared.open_helpers.load(Ordering::SeqCst)
    }

    /// How many began, how many are there, and how often they were asked.
    pub fn pulses(&self) -> [usize; 3] {
        let shared = &self.shared;
        [&shared.pulses, &shared.open_pulses, &shared.looks].map(|it| it.load(Ordering::SeqCst))
    }

    /// Scripts and pulses that have not ended.
    pub fn sessions(&self) -> usize {
        self.shared.sessions.load(Ordering::SeqCst)
    }

    pub fn scripts(&self) -> Vec<String> {
        self.shared.scripts.lock().unwrap().clone()
    }

    pub fn hooks(&self) -> usize {
        self.shared.hooks.load(Ordering::SeqCst)
    }

    pub fn ways(&self) -> Vec<String> {
        self.shared.ways.lock().unwrap().clone()
    }

    /// Somebody wants to go to the client by this port. Whether he is let in.
    pub fn knocks(&self, port: u32) -> bool {
        let client = self.shared.client.lock().unwrap().clone().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let door = client.channel_open_forwarded_tcpip("localhost", port, "127.0.0.1", 9);
            door.await.is_ok()
        })
    }

    /// Its sessions, whether somebody looks at them or not.
    pub fn tmux<T>(&self, act: impl FnOnce(&mut tmux::Tmux) -> T) -> T {
        act(&mut self.shared.tmux.lock().unwrap())
    }

    pub fn open_shells(&self) -> usize {
        self.shared.open_shells.load(Ordering::SeqCst)
    }
}

async fn listen(listener: TcpListener, shared: Arc<Shared>) {
    while let Ok((stream, _)) = listener.accept().await {
        shared.connections.fetch_add(1, Ordering::SeqCst);
        if shared.is_away.load(Ordering::SeqCst) {
            continue;
        }
        let line = {
            let mut line = shared.line.lock().unwrap();
            // What happens to the connections before does not concern this one.
            if *line.borrow() != Line::Flows {
                *line = watch::channel(Line::Flows).0;
            }
            line.subscribe()
        };
        tokio::spawn(serve(stream, line, shared.clone()));
    }
}

async fn serve(stream: TcpStream, mut line: watch::Receiver<Line>, shared: Arc<Shared>) {
    let rules = shared.rules.lock().unwrap().clone();
    let mut methods = MethodSet::empty();
    for (method, is_on) in [
        (MethodKind::PublicKey, !rules.keys.is_empty()),
        (MethodKind::KeyboardInteractive, !rules.prompts.is_empty()),
        (
            MethodKind::Password,
            rules.password.is_some() && !rules.needs_both,
        ),
    ] {
        if is_on {
            methods.push(method);
        }
    }
    let mut config = server::Config::default();
    config.keys = vec![shared.key.lock().unwrap().clone()];
    config.methods = methods;
    config.max_auth_attempts = rules.tries;
    if rules.only_compressed {
        config.preferred.compression = vec![russh::compression::ZLIB_LEGACY].into();
    }
    config.auth_rejection_time = Duration::from_millis(1);
    let (mut near, far) = tokio::io::duplex(64 * 1024);
    let guest = Guest {
        rules,
        shared,
        channels: HashMap::new(),
        forwards: HashMap::new(),
    };
    tokio::spawn(async move {
        if let Ok(running) = server::run_stream(Arc::new(config), far, guest).await {
            let _ = running.await;
        }
    });
    let mut stream = stream;
    let copying = tokio::io::copy_bidirectional(&mut stream, &mut near);
    let failed = async {
        let _ = line.wait_for(|line| *line != Line::Flows).await;
        *line.borrow()
    };
    let how = tokio::select! {
        _ = copying => Line::Cut,
        how = failed => how,
    };
    if how == Line::Silent {
        // Both ends stay open, and nothing passes.
        let _ = line.wait_for(|line| *line == Line::Cut).await;
    }
}

struct Guest {
    rules: Rules,
    shared: Arc<Shared>,
    channels: HashMap<ChannelId, Channel<Msg>>,
    /// The ports that lead to the client.
    forwards: HashMap<u32, tokio::task::JoinHandle<()>>,
}

impl Drop for Guest {
    fn drop(&mut self) {
        for forward in self.forwards.values() {
            forward.abort();
        }
    }
}

impl Guest {
    fn offered(&self, what: String) {
        self.shared.offers.lock().unwrap().push(what);
    }
}

fn no() -> Auth {
    Auth::reject()
}

impl server::Handler for Guest {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, password: &str) -> Result<Auth, Self::Error> {
        self.offered("password".to_owned());
        if self.rules.hangs_up_on_passwords {
            self.shared.line.lock().unwrap().send_replace(Line::Cut);
            std::future::pending::<()>().await;
        }
        let is_right = self.rules.password.as_deref() == Some(password);
        if is_right {
            return Ok(Auth::Accept);
        }
        // Another try is welcome, as with OpenSSH.
        let mut again = MethodSet::empty();
        again.push(MethodKind::Password);
        Ok(Auth::Reject {
            proceed_with_methods: Some(again),
            partial_success: false,
        })
    }

    async fn auth_publickey_offered(
        &mut self,
        _: &str,
        offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        let print = offer.public_key.fingerprint(HashAlg::Sha256);
        self.offered(format!("key {print}"));
        let known = |key: &PublicKey| key.key_data() == offer.public_key.key_data();
        let is_known = self.rules.keys.iter().any(known);
        Ok(if is_known { Auth::Accept } else { no() })
    }

    async fn auth_publickey(
        &mut self,
        _: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        self.offered(format!("signed {}", key.algorithm));
        if self.rules.holds_keys {
            std::future::pending::<()>().await;
        }
        let known = |one: &PublicKey| one.key_data() == key.public_key.key_data();
        if !self.rules.keys.iter().any(known) {
            return Ok(no());
        }
        if self.rules.needs_both {
            let mut more = MethodSet::empty();
            more.push(MethodKind::Password);
            return Ok(Auth::Reject {
                proceed_with_methods: Some(more),
                partial_success: true,
            });
        }
        Ok(Auth::Accept)
    }

    async fn auth_keyboard_interactive<'a>(
        &mut self,
        _: &str,
        _: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let Some(answers) = response else {
            let prompts = self.rules.prompts.iter();
            // A single one stands alone, as with the usual passwords of Linux.
            let (name, instructions) = match prompts.len() {
                1 => ("", ""),
                _ => ("Two\u{1b}[2J steps", "Look at your\u{202e} phone"),
            };
            return Ok(Auth::Partial {
                name: name.into(),
                instructions: instructions.into(),
                prompts: prompts
                    .map(|(text, is_shown, _)| ((*text).into(), *is_shown))
                    .collect(),
            });
        };
        self.offered("answers".to_owned());
        let answers: Vec<_> = answers.collect();
        let right = self.rules.prompts.iter().map(|(_, _, right)| *right);
        let is_right = answers.len() == right.len()
            && answers.iter().zip(right).all(|(a, b)| a == b.as_bytes());
        if !is_right && self.rules.asks_on {
            let prompts = self.rules.prompts.iter();
            return Ok(Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: prompts
                    .map(|(text, is_shown, _)| ((*text).into(), *is_shown))
                    .collect(),
            });
        }
        Ok(if is_right { Auth::Accept } else { no() })
    }

    async fn auth_succeeded(&mut self, _: &mut Session) -> Result<(), Self::Error> {
        self.shared.sign_ins.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        let most = self.shared.rules.lock().unwrap().most_sessions;
        if self.shared.sessions.load(Ordering::SeqCst) >= most {
            reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        }
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        columns: u32,
        lines: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let size = format!("{term} {columns}x{lines}");
        self.shared.sizes.lock().unwrap().push(size);
        session.channel_success(channel)
    }

    async fn window_change_request(
        &mut self,
        _: ChannelId,
        columns: u32,
        lines: u32,
        _: u32,
        _: u32,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        let size = format!("{columns}x{lines}");
        self.shared.sizes.lock().unwrap().push(size);
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.rules.holds_shells {
            self.offered("shell".to_owned());
            return Ok(());
        }
        session.channel_success(channel)?;
        if let Some(channel) = self.channels.remove(&channel) {
            tokio::spawn(shell(channel, self.shared.clone(), self.rules.clone()));
        }
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let files = self.rules.files.as_ref();
        let ran = files.and_then(|tree| tree.run(command));
        let works_for = files.filter(|_| ran.is_some()).map(sftp::Tree::works_for);
        let works_for = works_for.unwrap_or_default();
        if let Some(rest) = command.strip_prefix(b"env LC_ALL=C sudo -S -p rmote-asks ") {
            self.shared
                .commands
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(command).into_owned());
            session.channel_success(channel)?;
            let channel = self.channels.remove(&channel).unwrap();
            let (sudo, tree) = (self.rules.sudo, self.rules.files.clone());
            tokio::spawn(sudo::run(
                channel,
                rest.to_vec(),
                sudo,
                tree,
                self.shared.clone(),
                self.rules.root_scripts.clone(),
            ));
            return Ok(());
        }
        let command = String::from_utf8_lossy(command).into_owned();
        if command == "exec bash --norc --noprofile" {
            self.shared.helpers.fetch_add(1, Ordering::SeqCst);
            session.channel_success(channel)?;
            let channel = self.channels.remove(&channel).unwrap();
            match self.rules.completes {
                Some(answer) => {
                    let thinks = self.rules.helper_thinks;
                    tokio::spawn(helper(channel, self.shared.clone(), answer, thinks));
                }
                None => {
                    let _ = channel.exit_status(127).await;
                    let _ = channel.close().await;
                }
            }
            return Ok(());
        }
        if command == "exec sh" {
            self.shared.pulses.fetch_add(1, Ordering::SeqCst);
            session.channel_success(channel)?;
            let channel = self.channels.remove(&channel).unwrap();
            tokio::spawn(pulse(channel, self.shared.clone(), self.rules.pulse));
            return Ok(());
        }
        if command == "sh" {
            session.channel_success(channel)?;
            let channel = self.channels.remove(&channel).unwrap();
            tokio::spawn(script(channel, self.shared.clone(), self.rules.clone()));
            return Ok(());
        }
        if command.contains("tmux -L rmote") {
            session.channel_success(channel)?;
            let channel = self.channels.remove(&channel).unwrap();
            let (tmux, says) = (self.shared.tmux.clone(), self.rules.no_tmux);
            let prompt = self.rules.prompt;
            tokio::spawn(async move { tmux::run(channel, &command, tmux, says, prompt).await });
            return Ok(());
        }
        // RMote asks every server how it is. That is no command of the user.
        let ran = if command.starts_with("echo \"$SHELL\"") {
            self.shared.questions.fetch_add(1, Ordering::SeqCst);
            Some((0, self.rules.shell.unwrap_or_default().as_bytes().to_vec()))
        } else {
            self.shared.commands.lock().unwrap().push(command.clone());
            ran
        };
        session.channel_success(channel)?;
        if let Some(channel) = self.channels.remove(&channel) {
            tokio::spawn(async move {
                tokio::time::sleep(works_for).await;
                let usual = || (0, format!("ran {command}\r\n").into_bytes());
                let (code, said) = ran.unwrap_or_else(usual);
                let _ = channel.data_bytes(said).await;
                let _ = channel.exit_status(code).await;
                let _ = channel.close().await;
            });
        }
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let client = session.handle();
        *self.shared.client.lock().unwrap() = Some(client.clone());
        self.shared
            .ways
            .lock()
            .unwrap()
            .push(format!("open {address}:{port}"));
        let number = u16::try_from(*port).unwrap();
        let pause = self.shared.rules.lock().unwrap().opens_after;
        tokio::time::sleep(pause).await;
        if !self.rules.tunnels {
            return Ok(false);
        }
        let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, number)).await else {
            return Ok(false);
        };
        let (address, port) = (address.to_owned(), *port);
        let forward = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let door = client.channel_open_forwarded_tcpip(&*address, port, "127.0.0.1", 9);
                if let Ok(channel) = door.await {
                    tokio::spawn(async move {
                        let mut channel = channel.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut channel, &mut stream).await;
                    });
                }
            }
        });
        self.forwards.insert(port, forward);
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _: &str,
        port: u32,
        _: &mut Session,
    ) -> Result<bool, Self::Error> {
        let forward = self.forwards.remove(&port);
        if let Some(forward) = &forward {
            forward.abort();
        }
        Ok(forward.is_some())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.shared
            .ways
            .lock()
            .unwrap()
            .push(format!("{host}:{port}"));
        if !self.rules.tunnels {
            return Ok(());
        }
        let port = u16::try_from(port).unwrap();
        let leads_on = self.rules.leads_on;
        // Windows takes its time to say that nobody is there.
        tokio::spawn(async move {
            // Every name leads to this computer.
            let there = match leads_on {
                true => TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.ok(),
                false => None,
            };
            let Some(mut there) = there else {
                reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
                return;
            };
            reply.accept().await;
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut there).await;
        });
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.rules.holds_files {
            return Ok(());
        }
        let Some(files) = self.rules.files.clone().filter(|_| name == "sftp") else {
            return session.channel_failure(channel);
        };
        session.channel_success(channel)?;
        if let Some(channel) = self.channels.remove(&channel) {
            russh_sftp::server::run(channel.into_stream(), sftp::Desk::new(files)).await;
        }
        Ok(())
    }
}

/// Plays the script that completes. A word `hangs` never gets an answer, `late` one that is too late, and
/// `slow` one that is just in time.
async fn pulse(mut channel: Channel<Msg>, shared: Arc<Shared>, answer: Option<Pulses>) {
    let Some(answer) = answer else {
        let _ = channel.exit_status(127).await;
        let _ = channel.close().await;
        return;
    };
    shared.open_pulses.fetch_add(1, Ordering::SeqCst);
    shared.sessions.fetch_add(1, Ordering::SeqCst);
    let (mut heard, mut is_ready) = (String::new(), false);
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Data { data } => heard += &String::from_utf8_lossy(&data),
            ChannelMsg::Close | ChannelMsg::Signal { .. } => break,
            _ => continue,
        }
        if !is_ready {
            let Some(at) = heard.find("serve; exit\n") else {
                continue;
            };
            heard.drain(..at + "serve; exit\n".len());
            is_ready = true;
            let _ = channel.data_bytes(b"\n@ready\n\n@end\n".to_vec()).await;
        }
        while let Some(end) = heard.find('\n') {
            let line: String = heard.drain(..=end).collect();
            let count = shared.looks.fetch_add(1, Ordering::SeqCst);
            if let Some(said) = answer(count, line.trim()) {
                let said = format!("{said}\n@end\n").into_bytes();
                // In pieces, as from a real one.
                for part in said.chunks(1000) {
                    let _ = channel.data_bytes(part.to_vec()).await;
                }
            }
        }
    }
    shared.open_pulses.fetch_sub(1, Ordering::SeqCst);
    shared.sessions.fetch_sub(1, Ordering::SeqCst);
}

async fn script(mut channel: Channel<Msg>, shared: Arc<Shared>, rules: Rules) {
    shared.sessions.fetch_add(1, Ordering::SeqCst);
    let mut heard = String::new();
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Data { data } => heard += &String::from_utf8_lossy(&data),
            ChannelMsg::Eof | ChannelMsg::Close => break,
            _ => {}
        }
    }
    let said = if heard.contains("s expiry;") {
        rules.health
    } else {
        shared.scripts.lock().unwrap().push(heard.clone());
        let mut scripts = rules.scripts.iter();
        let known = scripts.find(|(words, _)| heard.contains(words));
        known.map(|(_, said)| *said)
    };
    while said == Some("hangs") {
        match channel.wait().await {
            Some(ChannelMsg::Close | ChannelMsg::Signal { .. }) | None => break,
            Some(_) => {}
        }
    }
    shared.sessions.fetch_sub(1, Ordering::SeqCst);
    let _ = channel
        .data_bytes(said.unwrap_or_default().as_bytes().to_vec())
        .await;
    let _ = channel
        .exit_status(if said.is_some() { 0 } else { 127 })
        .await;
    let _ = channel.close().await;
}

async fn helper(
    mut channel: Channel<Msg>,
    shared: Arc<Shared>,
    answer: Completes,
    thinks: Duration,
) {
    shared.open_helpers.fetch_add(1, Ordering::SeqCst);
    let (mut heard, mut is_ready) = (String::new(), false);
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Data { data } => heard += &String::from_utf8_lossy(&data),
            ChannelMsg::Close | ChannelMsg::Signal { .. } => break,
            _ => continue,
        }
        if !is_ready {
            let Some(at) = heard.find("__rmote_serve; exit\n") else {
                continue;
            };
            heard.drain(..at + "__rmote_serve; exit\n".len());
            is_ready = true;
            tokio::time::sleep(thinks).await;
            // What a login shell may say comes first.
            let _ = channel
                .data_bytes(b"hello\r\nrmote-ready\x001\0".to_vec())
                .await;
        }
        while let Some(end) = heard.find('\n') {
            let line: String = heard.drain(..=end).collect();
            let fields: Vec<_> = line.trim().split(' ').collect();
            let words: Vec<_> = fields[4..].iter().map(|word| plain(word)).collect();
            shared.asked.lock().unwrap().push(words.clone());
            if words.iter().any(|word| word == "hangs") {
                continue;
            }
            if words.iter().any(|word| word == "late") {
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            if words.iter().any(|word| word == "slow") {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            let said = answer(&words, fields[2].parse().unwrap());
            let mut told = format!("#{}\0{}\0", fields[0], said.len());
            for one in said {
                told += &format!("{one}\0");
            }
            let _ = channel.data_bytes(told.into_bytes()).await;
        }
    }
    shared.open_helpers.fetch_sub(1, Ordering::SeqCst);
}

fn plain(word: &str) -> String {
    let mut parts = word[1..].split("\\x");
    let mut bytes = parts.next().unwrap().as_bytes().to_vec();
    for part in parts {
        bytes.push(u8::from_str_radix(&part[..2], 16).unwrap());
        bytes.extend(&part.as_bytes()[2..]);
    }
    String::from_utf8(bytes).unwrap()
}

/// Knows `echo`, `cd`, `fail`, `flood` and `exit`, and shows what is typed. Marks its commands when it
/// is told to.
async fn shell(mut channel: Channel<Msg>, shared: Arc<Shared>, rules: Rules) {
    shared.open_shells.fetch_add(1, Ordering::SeqCst);
    let _ = channel.data_bytes(rules.prompt.as_bytes().to_vec()).await;
    let mut typed = String::new();
    let mut word: Option<String> = None;
    'open: while let Some(message) = channel.wait().await {
        let data = match message {
            ChannelMsg::Data { data } => data,
            ChannelMsg::Close => break,
            _ => continue,
        };
        for letter in String::from_utf8_lossy(&data).chars() {
            // The hidden line is long. Even no time at all would take a millisecond.
            if word.is_some() && !rules.echoes_after.is_zero() {
                tokio::time::sleep(rules.echoes_after).await;
            }
            if letter != '\r' {
                typed.push(letter);
                let _ = channel.data_bytes(letter.to_string().into_bytes()).await;
                continue;
            }
            let line = std::mem::take(&mut typed);
            let mut answer = "\r\n".to_owned();
            let mut code = 0;
            let is_hook = line.starts_with(' ') && line.contains("__rmote_ended()");
            if is_hook {
                shared.hooks.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(rules.thinks).await;
                let told = line
                    .split("133;D;%s;")
                    .nth(1)
                    .and_then(|it| it.split('\\').next());
                word = told.map(str::to_owned).filter(|_| !rules.ignores_hooks);
            } else if let Some(word) = word.as_ref().filter(|_| !line.trim().is_empty()) {
                answer += &format!("\x1b]133;C;{word}\x07");
            }
            if let Some(text) = line.strip_prefix("echo ") {
                answer += &format!("{text}\r\n");
            } else if let Some(folder) = line.strip_prefix("cd ") {
                answer += &format!("\x1b]7;file://{folder}\x07");
            } else if let Some(code) = line.strip_prefix("exit ") {
                let _ = channel.data_bytes(b"\r\nlast words\r\n".to_vec()).await;
                let _ = channel.exit_status(code.parse().unwrap()).await;
                let _ = channel.eof().await;
                let _ = channel.close().await;
                break 'open;
            } else if let Some(wanted) = line.strip_prefix("fail ") {
                code = wanted.parse().unwrap();
            } else if line == "flood" {
                while channel.data_bytes(vec![b'0'; 16 * 1024]).await.is_ok() {
                    shared.sent.fetch_add(16 * 1024, Ordering::SeqCst);
                }
            }
            answer += &match &word {
                Some(word) => {
                    let mark = |sign: &str| format!("\x1b]133;{sign};{word}\x07");
                    mark(&format!("D;{code}")) + &mark("A") + "$ " + &mark("B")
                }
                None => "$ ".to_owned(),
            };
            let _ = channel.data_bytes(answer.into_bytes()).await;
        }
    }
    shared.open_shells.fetch_sub(1, Ordering::SeqCst);
}

#[derive(Clone)]
struct Willing;

impl russh::keys::agent::server::Agent for Willing {}

/// An agent like that of Windows, with one key. It lives as long as the test.
pub fn agent(pipe: &str) -> PublicKey {
    agent_with(pipe, 1).remove(0)
}

/// The same with several keys, in the order in which it shows them.
pub fn agent_with(pipe: &str, count: usize) -> Vec<PublicKey> {
    use russh::keys::agent::{client::AgentClient, server::serve};
    use tokio::net::windows::named_pipe::ServerOptions;

    let keys: Vec<_> = (0..count).map(|_| new_key(Algorithm::Ed25519)).collect();
    let (ready_in, ready_out) = std::sync::mpsc::channel();
    let pipe = pipe.to_owned();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let first = ServerOptions::new().create(&pipe).unwrap();
            let name = pipe.clone();
            let guests = futures_lite::stream::unfold(first, move |free| {
                let name = name.clone();
                async move {
                    let guest = free.connect().await.map(|()| free);
                    Some((guest, ServerOptions::new().create(&name).unwrap()))
                }
            });
            tokio::spawn(serve(Box::pin(guests), Willing));
            let mut client = AgentClient::connect_named_pipe(&pipe).await.unwrap();
            for key in &keys {
                client.add_identity(key, &[]).await.unwrap();
            }
            let held = client.request_identities().await.unwrap();
            let held = held.iter().map(|one| one.public_key().into_owned());
            ready_in.send(held.collect()).unwrap();
            std::future::pending::<()>().await;
        });
    });
    ready_out.recv().unwrap()
}
