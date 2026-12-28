//! A program in its terminal: joins the shell with the screen it prints on.

use std::{
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Instant,
};

use async_channel::{Receiver, Sender};
use futures_lite::future::or;
use gpui_kit::{
    BackgroundExecutor, Context, Entity, EventEmitter, SharedString, Subscription, Task,
};
use rmote_core::{Error, Program, Said, Shell};
use rmote_terminal::{FairMutex, Modes, Screen, ScreenEvent, Size, Snapshot};

use crate::{
    connection::{Connection, StatusChanged},
    theme,
};

/// Where the shell of a terminal comes from.
#[derive(Clone)]
pub enum Source {
    Program(Program),
    Server(Entity<Connection>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// For its server.
    Waits,
    Runs,
    Ended {
        code: Option<u32>,
    },
    NotStarted {
        reason: String,
    },
    /// Together with the connection. A new shell comes with the next one.
    Lost,
}

pub enum TerminalEvent {
    Title,
    /// It has ended, did not start, or was started again.
    State,
    Size,
    /// The program wants this in the clipboard.
    Copy(String),
}

/// What happened since the window looked last. Only the latest of each counts, so a program that
/// talks without end cannot fill the memory.
#[derive(Default)]
struct News {
    title: Option<Option<String>>,
    copy: Option<String>,
    ended: Option<State>,
}

/// So many bytes at once go to the screen. Few of them can already keep it busy for a while.
const PIECE: usize = 1024;

/// Until the window has drawn it.
const FIRST_SIZE: Size = Size {
    columns: 80,
    lines: 24,
};

/// A program can end without tidying up: this leaves its full screen, gives back the mouse, the
/// arrows, the paste and the cursor, and forgets its colours.
const CALM: &[u8] =
    b"\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1006l\x1b[?2004l\
\x1b[?1l\x1b>\x1b[?25h\x1b7\x1b[?6l\x1b[r\x1b8\x1b[4l\x1b[?7h\x1b(B\x0f\x1b[0m\
\x1b]104\x07\x1b]110\x07\x1b]111\x07\x1b]112\x07";

pub struct Terminal {
    source: Source,
    /// The round of the connection in which it had its last shell.
    round: usize,
    screen: Arc<FairMutex<Screen>>,
    /// Unknown until the window has drawn it once. The program starts then.
    size: Option<Size>,
    shell: Option<Arc<Shell>>,
    /// Typed before the program was there.
    waiting: Vec<u8>,
    state: State,
    title: Option<SharedString>,
    running: Option<Task<()>>,
    _subscription: Option<Subscription>,
}

impl EventEmitter<TerminalEvent> for Terminal {}

impl Terminal {
    pub fn start(source: Source, cx: &mut Context<Self>) -> Self {
        let (state, subscription) = match &source {
            Source::Program(_) => (State::Runs, None),
            Source::Server(connection) => {
                let subscription =
                    cx.subscribe(connection, |this, _, _: &StatusChanged, cx| this.go_on(cx));
                (State::Waits, Some(subscription))
            }
        };
        let screen = Screen::new(FIRST_SIZE, theme::terminal_colors());
        Self {
            source,
            round: 0,
            screen: Arc::new(FairMutex::new(screen)),
            size: None,
            shell: None,
            waiting: Vec::new(),
            state,
            title: None,
            running: None,
            _subscription: subscription,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    /// What the program calls itself.
    pub fn title(&self) -> Option<SharedString> {
        self.title.clone()
    }

    /// Its number in Windows, while it runs.
    pub fn process(&self) -> Option<u32> {
        self.shell.as_ref()?.process()
    }

    /// Starts the program once more after its end. What it has said stays above.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Ended { .. } | State::NotStarted { .. }) {
            return;
        }
        match self.source.clone() {
            Source::Program(_) => self.begin(cx),
            Source::Server(connection) => {
                self.state = State::Waits;
                cx.emit(TerminalEvent::State);
                cx.notify();
                connection.update(cx, Connection::reconnect);
                self.go_on(cx);
            }
        }
    }

