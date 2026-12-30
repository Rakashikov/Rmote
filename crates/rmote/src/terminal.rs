//! A program in its terminal: joins the shell with the screen it prints on.

use std::{
    pin::Pin,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_channel::{Receiver, RecvError, Sender};
use futures_lite::future::{or, pending};
use gpui_kit::{
    App, AppContext as _, AsyncApp, BackgroundExecutor, Context, Entity, EventEmitter,
    SharedString, Subscription, Task, WeakEntity,
};
use rmote_core::{
    Done, Error, Health, Helper, Hold, Picture, Program, RemotePath, Said, Scheme, Seen, Shell,
    ShellKind, TerminalOptions, hook_here, may_be_kept, new_word,
};
use rmote_terminal::{
    Back, Block, FairMutex, Key, Line, Link, Modes, Mouse, Screen, ScreenEvent, Size, Snapshot,
    Spot, paste, press,
};

use crate::{
    completing::Edit,
    connection::{Connection, StatusChanged},
    greeting::{Facts, greeting},
    hooking::{Act, Hooking, Look, Typed},
    recording::Recording,
    remembering::{self, Remembered, Whose},
    settings::{self, Held},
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
    /// The server has given it a shell, and may have said how it is.
    Arrived(Option<Seen>),
    Size,
    /// The program wants this in the clipboard.
    Copy(String),
    /// The shell is in this folder now.
    Folder(Vec<u8>),
    /// Something beside the program does not work.
    Trouble(SharedString),
    /// Something would work better.
    Advice(SharedString),
    /// A command of the shell is over.
    Finished(Finished),
    /// It is again where it was, with so many lines that came meanwhile.
    Back(usize),
    /// It was to outlive the connection, but it will not.
    NotKept(SharedString),
}

/// A command that is over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    pub command: String,
    /// Where it was typed.
    pub folder: Option<Vec<u8>>,
    /// `None` when the shell did not tell.
    pub code: Option<i32>,
    pub lasted: Duration,
}

/// So many can end between two looks of the window. A person does not type that fast.
const FINISHED: usize = 100;

