//! A connection to a server, as the window sees it. The tabs on one server share it, and it ends
//! with the last of them.

use std::time::{Duration, Instant};

use gpui_kit::{AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity};
use rmote_core::{
    Address, Answer, Error, FileError, Files, Host, Question, Said, Session, Settings, Shell,
    Status, Transfer, Transfers,
};

use crate::{controls::Dot, transfer_list::Moved};

pub struct Connection {
    address: Address,
    /// Its number in the list of servers.
    host: Option<u64>,
    /// As the list calls it.
    name: SharedString,
    /// `None` while it sleeps.
    session: Option<Session>,
    settings: Settings,
    /// The settings have changed since the session began.
    is_stale: bool,
    status: Status,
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
}

/// It has another status.
pub struct StatusChanged;

impl EventEmitter<StatusChanged> for Connection {}

impl Connection {
    /// `host` is its number and its name in the list, if it is there.
    pub fn open(
        address: Address,
        host: Option<(u64, String)>,
        settings: Settings,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::asleep(address, host, settings);
        this.wake(cx);
        this
    }

    /// Remembered from last time. It sends nothing until the user wants it.
    pub fn asleep(address: Address, host: Option<(u64, String)>, settings: Settings) -> Self {
        let name = host.as_ref().map_or(&address.host, |(_, name)| name);
        Self {
            name: name.clone().into(),
            host: host.map(|(id, _)| id),
            address,
            session: None,
            settings,
            is_stale: false,
            status: Status::Closed,
            round: 0,
            is_expected: true,
            counting: None,
            hearing: None,
            transfers: Vec::new(),
            watching: None,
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
        // The session has it now.
        self.settings.first = None;
        self.session = Some(session);
        self.is_stale = false;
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

    pub fn is_asleep(&self) -> bool {
        self.session.is_none()
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn works(&self) -> bool {
        matches!(self.status, Status::Works { .. })
    }

    /// It has ended, and only the user can begin it again.
    pub fn is_over(&self) -> bool {
        matches!(self.status, Status::Refused { .. } | Status::Closed)
    }

    pub fn question(&self) -> Option<&Question> {
        match &self.status {
            Status::Asks(question) => Some(question),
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

    /// The server was edited in the list. One that works stays where it is: programs run there.
    pub fn adopt(&mut self, host: &Host, cx: &mut Context<Self>) {
        let is_elsewhere = self.address != host.address;
        if is_elsewhere && self.works() {
            // From now on the name belongs to another machine.
            self.host = None;
            self.rename(&self.address.host.clone(), cx);
            return;
        }
        self.rename(&host.name, cx);
        if !is_elsewhere && self.settings.way == host.way {
            return;
        }
        self.address = host.address.clone();
        self.settings.way = host.way.clone();
        if self.works() {
            self.is_stale = true;
        } else {
            self.sleep(cx);
        }
    }

    /// Whatever it was doing does not count any more.
    fn sleep(&mut self, cx: &mut Context<Self>) {
        self.hearing = None;
        self.watching = None;
        self.transfers.clear();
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

    pub fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        if self.question().is_some() {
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
            if self.is_stale {
                self.session = None;
            }
            match &self.session {
                Some(session) => session.reconnect(),
                None => self.wake(cx),
            }
            self.hear(Status::Connecting, cx);
        }
    }

    /// Also when it still works, or seems to.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if self.is_stale {
            self.sleep(cx);
        }
        if let Some(session) = self.session.as_ref().filter(|_| !self.is_over()) {
            session.close();
            session.reconnect();
            self.is_expected = true;
            self.hear(Status::Connecting, cx);
        } else {
            self.reconnect(cx);
        }
    }

    pub fn shell(
        &self,
        columns: u16,
        lines: u16,
    ) -> impl Future<Output = Result<(Shell, async_channel::Receiver<Said>), Error>> + Send + use<>
    {
        let shell = self.session.as_ref().map(|it| it.shell(columns, lines));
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

    fn hear(&mut self, status: Status, cx: &mut Context<Self>) {
        let worked = self.works();
        self.status = status;
        self.is_expected &= !matches!(self.status, Status::Lost { .. });
        self.round += usize::from(!worked && self.works());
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
            Status::Asks(_) => "waiting".into(),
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
            Status::Asks(_) => "Waiting for you".into(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_down_to_one() {
        let now = Instant::now();
        assert_eq!(seconds_until(now), 1);
        assert_eq!(seconds_until(now + Duration::from_millis(4500)), 5);
    }
}