    /// Asks the server for a shell as soon as it can give one.
    fn go_on(&mut self, cx: &mut Context<Self>) {
        let Source::Server(connection) = &self.source else {
            return;
        };
        let connection = connection.read(cx);
        let is_time = match self.state {
            State::Waits => true,
            // What took the shell away may not have reached the connection yet.
            State::Lost => connection.round() > self.round,
            _ => false,
        };
        if is_time && connection.works() && self.size.is_some() {
            self.round = connection.round();
            self.begin(cx);
        }
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.state = State::Runs;
        self.title = None;
        if let Some(size) = self.size {
            self.running = Some(self.run(size, cx));
        }
        cx.emit(TerminalEvent::State);
        cx.notify();
    }

    pub fn size(&self) -> Size {
        self.size.unwrap_or(FIRST_SIZE)
    }

    /// Called while the window is drawn, like `resize`.
    pub fn scroll_to(&mut self, offset: usize) {
        self.screen.lock().scroll_to(offset);
    }

    pub fn modes(&self) -> Modes {
        self.screen.lock().modes()
    }

    /// Some programs want to know whether the user is with them.
    pub fn tell_focus(&mut self, is_here: bool, _: &mut Context<Self>) {
        if let Some(shell) = self.shell.as_ref().filter(|_| self.modes().reports_focus) {
            let bytes: &[u8] = if is_here { b"\x1b[I" } else { b"\x1b[O" };
            let _ = shell.write(bytes.to_vec());
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.screen.lock().snapshot()
    }

    /// Changes what is in sight or selected.
    pub fn look<T>(&mut self, act: impl FnOnce(&mut Screen) -> T, cx: &mut Context<Self>) -> T {
        cx.notify();
        act(&mut self.screen.lock())
    }

    /// What was typed or pasted, so the end of the text comes into sight.
    pub fn send(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.look(
            |screen| {
                screen.scroll_to_end();
                screen.clear_selection();
            },
            cx,
        );
        self.tell(bytes);
    }

    /// Passes something on without touching what is in sight.
    pub fn tell(&mut self, bytes: Vec<u8>) {
        if self.state != State::Runs {
            return;
        }
        match &self.shell {
            // When it has ended just now the news of it is on its way.
            Some(shell) => drop(shell.write(bytes)),
            None => self.waiting.extend(bytes),
        }
    }

    /// Called while the window is drawn, so it asks for no other drawing.
    pub fn resize(&mut self, size: Size, cx: &mut Context<Self>) {
        let before = self.size.replace(size);
        if before == Some(size) {
            return;
        }
        self.screen.lock().resize(size);
        cx.emit(TerminalEvent::Size);
        if before.is_none() {
            match self.source {
                Source::Program(_) => self.running = Some(self.run(size, cx)),
                Source::Server(_) => self.go_on(cx),
            }
        } else if let Some(shell) = &self.shell {
            // An ended program does not care.
            let _ = shell.resize(size.columns, size.lines);
        }
    }

    fn run(&self, size: Size, cx: &mut Context<Self>) -> Task<()> {
        let screen = self.screen.clone();
        // Windows takes its time to start a program, more so with a virus scanner.
        let starting = match self.source.clone() {
            Source::Program(program) => cx
                .background_executor()
                .spawn(async move { Shell::start(&program, size.columns, size.lines) }),
            Source::Server(connection) => cx
                .background_executor()
                .spawn(connection.read(cx).shell(size.columns, size.lines)),
        };
        cx.spawn(async move |this, cx| {
            let (shell, said) = match starting.await {
                Ok(started) => started,
                Err(Error::Lost) => {
                    let _ = this.update(cx, |this, cx| this.end(State::Lost, cx));
                    return;
                }
                Err(error) => {
                    let state = State::NotStarted {
                        reason: error.to_string(),
                    };
                    let _ = this.update(cx, |this, cx| this.end(state, cx));
                    return;
                }
            };
            let shell = Arc::new(shell);
            let news = Arc::new(Mutex::new(News::default()));
            let (wake, woken) = async_channel::bounded(1);
            let reader = Reader {
                said,
                screen,
                shell: Arc::downgrade(&shell),
                news: news.clone(),
                wake,
                timers: cx.background_executor().clone(),
            };
            let reading = cx.background_executor().spawn(reader.read());
            if this.update(cx, |this, _| this.adopt(shell, size)).is_err() {
                return;
            }
            while woken.recv().await.is_ok() {
                let news =
                    std::mem::take(&mut *news.lock().unwrap_or_else(PoisonError::into_inner));
                if this.update(cx, |this, cx| this.hear(news, cx)).is_err() {
                    return;
                }
            }
            reading.await;
        })
    }

    fn adopt(&mut self, shell: Arc<Shell>, started_with: Size) {
        // It went on while the program was starting.
        if let Some(size) = self.size.filter(|size| *size != started_with) {
            let _ = shell.resize(size.columns, size.lines);
        }
        if !self.waiting.is_empty() {
            let _ = shell.write(std::mem::take(&mut self.waiting));
        }
        self.shell = Some(shell);
    }

    fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        if let Some(title) = news.title {
            self.title = title.map(SharedString::from);
            cx.emit(TerminalEvent::Title);
        }
        if let Some(text) = news.copy {
            cx.emit(TerminalEvent::Copy(text));
        }
        if let Some(state) = news.ended {
            self.end(state, cx);
        }
        cx.notify();
    }