/// What happened since the window looked last. Only the latest of each counts, so a program that
/// talks without end cannot fill the memory.
#[derive(Default)]
struct News {
    title: Option<Option<String>>,
    copy: Option<String>,
    folder: Option<(String, Vec<u8>)>,
    trouble: Option<String>,
    ended: Option<State>,
    /// How many lines are new after a return.
    back: Option<usize>,
    not_kept: Option<String>,
    /// Somebody else has its session now, which lives on.
    is_taken: bool,
    /// tmux did not wait for it. The session is there.
    is_behind: bool,
    finished: Vec<Finished>,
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

const TAKEN: &str =
    "\r\n\x1b[2mThis session goes on in another window or on another computer.\x1b[0m\r\n";
const GONE: &str = "\x1b[2mThe session from before is gone. This is a new one.\x1b[0m";

/// The same for the one who draws.
fn back(picture: Picture) -> Back {
    let Picture {
        lines,
        rows,
        full,
        cursor,
        modes,
    } = picture;
    Back {
        lines,
        rows,
        full,
        cursor,
        modes,
    }
}

/// A shell that is on its way, and what it says.
type Starting = Task<Result<(Shell, Receiver<Said>), Error>>;

pub struct Terminal {
    source: Source,
    options: TerminalOptions,
    /// Its shell on a server begins here.
    folder: Option<RemotePath>,
    /// Lines that go to the program one after the other.
    pasting: Option<Task<()>>,
    /// The program knows that it is a paste, and waits for the end of it.
    is_marked: bool,
    /// The first one that the shell has named. Others are further away.
    computer: Option<String>,
    /// It has said where one is.
    is_greeted: bool,
    /// What it is going to say, and what the server still has to tell for it.
    welcome: Option<(Facts, Task<Option<Health>>)>,
    /// The round of the connection in which it had its last shell.
    round: usize,
    screen: Arc<FairMutex<Screen>>,
    /// Unknown until the window has drawn it once. The program starts then.
    size: Option<Size>,
    shell: Option<Arc<Shell>>,
    /// Typed before the program was there.
    waiting: Vec<u8>,
    /// What stands on the line of the shell because of the user. Held while anything is written.
    typed: Arc<Mutex<Typed>>,
    /// By which the marks of this shell are known.
    word: Option<String>,
    /// The word of its session on the server, if that outlives the connection.
    kept: Option<String>,
    /// That one ends together with this terminal.
    ends: bool,
    /// How many shells it has had. One that was there before it counts, too.
    shells: usize,
    /// To whoever reads what the shell says.
    asks: Option<Sender<Ask>>,
    state: State,
    title: Option<SharedString>,
    /// The commands of a server that is not in the list.
    remembered: Option<Entity<Remembered>>,
    running: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TerminalEvent> for Terminal {}

impl Terminal {
    pub fn start(source: Source, options: TerminalOptions, cx: &mut Context<Self>) -> Self {
        let (state, subscription) = match &source {
            Source::Program(_) => (State::Runs, None),
            Source::Server(connection) => {
                let subscription =
                    cx.subscribe(connection, |this, _, _: &StatusChanged, cx| this.go_on(cx));
                (State::Waits, Some(subscription))
            }
        };
        let choices = settings::get(cx);
        let scheme = options.colors.unwrap_or(choices.scheme);
        let mut screen = Screen::new(FIRST_SIZE, theme::terminal_colors(scheme));
        screen.set_cursor(choices.cursor.shape());
        let dressing = cx.observe_global::<Held>(|this, cx| {
            this.dress(cx);
            cx.notify();
        });
        Self {
            source,
            options,
            folder: None,
            pasting: None,
            is_marked: false,
            computer: None,
            is_greeted: false,
            welcome: None,
            round: 0,
            screen: Arc::new(FairMutex::new(screen)),
            size: None,
            shell: None,
            waiting: Vec::new(),
            word: None,
            kept: None,
            ends: false,
            shells: 0,
            typed: Arc::default(),
            asks: None,
            state,
            title: None,
            remembered: None,
            running: None,
            _subscriptions: subscription.into_iter().chain([dressing]).collect(),
        }
    }

    pub fn options(&self) -> &TerminalOptions {
        &self.options
    }

    /// The look changes at once. The file and the kind count from the next shell on.
    pub fn set_options(&mut self, options: TerminalOptions, cx: &mut Context<Self>) {
        if self.options != options {
            self.options = options;
            self.dress(cx);
            cx.notify();
        }
    }

    /// Its own colours, or those of the settings.
    pub fn scheme(&self, cx: &App) -> Scheme {
        let own = self.options.colors;
        own.unwrap_or_else(|| settings::get(cx).scheme)
    }

    /// Before it has begun.
    pub fn begin_in(&mut self, folder: RemotePath) {
        self.folder = Some(folder);
    }

    /// Before it has begun: goes on with a session that is on the server.
    pub fn come_back_to(&mut self, word: String) {
        self.kept = Some(word);
        self.is_greeted = true;
        self.shells = 1;
    }

    /// The session that will stay on the server without this terminal.
    pub fn kept(&self) -> Option<&str> {
        self.kept.as_deref().filter(|_| !self.ends)
    }

    /// Whether the session ends when this terminal is closed.
    pub(crate) fn set_ends(&mut self, ends: bool) {
        self.ends = ends;
    }

    /// The one that ends with it.
    pub(crate) fn ending(&self) -> Option<&str> {
        self.kept.as_deref().filter(|_| self.ends)
    }

    /// Its first shell has just begun, and nothing was done there yet. Never one that somebody came
    /// back to: programs may run in it.
    pub(crate) fn is_new(&self, cx: &App) -> bool {
        let has_command = match &self.source {
            Source::Program(_) => true,
            Source::Server(connection) => connection.read(cx).has_command(),
        };
        if self.shells != 1 || has_command {
            return false;
        }
        let typed = self.typed.lock().unwrap_or_else(PoisonError::into_inner);
        self.shell.is_some() && !typed.is_used() && self.last_block().is_none()
    }

