//! A connection to a server, as the window sees it. The tabs on one server share it, and it ends
//! with the last of them.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity};
use rmote_core::{
    Address, Answer, Direction, Encryption, Entry, Error, FileError, Files, FtpSettings, Health,
    Helper, Hold, Host, KeptSession, Offer, Policy, Question, Raised, Route, Said, Secret, Session,
    Settings, Shell, ShellKind, SshOptions, Start, State, Status, Transfer, Transfers, TunnelList,
    TunnelState, Unraised, What, With, pulse::Pulse,
};
use rmote_terminal::Size;

use crate::{controls::Dot, greeting::Facts, transfer_list::Moved};

pub struct Connection {
    address: Address,
    /// Who signs in, as far as the address does not say it.
    user: Option<String>,
    /// Its number in the list of servers.
    host: Option<u64>,
    /// As the list calls it.
    name: SharedString,
    /// `None` while it sleeps.
    session: Option<Session>,
    settings: Settings,
    options: SshOptions,
    status: Status,
    /// When it began to work.
    since: Option<Instant>,
    /// How many times it has begun to work.
    round: usize,
    /// The user has asked for it, and expects its questions. After a loss it comes back by itself,
    /// while the user may be typing something else.
    is_expected: bool,
    /// Counts the seconds until the next attempt.
    counting: Option<Task<()>>,
    hearing: Option<Task<()>>,
    /// What goes to and from it.
    transfers: Vec<Transfer>,
    watching: Option<Task<()>>,
    /// What the user may want to save, one after the other.
    offers: Vec<Offer>,
    offering: Option<Task<()>>,
    /// Whether they are on now, whatever the list of servers says.
    tunnels: TunnelList,
    ways: HashMap<u64, TunnelState>,
    leading: Option<Task<()>>,
    /// The files are those of root.
    raised: Option<Raised>,
    /// How it became root before, for the next time.
    known: Option<Raised>,
    /// Lives while `sudo` is asked.
    raising: std::rc::Weak<()>,
    /// A saved password that `sudo` did not take.
    refused_root: Option<Secret>,
    /// Opened as root just now, for whoever wants files next.
    fresh: Option<Files>,
    /// Why the rights are gone.
    refusal: Option<Unraised>,
    /// The password that the user has typed to sign in. It is mostly that of `sudo` as well.
    typed: Option<Secret>,
    /// As soon as it works.
    pub(crate) wants_root: bool,
}

/// The files belong to somebody else now: to root, or to the user again.
pub struct RightsChanged;

impl EventEmitter<RightsChanged> for Connection {}

/// Something has gone this way as a whole.
pub struct Arrived {
    pub direction: Direction,
    pub name: String,
}

impl EventEmitter<Arrived> for Connection {}

/// It has another status.
pub struct StatusChanged;

impl EventEmitter<StatusChanged> for Connection {}

impl Connection {
    /// `host` is what the list says of it, if it is there.
    pub fn open(
        address: Address,
        host: Option<Host>,
        settings: Settings,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::asleep(address, host, settings);
        this.wake(cx);
        this
    }

    /// Remembered from last time. It sends nothing until the user wants it.
    pub fn asleep(address: Address, host: Option<Host>, settings: Settings) -> Self {
        let name = host.as_ref().map_or(&address.host, |host| &host.name);
        let tunnels = host.as_ref().map(|host| host.options.tunnels.clone());
        let mut tunnels = tunnels.unwrap_or_default();
        for one in &mut tunnels.list {
            one.is_on &= tunnels.starts;
        }
        Self {
            name: name.clone().into(),
            host: host.as_ref().map(|host| host.id),
            options: host.map(|host| host.options.ssh).unwrap_or_default(),
            address,
            user: None,
            session: None,
            settings,
            status: Status::Closed,
            since: None,
            round: 0,
            is_expected: true,
            counting: None,
            hearing: None,
            transfers: Vec::new(),
            watching: None,
            offers: Vec::new(),
            offering: None,
            tunnels,
            ways: HashMap::new(),
            leading: None,
            raised: None,
            known: None,
            raising: std::rc::Weak::new(),
            refused_root: None,
            fresh: None,
            refusal: None,
            typed: None,
            wants_root: false,
        }
    }