    fn end(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        {
            let mut screen = self.screen.lock();
            // It may have ended in the middle of a picture. Its last words often say why.
            screen.show_held_back();
            screen.feed(CALM);
            if self.state == State::Lost {
                // The next shell begins below.
                screen.feed(b"\r\n");
            }
        }
        self.shell = None;
        self.waiting.clear();
        cx.emit(TerminalEvent::State);
        cx.notify();
        self.go_on(cx);
    }
}

/// Puts what the program says on the screen, away from the thread of the window.
struct Reader {
    said: Receiver<Said>,
    screen: Arc<FairMutex<Screen>>,
    /// The terminal owns the program: reading must not keep it alive.
    shell: Weak<Shell>,
    news: Arc<Mutex<News>>,
    /// Holds one call at most: many pieces make one drawing.
    wake: Sender<()>,
    timers: BackgroundExecutor,
}

impl Reader {
    async fn read(self) {
        while let Some(events) = self.next().await {
            self.pass_on(events);
            // Full means that the window will look anyway.
            let _ = self.wake.try_send(());
        }
        let _ = self.wake.try_send(());
    }

    /// The lock is held for a small piece only: the window needs it, too.
    async fn next(&self) -> Option<Vec<ScreenEvent>> {
        let held_back = self.screen.lock().holds_back_until();
        let said = match held_back {
            Some(until) => {
                let rest = until.saturating_duration_since(Instant::now());
                or(async { Some(self.said.recv().await) }, async {
                    self.timers.timer(rest).await;
                    None
                })
                .await
            }
            None => Some(self.said.recv().await),
        };
        match said {
            None => Some(self.screen.lock().show_held_back()),
            Some(Ok(Said::Bytes(bytes))) => {
                let mut events = Vec::new();
                for piece in bytes.chunks(PIECE) {
                    events.extend(self.screen.lock().feed(piece));
                }
                Some(events)
            }
            Some(Ok(Said::Ended { code })) => {
                self.news().ended = Some(State::Ended { code });
                None
            }
            Some(Ok(Said::Lost)) => {
                self.news().ended = Some(State::Lost);
                None
            }
            Some(Err(_)) => None,
        }
    }

    fn pass_on(&self, events: Vec<ScreenEvent>) {
        for event in events {
            match event {
                ScreenEvent::Reply(bytes) => {
                    if let Some(shell) = self.shell.upgrade() {
                        let _ = shell.write(bytes);
                    }
                }
                ScreenEvent::Title(title) => self.news().title = Some(title),
                ScreenEvent::Copy(text) => self.news().copy = Some(text),
                ScreenEvent::Bell => {}
            }
        }
    }

    fn news(&self) -> std::sync::MutexGuard<'_, News> {
        self.news.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