    /// Leaves its own session for another one, and says which it was.
    pub(crate) fn switch_to(&mut self, word: String, cx: &mut Context<Self>) -> Option<String> {
        (self.running, self.shell, self.asks) = (None, None, None);
        self.stop_pasting();
        self.waiting.clear();
        let before = self.kept.replace(word);
        self.is_greeted = true;
        self.word = None;
        self.screen.lock().feed(b"\x1bc\x1b[3J");
        self.begin(cx);
        before
    }

    fn keeps(&self, cx: &App) -> bool {
        match &self.source {
            Source::Program(_) => false,
            Source::Server(connection) => {
                let own = connection.read(cx).options().keeps;
                self.kept.is_some() || own.unwrap_or(settings::get(cx).keeps)
            }
        }
    }

    fn dress(&self, cx: &App) {
        let colors = theme::terminal_colors(self.scheme(cx));
        let mut screen = self.screen.lock();
        screen.set_colors(colors);
        screen.set_cursor(settings::get(cx).cursor.shape());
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
            let round = connection.round();
            // After a loss the old words are still above.
            let is_first = !std::mem::replace(&mut self.is_greeted, true);
            self.welcome = (is_first && settings::get(cx).greets).then(|| {
                let record = self.options.log.as_ref();
                let record = record.map(|path| path.display().to_string());
                let looking = cx.background_executor().spawn(connection.health());
                (connection.facts(record), looking)
            });
            self.round = round;
            self.begin(cx);
        }
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.state = State::Runs;
        self.title = None;
        self.computer = None;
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
        Modes {
            backspace_is_h: self.options.backspace_is_h,
            ..self.screen.lock().modes()
        }
    }

    /// Some programs want to know whether the user is with them.
    pub fn tell_focus(&mut self, is_here: bool, _: &mut Context<Self>) {
        if let Some(shell) = self.shell.as_ref().filter(|_| self.modes().reports_focus) {
            let bytes: &[u8] = if is_here { b"\x1b[I" } else { b"\x1b[O" };
            let _ = shell.write(bytes.to_vec());
        }
    }

    /// Whether something in it waits for a password, as far as one can see.
    pub fn asks_for_secret(&self) -> bool {
        self.screen.lock().asks_for_secret()
    }

    pub fn is_at_end(&self) -> bool {
        self.screen.lock().offset() == 0
    }

    /// What can be opened at this place.
    pub fn link_at(&self, spot: Spot) -> Option<Link> {
        self.screen.lock().link_at(spot)
    }

    /// The command under the mouse, unless a program wants the mouse for itself.
    pub fn block_at(&self, row: u16) -> Option<u64> {
        let screen = self.screen.lock();
        let is_free = screen.modes().mouse == Mouse::Off;
        is_free.then(|| screen.block_at(row)).flatten()
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut snapshot = self.screen.lock().snapshot();
        // A program that fills the screen has colours of its own.
        if self.options.highlights && !snapshot.modes.alt_screen {
            snapshot.color_words();
        }
        snapshot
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

    /// What `paste` has made of a text. Old devices lose letters when all of it comes at once.
    pub fn send_pasted(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        const START: &[u8] = b"\x1b[200~";
        let delay = self.options.paste_delay.filter(|delay| *delay > 0);
        let mut lines = bytes
            .split_inclusive(|byte| *byte == b'\r')
            .map(<[u8]>::to_vec);
        let (Some(delay), Some(first)) = (delay, lines.next()) else {
            self.send(bytes, cx);
            return;
        };
        let lines: Vec<_> = lines.collect();
        let is_marked = first.starts_with(START) && !lines.is_empty();
        self.stop_pasting();
        self.send(first, cx);
        let delay = Duration::from_millis(delay.into());
        self.pasting = Some(cx.spawn(async move |this, cx| {
            // Whoever stops it in the middle leaves a paste without an end.
            for line in lines {
                cx.background_executor().timer(delay).await;
                if this.update(cx, |this, _| this.tell(line)).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, _| (this.pasting, this.is_marked) = (None, false));
        }));
        self.is_marked = is_marked;
    }

    pub fn is_pasting(&self) -> bool {
        self.pasting.is_some()
    }

    pub fn stop_pasting(&mut self) {
        if self.pasting.take().is_some() && std::mem::take(&mut self.is_marked) {
            self.tell(b"\x1b[201~".to_vec());
        }
    }

    /// Passes something on without touching what is in sight.
    pub fn tell(&mut self, bytes: Vec<u8>) {
        if self.state != State::Runs {
            return;
        }
        match &self.shell {
            // When it has ended just now the news of it is on its way.
            Some(shell) => write_typed(&self.typed, shell, bytes),
            None => self.waiting.extend(bytes),
        }
    }

    /// Whether the shell tells where its commands begin and how they end.
    pub fn knows_commands(&self) -> bool {
        self.screen.lock().knows_commands()
    }

    /// One of the commands whose lines are still here.
    pub fn block(&self, id: u64) -> Option<Block> {
        let screen = self.screen.lock();
        screen.blocks().iter().find(|block| block.id == id).cloned()
    }

    /// The last command, whether it is over or not.
    pub fn last_block(&self) -> Option<u64> {
        self.screen.lock().blocks().last().map(|block| block.id)
    }

    /// What the user is typing, while the shell waits for a command.
    pub fn line(&self) -> Option<Line> {
        self.screen.lock().line()
    }

    pub fn is_at_prompt(&self) -> bool {
        self.state == State::Runs && self.line().is_some()
    }

    /// Where the shell is, as it has told.
    pub fn folder(&self) -> Option<Vec<u8>> {
        self.screen.lock().folder().map(<[u8]>::to_vec)
    }

    /// Letters for the command line. They can never end it.
    pub fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let letters = text.chars().filter(|letter| !letter.is_control());
        self.send(letters.collect::<String>().into_bytes(), cx);
    }