    fn wake(&mut self, cx: &mut Context<Self>) {
        let (session, statuses) = Session::connect(self.address.clone(), self.settings.clone());
        let changes = session.transfers().changes();
        self.transfers.clear();
        self.watching = Some(
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                while let Ok(transfers) = changes.recv().await {
                    let seen = this.update(cx, |this, cx| {
                        if let Some(one) = arrived(&this.transfers, &transfers) {
                            cx.emit(Arrived {
                                direction: one.direction,
                                name: one.name.clone(),
                            });
                        }
                        this.transfers = transfers;
                        cx.emit(Moved);
                        cx.notify();
                    });
                    if seen.is_err() {
                        return;
                    }
                }
            }),
        );
        let offers = session.offers();
        self.offers.clear();
        self.offering = Some(
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                while let Ok(offer) = offers.recv().await {
                    let seen = this.update(cx, |this, cx| {
                        this.offers.retain(|one| one.entry != offer.entry);
                        this.offers.push(offer);
                        cx.notify();
                    });
                    if seen.is_err() {
                        return;
                    }
                }
            }),
        );
        session.tunnels().set(self.tunnels.list.clone());
        let ways = session.tunnels().changes();
        self.ways.clear();
        self.leading = Some(
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                while let Ok(ways) = ways.recv().await {
                    let seen = this.update(cx, |this, cx| {
                        this.ways = ways.into_iter().collect();
                        cx.notify();
                    });
                    if seen.is_err() {
                        return;
                    }
                }
            }),
        );
        self.session = Some(session);
        self.status = Status::Connecting;
        self.hearing = Some(
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                while let Ok(status) = statuses.recv().await {
                    if this.update(cx, |this, cx| this.hear(status, cx)).is_err() {
                        return;
                    }
                }
            }),
        );
    }

    /// By a credential of this user.
    pub fn signs_in_as(&mut self, user: Option<String>) {
        self.user = user;
    }

    /// Who is signed in, as far as it is known.
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref().or(self.address.user.as_deref())
    }

    /// For the greeting of a terminal, before the server has said how it is.
    pub(crate) fn facts(&self, record: Option<String>) -> Facts {
        Facts {
            name: self.name.to_string(),
            address: self.address.clone(),
            user: self.user.clone(),
            route: self.settings.route.clone(),
            record,
            health: None,
        }
    }

    pub(crate) fn health(&self) -> impl Future<Output = Option<Health>> + Send + use<> {
        let health = self.session.as_ref().map(Session::health);
        async move { health?.await }
    }

    /// Which shell greets the user, if its commands can be marked.
    pub(crate) fn asks_for_shell(&self) -> impl Future<Output = Option<ShellKind>> + Send + use<> {
        // A command instead of a shell is left alone.
        let session = self.session.as_ref();
        let session = session.filter(|_| self.options.command.is_none());
        let said = session.map(|session| session.ask(ShellKind::QUESTION));
        async move { ShellKind::of(&String::from_utf8_lossy(&said?.await?)) }
    }

    /// `None` while there is nobody to ask.
    pub(crate) fn asks<F>(&self, ask: impl FnOnce(&Session) -> F) -> Option<F> {
        self.session.as_ref().map(ask)
    }

    /// Somebody there who tells how the server works.
    pub(crate) fn pulse(&self) -> impl Future<Output = Option<Pulse>> + Send + use<> {
        let pulse = self.asks(Session::pulse);
        async move { pulse?.await }
    }

    /// Somebody there who knows what a command line can go on with.
    pub(crate) fn helper(&self) -> impl Future<Output = Option<Helper>> + Send + use<> {
        let helper = self.session.as_ref().map(rmote_core::Session::helper);
        async move { helper?.await }
    }

    /// What RMote has left there.
    pub(crate) fn left(&self) -> impl Future<Output = Vec<KeptSession>> + Send + use<> {
        let left = self.session.as_ref().map(Session::kept);
        async move {
            match left {
                Some(left) => left.await,
                None => Vec::new(),
            }
        }
    }

    /// Ends one of those, with its programs.
    pub(crate) fn end_kept(&self, word: &str) -> impl Future<Output = bool> + Send + use<> {
        let ended = self.session.as_ref().map(|session| session.end_kept(word));
        async move {
            match ended {
                Some(ended) => ended.await,
                None => false,
            }
        }
    }

    pub fn is_asleep(&self) -> bool {
        self.session.is_none()
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn works(&self) -> bool {
        matches!(self.status, Status::Works { .. })
    }

    /// Nobody has to do anything yet.
    pub fn is_on_its_way(&self) -> bool {
        matches!(self.status, Status::Connecting | Status::SigningIn)
    }

    /// It has ended, and only the user can begin it again.
    pub fn is_over(&self) -> bool {
        matches!(self.status, Status::Refused { .. } | Status::Closed)
    }

    pub fn question(&self) -> Option<&Question> {
        match &self.status {
            Status::Asks { question, .. } => Some(question),
            _ => None,
        }
    }

    /// Who asks, when it is not the server itself.
    pub fn asked_by(&self) -> Option<SharedString> {
        match &self.status {
            Status::Asks { by, .. } => by.clone().map(SharedString::from),
            _ => None,
        }
    }

    /// Whether its question may come into sight by itself.
    pub fn is_expected(&self) -> bool {
        self.is_expected
    }

    /// Its question has to wait until the user has time for it.
    pub fn postpone(&mut self, cx: &mut Context<Self>) {
        self.is_expected = false;
        cx.notify();
    }

    /// The user wants to hear its question now.
    pub fn expect(&mut self, cx: &mut Context<Self>) {
        self.is_expected = true;
        cx.emit(StatusChanged);
        cx.notify();
    }

    /// How long it works already.
    pub fn since(&self) -> Option<Duration> {
        self.since
            .filter(|_| self.works())
            .map(|since| since.elapsed())
    }

    pub fn round(&self) -> usize {
        self.round
    }

    pub fn name(&self) -> SharedString {
        self.name.clone()
    }

    pub fn rename(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.name != name {
            self.name = name.to_owned().into();
            cx.notify();
        }
    }

    pub fn options(&self) -> &SshOptions {
        &self.options
    }

    /// The server was edited in the list, or one on the way to it. One that works stays where it is: programs run there.
    /// `user` is the one of its credential, and `is_held` while something of it is open here.
    pub fn adopt(
        &mut self,
        host: &Host,
        route: Route,
        user: Option<String>,
        ftp: Option<FtpSettings>,
        is_held: bool,
        cx: &mut Context<Self>,
    ) {
        // Files alone and a terminal do not turn into each other.
        let is_other_kind = self.settings.ftp.is_some() != ftp.is_some();
        let is_elsewhere = self.address != host.address;
        let is_busy = is_held || self.transfers.iter().any(|one| !one.state.is_over());
        // What waits for the other machine must not vanish, and must not go to this one.
        if is_other_kind || is_elsewhere && (self.works() || is_busy) {
            // From now on the name belongs to another machine.
            self.host = None;
            self.rename(&self.address.host.clone(), cx);
            return;
        }
        self.rename(&host.name, cx);
        self.adopt_tunnels(&host.options.tunnels, cx);
        if self.options != host.options.ssh {
            self.options = host.options.ssh.clone();
            cx.notify();
        }
        let before = (
            &self.settings.way,
            self.settings.credential,
            &self.settings.route,
            self.settings.compression,
        );
        let compression = host.options.ssh.compression;
        let encrypts = |ftp: &Option<FtpSettings>| ftp.as_ref().map(|ftp| ftp.encryption);
        let is_same_way = before == (&host.way, host.credential, &route, compression)
            && encrypts(&self.settings.ftp) == encrypts(&ftp);
        if !is_elsewhere && is_same_way {
            return;
        }
        self.address = host.address.clone();
        if self.settings.credential != host.credential {
            self.user = user;
        }
        self.settings.credential = host.credential;
        self.settings.way = host.way.clone();
        self.settings.route = route;
        self.settings.ftp = ftp;
        self.settings.compression = compression;
        match &self.session {
            Some(session) if self.works() || is_busy => {
                session.settle(self.settings.clone());
            }
            _ => self.sleep(cx),
        }
    }

    /// Whatever it was doing does not count any more.
    fn sleep(&mut self, cx: &mut Context<Self>) {
        self.hearing = None;
        self.watching = None;
        self.offering = None;
        self.leading = None;
        self.ways.clear();
        self.offers.clear();
        self.transfers.clear();
        self.forget_root();
        self.session = None;
        self.is_expected = true;
        self.hear(Status::Closed, cx);
    }

    pub fn host(&self) -> Option<u64> {
        self.host
    }

    pub fn address(&self) -> &Address {
        &self.address
    }

    /// How it encrypts, if it is a server of FTP. That one has only files.
    pub fn ftp(&self) -> Option<Encryption> {
        self.settings.ftp.as_ref().map(|ftp| ftp.encryption)
    }

    pub fn what(&self) -> What {
        self.ftp().map_or(What::Ssh, What::Ftp)
    }

    /// Where it is, as somebody could type it.
    pub fn place(&self) -> String {
        self.what().place(&self.address)
    }

    pub fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        if self.question().is_some() {
            match &answer {
                Answer::User(user) if self.asked_by().is_none() => self.user = Some(user.clone()),
                Answer::Else => {
                    self.user = None;
                    self.typed = None;
                }
                Answer::Secret(secret)
                    if self.asked_by().is_none()
                        && matches!(self.question(), Some(Question::Password { .. })) =>
                {
                    self.typed = Some(secret.clone());
                }
                _ => {}
            }
            if let Some(session) = &self.session {
                session.answer(answer);
            }
            // The question is gone at once, before the session says so.
            self.hear(Status::SigningIn, cx);
        }
    }

    pub fn reconnect(&mut self, cx: &mut Context<Self>) {
        if self.is_over() || matches!(self.status, Status::Lost { .. }) {
            self.is_expected = true;
            match &self.session {
                Some(session) => session.reconnect(),
                None => self.wake(cx),
            }
            self.hear(Status::Connecting, cx);
        }
    }

    pub fn tunnels(&self) -> &TunnelList {
        &self.tunnels
    }

    pub fn way(&self, id: u64) -> TunnelState {
        let is_on = self
            .tunnels
            .list
            .iter()
            .any(|one| one.id == id && one.is_on);
        let usual = if is_on {
            TunnelState::Waits
        } else {
            TunnelState::Off
        };
        self.ways.get(&id).cloned().unwrap_or(usual)
    }

    /// They begin and end at once.
    pub(crate) fn set_tunnels(&mut self, tunnels: TunnelList, cx: &mut Context<Self>) {
        if self.tunnels == tunnels {
            return;
        }
        if let Some(session) = &self.session {
            session.tunnels().set(tunnels.list.clone());
        }
        self.tunnels = tunnels;
        cx.notify();
    }

    /// Another window may have changed them. What is on here stays so.
    fn adopt_tunnels(&mut self, listed: &TunnelList, cx: &mut Context<Self>) {
        let mut listed = listed.clone();
        for one in &mut listed.list {
            let own = self.tunnels.list.iter().find(|own| own.id == one.id);
            one.is_on = own.is_some_and(|own| own.is_on);
        }
        self.set_tunnels(listed, cx);
    }

    /// Until the user wants it again.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_ref().filter(|_| !self.is_over()) {
            session.close();
            self.is_expected = true;
            self.forget_root();
            self.hear(Status::Closed, cx);
        }
    }

    /// Also when it still works, or seems to.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_ref().filter(|_| !self.is_over()) {
            session.close();
            session.reconnect();
            self.is_expected = true;
            self.hear(Status::Connecting, cx);
        } else {
            self.reconnect(cx);
        }
    }

    /// The server runs a command of the user as soon as somebody is there.
    pub(crate) fn has_command(&self) -> bool {
        self.options.command.is_some()
    }

    pub fn shell(
        &self,
        size: Size,
        kind: &str,
        first: Option<String>,
        hold: Option<Hold>,
    ) -> impl Future<Output = Result<(Shell, async_channel::Receiver<Said>), Error>> + Send + use<>
    {
        let start = Start {
            kind: kind.to_owned(),
            // A command of the server would not belong into what this one begins with.
            stays_open: first.is_some() || self.options.stays_open,
            command: first.or_else(|| self.options.command.clone()),
            hold,
            ..Start::new(size.columns, size.lines)
        };
        let shell = self.session.as_ref().map(|it| it.shell(start));
        async move {
            match shell {
                Some(shell) => shell.await,
                None => Err(Error::Lost),
            }
        }
    }

    pub fn files(&self) -> impl Future<Output = Result<Files, FileError>> + Send + use<> {
        let files = self.session.as_ref().map(Session::files);
        async move {
            match files {
                Some(files) => files.await,
                None => Err(FileError::Lost),
            }
        }
    }

    /// As root, if the user wants that. After a loss it becomes root again by itself.
    pub(crate) fn open_files(
        &mut self,
    ) -> impl Future<Output = Result<Files, Unraised>> + Send + use<> {
        let fresh = self.fresh.take();
        let raising = self.raised.as_ref().filter(|_| fresh.is_none());
        let raising = raising.and_then(|raised| self.asks(|session| session.raise(raised)));
        let is_plain = fresh.is_none() && raising.is_none();
        let plain = is_plain.then(|| self.files());
        async move {
            match (fresh, raising, plain) {
                (Some(files), _, _) => Ok(files),
                (_, Some(raising), _) => raising.await,
                (_, _, Some(plain)) => plain.await.map_err(Unraised::Files),
                _ => Err(Unraised::Files(FileError::Lost)),
            }
        }
    }

    pub fn is_raised(&self) -> bool {
        self.raised.is_some()
    }

    /// How the files became those of root. Also while nobody has opened them again after a loss.
    pub(crate) fn raised(&self) -> Option<&Raised> {
        self.raised.as_ref()
    }

    /// Whether somebody asks `sudo` just now, without a dialog.
    pub(crate) fn is_raising(&self) -> bool {
        self.raising.strong_count() > 0
    }

    /// `None` when somebody does already. It lasts as long as what comes back.
    pub(crate) fn begins_raising(&mut self) -> Option<Rc<()>> {
        if self.is_raising() {
            return None;
        }
        let raising = Rc::new(());
        self.raising = Rc::downgrade(&raising);
        Some(raising)
    }

    /// `sudo` did not take a saved password. It does not get it again.
    pub(crate) fn root_refused(&mut self, secret: Secret) {
        self.refused_root = Some(secret);
    }

    pub(crate) fn has_refused(&self, secret: &Secret) -> bool {
        let refused = self.refused_root.as_ref();
        refused.is_some_and(|one| one.reveal() == secret.reveal())
    }

    /// How it became root the last time.
    pub(crate) fn known_root(&self) -> Option<Raised> {
        self.known.clone()
    }

    /// Something else than files has worked as root.
    pub(crate) fn knows_root(&mut self, raised: Raised) {
        self.known = Some(raised);
    }

    /// Who signs in there, by whatever name.
    pub(crate) fn user_name(&self) -> String {
        let user = self.user().map(str::to_owned);
        user.unwrap_or_else(|| self.address.user_name())
    }

    /// From now on the files are those of root.
    pub(crate) fn raise(&self, raised: Raised, cx: &Context<Self>) -> Task<Result<(), Unraised>> {
        let raising = self.asks(|session| session.raise(&raised));
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let files = match raising {
                Some(raising) => raising.await?,
                None => return Err(Unraised::Files(FileError::Lost)),
            };
            let _ = this.update(cx, |this, cx| {
                this.fresh = Some(files);
                this.known = Some(raised.clone());
                this.raised = Some(raised);
                this.refusal = None;
                cx.emit(RightsChanged);
                cx.notify();
            });
            Ok(())
        })
    }

    /// Back to the files of the user. `why` when nobody has asked for it.
    pub(crate) fn lower(&mut self, why: Option<Unraised>, cx: &mut Context<Self>) {
        self.fresh = None;
        self.refusal = why;
        if self.raised.take().is_some() {
            cx.emit(RightsChanged);
            cx.notify();
        }
    }

    pub(crate) fn take_refusal(&mut self) -> Option<Unraised> {
        self.refusal.take()
    }

    fn forget_root(&mut self) {
        (self.raised, self.known, self.fresh) = (None, None, None);
        self.typed = None;
    }

    /// The saved password of root there, and else the one that signs in. Looks into the vault, so
    /// it takes a moment.
    pub(crate) fn root_secrets(&self) -> impl FnOnce() -> [Option<Secret>; 2] + Send + use<> {
        let (vault, user) = (self.settings.vault.clone(), self.user_name());
        let root = Entry::root_of(&user, &self.address);
        let own = Entry::password_of(&user, &self.address);
        let (typed, credential) = (self.typed.clone(), self.settings.credential);
        move || {
            // Without the vault, or behind a master password, the user simply types it.
            let get = |entry: &Entry| vault.get(entry).ok().flatten();
            let of_credential = || {
                let id = credential?;
                let is_password = vault.rules().ok()?.credential(id)?.with == With::Password;
                is_password.then(|| get(&Entry::Credential(id)))?
            };
            let signs_in = typed.or_else(of_credential).or_else(|| get(&own));
            [get(&root), signs_in]
        }
    }

    /// Writes down what `sudo` has taken.
    pub(crate) fn save_root(&self, secret: Secret) -> impl FnOnce() + Send + use<> {
        let vault = self.settings.vault.clone();
        let entry = Entry::root_of(&self.user_name(), &self.address);
        move || {
            // It is only typed again next time.
            let _ = vault.put(&entry, &secret);
        }
    }

    /// Whether anything may be saved at all.
    pub(crate) fn may_save(&self) -> impl FnOnce() -> bool + Send + use<> {
        let vault = self.settings.vault.clone();
        let user = self.user_name();
        let root = Entry::root_of(&user, &self.address);
        let own = Entry::password_of(&user, &self.address);
        move || {
            // "Never for this server" was said about the password that signs in.
            vault.rules().is_ok_and(|rules| {
                [&root, &own]
                    .iter()
                    .all(|entry| rules.policy_for(entry) != Policy::Never)
            })
        }
    }

    fn hear(&mut self, status: Status, cx: &mut Context<Self>) {
        let worked = self.works();
        self.status = status;
        self.is_expected &= !matches!(self.status, Status::Lost { .. });
        self.round += usize::from(!worked && self.works());
        self.since = match self.since {
            Some(since) if worked && self.works() => Some(since),
            _ => self.works().then(Instant::now),
        };
        self.counting = matches!(self.status, Status::Lost { .. }).then(|| {
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            })
        });
        cx.emit(StatusChanged);
        cx.notify();
    }

    /// What worked, and may be saved.
    pub fn offer(&self) -> Option<&Offer> {
        self.offers.first()
    }

    pub fn take_offer(&mut self, cx: &mut Context<Self>) -> Option<Offer> {
        cx.notify();
        (!self.offers.is_empty()).then(|| self.offers.remove(0))
    }

    pub fn transfers(&self) -> &[Transfer] {
        &self.transfers
    }

    /// To change them. `None` while it sleeps.
    pub fn queue(&self) -> Option<&Transfers> {
        self.session.as_ref().map(Session::transfers)
    }

    pub fn is_lost(&self) -> bool {
        matches!(self.status, Status::Lost { .. })
    }

    pub fn dot(&self) -> Dot {
        match self.status {
            Status::Works { .. } => Dot::Full,
            Status::Refused { .. } | Status::Closed => Dot::Hollow,
            _ => Dot::Dashed,
        }
    }

    /// In the list there is room for a word.
    pub fn short_note(&self) -> SharedString {
        match &self.status {
            Status::Works { .. } => self.note(),
            Status::Connecting | Status::SigningIn => "connecting".into(),
            Status::Asks { .. } => "waiting".into(),
            Status::Lost { .. } => "lost".into(),
            Status::Refused { .. } | Status::Closed => SharedString::default(),
        }
    }

    /// In a few words, for the end of the wire.
    pub fn note(&self) -> SharedString {
        match &self.status {
            Status::Connecting => "Connecting…".into(),
            Status::SigningIn => "Signing in…".into(),
            Status::Works { answers_in: None } => "Connected".into(),
            Status::Works {
                answers_in: Some(time),
            } => match time.as_millis() {
                0 => "<1 ms".into(),
                time => format!("{time} ms").into(),
            },
            Status::Asks { .. } => "Waiting for you".into(),
            Status::Lost { .. } => "No answer".into(),
            Status::Refused { .. } | Status::Closed => "Not connected".into(),
        }
    }
}

/// Never "in 0 s", which would look as if it hung.
pub fn seconds_until(next: Instant) -> u64 {
    let rest = next.saturating_duration_since(Instant::now());
    rest.as_millis()
        .div_ceil(1000)
        .max(1)
        .try_into()
        .unwrap_or(u64::MAX)
}

/// Whether something is done that was not before. One answer for all that end together.
fn arrived<'a>(before: &[Transfer], now: &'a [Transfer]) -> Option<&'a Transfer> {
    let is_done = |one: &&Transfer| matches!(one.state, State::Done { .. });
    let before: HashSet<u64> = before.iter().filter(is_done).map(|one| one.id).collect();
    let mut done = now.iter().filter(is_done);
    done.find(|one| !before.contains(&one.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_down_to_one() {
        let now = Instant::now();
        assert_eq!(seconds_until(now), 1);
        assert_eq!(seconds_until(now + Duration::from_millis(4500)), 5);
    }

    #[test]
    fn many_finished_files_do_not_hold_the_window() {
        let one = |id| Transfer {
            id,
            direction: Direction::Down,
            name: String::new(),
            there: rmote_core::RemotePath::new("/"),
            state: State::Done { skipped: 0 },
        };
        let before: Vec<_> = (0..20_000).map(one).collect();
        let mut now = before.clone();
        let start = Instant::now();
        assert_eq!(arrived(&before, &now), None);
        now.push(one(20_000));
        assert_eq!(arrived(&before, &now).unwrap().id, 20_000);
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "{:?}",
            start.elapsed()
        );
    }
}