    /// Takes everything off the command line that is there.
    pub fn clear_line(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.line() else {
            return;
        };
        let count = line.text.chars().count();
        let mut bytes = self.keys("right", count.saturating_sub(line.cursor));
        bytes.extend(self.keys("backspace", count));
        if !bytes.is_empty() {
            self.send(bytes, cx);
        }
    }

    /// Somebody who knows what a command line can go on with.
    pub(crate) fn helper(&self, cx: &App) -> Pin<Box<dyn Future<Output = Option<Helper>> + Send>> {
        match &self.source {
            Source::Server(connection) => Box::pin(connection.read(cx).helper()),
            Source::Program(program) => Box::pin(program.helper()),
        }
    }

    pub(crate) fn advise(&mut self, what: SharedString, cx: &mut Context<Self>) {
        cx.emit(TerminalEvent::Advice(what));
    }

    pub(crate) fn edit(&mut self, edit: &Edit, cx: &mut Context<Self>) {
        let mut bytes = self.keys("right", edit.right);
        bytes.extend(self.keys("backspace", edit.delete));
        let letters = edit.text.chars().filter(|letter| !letter.is_control());
        bytes.extend(letters.collect::<String>().into_bytes());
        self.send(bytes, cx);
    }

    fn keys(&self, name: &str, count: usize) -> Vec<u8> {
        let held = rmote_terminal::Held::default();
        let key = Key {
            name,
            text: None,
            held,
        };
        let bytes = press(&key, self.modes()).unwrap_or_default();
        bytes.repeat(count)
    }

    /// The commands that were used here before. Those of a server that is not in the list are gone
    /// together with the terminal.
    pub fn remembered(&mut self, cx: &mut Context<Self>) -> Entity<Remembered> {
        let whose = match &self.source {
            Source::Program(program) => Some(Whose::Local(program.name.clone())),
            Source::Server(connection) => connection.read(cx).host().map(Whose::Server),
        };
        match whose {
            Some(whose) => remembering::of(&whose, cx),
            None => {
                let own = &mut self.remembered;
                own.get_or_insert_with(|| cx.new(|_| Remembered::for_now()))
                    .clone()
            }
        }
    }

    fn remember(&mut self, finished: &Finished, cx: &mut Context<Self>) {
        if !settings::get(cx).remembers || !may_be_kept(&finished.command) {
            return;
        }
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        let folder = finished.folder.as_ref();
        let done = Done {
            command: finished.command.clone(),
            folder: folder.map(|folder| String::from_utf8_lossy(folder).into_owned()),
            at: since.unwrap_or_default().as_secs(),
            code: finished.code,
            lasted: finished.lasted.as_secs(),
            times: 1,
        };
        self.remembered(cx)
            .update(cx, |remembered, cx| remembered.add(done, cx));
    }

    /// The last command that is over.
    pub fn last_finished(&self) -> Option<u64> {
        let screen = self.screen.lock();
        let mut blocks = screen.blocks().iter().rev();
        blocks.find(|block| block.end.is_some()).map(|it| it.id)
    }

    /// Puts a command on the line, as if it had been typed, without running it. Only when the shell
    /// waits for one.
    pub fn type_command(&mut self, command: &str, cx: &mut Context<Self>) -> bool {
        let command = command.trim_end();
        let (is_free, modes) = {
            let screen = self.screen.lock();
            (screen.line().is_some(), screen.modes())
        };
        // Without its marks every line of a paste would run.
        let is_safe = modes.bracketed_paste || !command.contains(['\n', '\r']);
        if command.is_empty() || !is_free || !is_safe {
            return false;
        }
        self.send(paste(command, modes), cx);
        true
    }

    /// The user has gone into another shell, whose commands are to be marked, too.
    pub fn hook_here(&self) {
        // The keys would go to the program in sight, and no other local shell knows the line.
        let is_known = !matches!(&self.source, Source::Program(program) if !program.is_wsl());
        if !is_known || self.modes().alt_screen {
            return;
        }
        if let (Source::Program(_), Some(shell), Some(word)) =
            (&self.source, &self.shell, &self.word)
        {
            // The console of Windows has a picture of its own, in which nothing can be hidden.
            let line = hook_here(word).trim_end().to_owned() + "; clear\r";
            write_typed(&self.typed, shell, line.into_bytes());
        } else if let Some(asks) = &self.asks {
            let _ = asks.try_send(Ask::HookHere);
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

    fn run(&mut self, size: Size, cx: &mut Context<Self>) -> Task<()> {
        let welcome = self.welcome.take();
        let is_server = matches!(self.source, Source::Server(_));
        let comes_back = self.kept.is_some();
        self.shells += 1;
        let word = self.kept.clone().or_else(new_word);
        // This screen may have heard it before the connection was lost.
        if let Some(word) = word.as_ref().filter(|_| !comes_back || self.word != word) {
            self.screen.lock().listen_for(word.clone());
        }
        let hold = word.clone().filter(|_| self.keeps(cx)).map(|word| Hold {
            word,
            comes_back,
            // The line that says so if it is gone.
            above: 1,
        });
        let typed = Arc::<Mutex<Typed>>::default();
        self.typed = typed.clone();
        self.word.clone_from(&word);
        let (asks, asked) = async_channel::bounded(4);
        self.asks = Some(asks.clone());
        let marks = self.options.marks.unwrap_or(settings::get(cx).marks);
        if let Source::Server(connection) = &self.source
            && marks
        {
            let kind = connection.read(cx).asks_for_shell();
            let telling = async move {
                let _ = asks.send(Ask::Kind(kind.await)).await;
            };
            cx.background_executor().spawn(telling).detach();
        }
        let (screen, log) = (self.screen.clone(), self.options.log.clone());
        // Windows takes its time to start a program, more so with a virus scanner.
        let starting = match self.source.clone() {
            Source::Program(program) => {
                let word = word.clone().filter(|_| marks);
                Some(cx.background_executor().spawn(async move {
                    Shell::start(&program, size.columns, size.lines, word.as_deref())
                }))
            }
            // It has to know what stands above it, so the greeting comes first.
            Source::Server(_) if hold.is_some() => None,
            Source::Server(_) => self.ask_for_shell(size, None, cx),
        };
        cx.spawn(async move |this, cx| {
            let mut seen = None;
            let mut welcome = welcome;
            if hold.is_some()
                && let Some(welcome) = welcome.take()
            {
                seen = greet(&this, welcome, cx).await;
            }
            let is_kept = hold.is_some();
            let starting = match starting {
                Some(starting) => Some(starting),
                None => this
                    .update(cx, |this, cx| {
                        let hold = hold.map(|hold| Hold {
                            above: match comes_back {
                                true => hold.above,
                                false => this.screen.lock().row(),
                            },
                            ..hold
                        });
                        this.ask_for_shell(size, hold, cx)
                    })
                    .ok()
                    .flatten(),
            };
            let Some(starting) = starting else {
                return;
            };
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
            if let Some(welcome) = welcome {
                // What the shell says meanwhile waits in its line.
                seen = greet(&this, welcome, cx).await;
            }
            if is_server {
                let _ = this.update(cx, |_, cx| cx.emit(TerminalEvent::Arrived(seen)));
            }
            let shell = Arc::new(shell);
            let news = Arc::new(Mutex::new(News::default()));
            let (wake, woken) = async_channel::bounded(1);
            let (notes, waker): (_, Sender<()>) = (news.clone(), wake.clone());
            let recording = log.map(|path| {
                Recording::start(path, move |why| {
                    let mut news = notes.lock().unwrap_or_else(PoisonError::into_inner);
                    news.trouble = Some(why);
                    let _ = waker.try_send(());
                })
            });
            let reader = Reader {
                said,
                screen,
                recording,
                shell: Arc::downgrade(&shell),
                news: news.clone(),
                wake,
                timers: cx.background_executor().clone(),
                hooking: Hooking::new(word.clone().unwrap_or_default()),
                word: word.clone(),
                waits: is_kept && comes_back,
                kind: None,
                is_kept,
                typed,
                asked,
            };
            let reading = cx.background_executor().spawn(reader.read());
            let adopted = this.update(cx, |this, _| {
                this.kept = word.filter(|_| is_kept);
                this.adopt(shell, size);
            });
            if adopted.is_err() {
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

    fn ask_for_shell(&self, size: Size, hold: Option<Hold>, cx: &App) -> Option<Starting> {
        let Source::Server(connection) = &self.source else {
            return None;
        };
        let (kind, folder) = (&self.options.kind, self.folder.as_ref());
        let shell = connection.read(cx).shell(size, kind, folder, hold);
        Some(cx.background_executor().spawn(shell))
    }

    fn adopt(&mut self, shell: Arc<Shell>, started_with: Size) {
        // It went on while the program was starting.
        if let Some(size) = self.size.filter(|size| *size != started_with) {
            let _ = shell.resize(size.columns, size.lines);
        }
        if !self.waiting.is_empty() {
            write_typed(&self.typed, &shell, std::mem::take(&mut self.waiting));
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
        if let Some((computer, path)) = news.folder {
            let is_near = matches!(&*computer, "" | "localhost");
            if is_near || *self.computer.get_or_insert_with(|| computer.clone()) == computer {
                cx.emit(TerminalEvent::Folder(path));
            }
        }
        for finished in news.finished {
            self.remember(&finished, cx);
            cx.emit(TerminalEvent::Finished(finished));
        }
        if let Some(why) = news.trouble {
            cx.emit(TerminalEvent::Trouble(why.into()));
        }
        if let Some(why) = news.not_kept {
            self.kept = None;
            cx.emit(TerminalEvent::NotKept(why.into()));
        }
        if let Some(lines) = news.back {
            cx.emit(TerminalEvent::Back(lines));
        }
        if let Some(state) = news.ended {
            if state != State::Lost && !news.is_taken {
                self.kept = None;
            }
            if news.is_behind {
                // The connection still works, so nothing else would tell when to go on.
                self.round = 0;
            }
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
            // One that is kept will be the same again.
            let stays = self.state == State::Lost && self.kept.is_some();
            if !stays {
                screen.feed(CALM);
            }
            if self.state == State::Lost && !stays {
                // The next shell begins below.
                screen.feed(b"\r\n");
            }
        }
        (self.shell, self.asks) = (None, None);
        (self.pasting, self.is_marked) = (None, false);
        self.waiting.clear();
        cx.emit(TerminalEvent::State);
        cx.notify();
        self.go_on(cx);
    }
}

/// What stands on the screen before the shell, and how the server is.
async fn greet(
    this: &WeakEntity<Terminal>,
    (mut facts, looking): (Facts, Task<Option<Health>>),
    cx: &mut AsyncApp,
) -> Option<Seen> {
    facts.health = looking.await;
    let _ = this.update(cx, |this, _| {
        let words = greeting(&facts, this.size());
        this.screen.lock().feed(&words);
    });
    facts.health.as_ref().map(Health::seen)
}

/// Nobody else writes in between, so what was noted is what the shell gets.
fn write_typed(typed: &Mutex<Typed>, shell: &Shell, bytes: Vec<u8>) {
    let mut typed = typed.lock().unwrap_or_else(PoisonError::into_inner);
    typed.note(&bytes);
    let _ = shell.write(bytes);
}

/// What whoever reads has to know.
enum Ask {
    /// Which shell it is.
    Kind(Option<ShellKind>),
    HookHere,
}

/// What comes next for whoever reads.
enum Next {
    Said(Result<Said, RecvError>),
    Asked(Result<Ask, RecvError>),
    Time,
}

/// Puts what the program says on the screen, away from the thread of the window.
struct Reader {
    said: Receiver<Said>,
    screen: Arc<FairMutex<Screen>>,
    recording: Option<Recording>,
    /// The terminal owns the program: reading must not keep it alive.
    shell: Weak<Shell>,
    news: Arc<Mutex<News>>,
    /// Holds one call at most: many pieces make one drawing.
    wake: Sender<()>,
    timers: BackgroundExecutor,
    hooking: Hooking,
    /// By which the marks of the shell are known.
    word: Option<String>,
    /// Nobody knows yet whether its session is there still.
    waits: bool,
    /// Which shell it is, as soon as the server has told.
    kind: Option<ShellKind>,
    /// tmux stands in between, and answers what programs ask of a terminal.
    is_kept: bool,
    typed: Arc<Mutex<Typed>>,
    asked: Receiver<Ask>,
}

impl Reader {
    async fn read(mut self) {
        while let Some(events) = self.next().await {
            self.pass_on(events);
            // Full means that the window will look anyway.
            let _ = self.wake.try_send(());
        }
        let _ = self.wake.try_send(());
    }

    async fn next(&mut self) -> Option<Vec<ScreenEvent>> {
        let held_back = self.screen.lock().holds_back_until();
        let until = match (held_back, self.hooking.due()) {
            (Some(one), Some(other)) => Some(one.min(other)),
            (one, other) => one.or(other),
        };
        let said = async { Next::Said(self.said.recv().await) };
        let asked = async {
            // Nobody asks any more when the terminal is gone, which the shell will tell.
            match self.asked.recv().await {
                Err(_) => pending().await,
                asked => Next::Asked(asked),
            }
        };
        let time = async {
            match until {
                Some(until) => {
                    let rest = until.saturating_duration_since(Instant::now());
                    self.timers.timer(rest).await;
                    Next::Time
                }
                None => pending().await,
            }
        };
        match or(said, or(asked, time)).await {
            Next::Said(Ok(Said::Bytes(bytes))) => {
                self.typed().hears();
                let bytes = self.hooking.take(bytes, Instant::now());
                Some(self.show(&bytes))
            }
            Next::Said(Ok(Said::Ended { code })) => {
                let held = self.hooking.give_up();
                self.show(&held);
                self.news().ended = Some(State::Ended { code });
                None
            }
            Next::Said(Ok(Said::Lost)) => {
                let held = self.hooking.give_up();
                self.show(&held);
                self.news().ended = Some(State::Lost);
                None
            }
            Next::Said(Ok(Said::Behind)) => {
                let mut news = self.news();
                (news.ended, news.is_behind) = (Some(State::Lost), true);
                None
            }
            Next::Said(Ok(Said::Taken)) => {
                self.show(CALM);
                self.show(TAKEN.as_bytes());
                let mut news = self.news();
                (news.ended, news.is_taken) = (Some(State::Ended { code: None }), true);
                None
            }
            Next::Said(Ok(Said::Anew)) => {
                self.waits = false;
                self.begin_anew();
                self.hooking.knows(self.kind, Instant::now());
                Some(Vec::new())
            }
            Next::Said(Ok(Said::Back(picture))) => {
                // Its shell has got its hidden line long ago.
                self.waits = false;
                self.hooking.knows(None, Instant::now());
                let lines = self.screen.lock().come_back(&back(*picture));
                self.news().back = Some(lines);
                Some(Vec::new())
            }
            Next::Said(Ok(Said::NotKept(why))) => {
                self.is_kept = false;
                self.news().not_kept = Some(why);
                Some(Vec::new())
            }
            Next::Said(Err(_)) => None,
            Next::Asked(asked) => {
                match asked {
                    Ok(Ask::Kind(kind)) if self.waits => self.kind = kind,
                    Ok(Ask::Kind(kind)) => self.hooking.knows(kind, Instant::now()),
                    Ok(Ask::HookHere) => self.hooking.here(Instant::now()),
                    Err(_) => {}
                }
                Some(Vec::new())
            }
            Next::Time => Some(self.look()),
        }
    }

    /// What was on the screen goes up, and the first line says why.
    fn begin_anew(&self) {
        let mut screen = self.screen.lock();
        screen.feed(CALM);
        let lines = screen.lines();
        let up = "\n".repeat(lines.into());
        screen.feed(format!("\x1b[{lines};1H{up}\x1b[H{GONE}").as_bytes());
        if let Some(word) = &self.word {
            screen.listen_for(word.clone());
        }
    }

    /// The lock is held for a small piece only: the window needs it, too.
    fn show(&self, bytes: &[u8]) -> Vec<ScreenEvent> {
        if let Some(recording) = self.recording.as_ref().filter(|_| !bytes.is_empty()) {
            recording.add(bytes);
        }
        let mut events = Vec::new();
        for piece in bytes.chunks(PIECE) {
            events.extend(self.screen.lock().feed(piece));
        }
        events
    }

    /// Something was to happen at this time, if nothing came.
    fn look(&mut self) -> Vec<ScreenEvent> {
        let now = Instant::now();
        let (look, mut events) = {
            let mut screen = self.screen.lock();
            let is_late = screen.holds_back_until().is_some_and(|until| until <= now);
            let events = if is_late {
                screen.show_held_back()
            } else {
                Vec::new()
            };
            let modes = screen.modes();
            let look = Look {
                before: screen.before_cursor(),
                reads_lines: modes.bracketed_paste,
                is_full_screen: modes.alt_screen,
            };
            (look, events)
        };
        // Nobody types while this lock is held.
        let typed = self.typed.lock().unwrap_or_else(PoisonError::into_inner);
        let act = self.hooking.look(now, &typed, &look);
        if let (Some(Act::Type(line)), Some(shell)) = (&act, self.shell.upgrade()) {
            let _ = shell.write(line.clone());
        }
        drop(typed);
        if let Some(Act::Show(bytes)) = act {
            events.extend(self.show(&bytes));
        }
        events
    }

    fn typed(&self) -> std::sync::MutexGuard<'_, Typed> {
        self.typed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pass_on(&self, events: Vec<ScreenEvent>) {
        for event in events {
            match event {
                ScreenEvent::Reply(bytes) => {
                    if let Some(shell) = self.shell.upgrade().filter(|_| !self.is_kept) {
                        let _ = shell.write(bytes);
                    }
                }
                ScreenEvent::Title(title) => self.news().title = Some(title),
                ScreenEvent::Copy(text) => self.news().copy = Some(text),
                ScreenEvent::Folder { computer, path } => {
                    self.news().folder = Some((computer, path));
                }
                ScreenEvent::Ended {
                    command,
                    folder,
                    code,
                    lasted,
                    ..
                } => {
                    let finished = &mut self.news().finished;
                    if finished.len() < FINISHED {
                        finished.push(Finished {
                            command,
                            folder,
                            code,
                            lasted,
                        });
                    }
                }
                ScreenEvent::Bell | ScreenEvent::Began { .. } => {}
            }
        }
    }

    fn news(&self) -> std::sync::MutexGuard<'_, News> {
        self.news.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
