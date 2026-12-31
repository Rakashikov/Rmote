//! How a server works, as the windows see it. The bar below its terminal and its own window share
//! one. It asks only while somebody looks, and what was seen stays until RMote ends.

use std::{
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{App, Context, Entity, SharedString, Subscription, Task, WeakEntity};
use jiff::{Timestamp, tz::TimeZone};
use rmote_core::{
    Raised, Session,
    insight::{Containers, Ended, Force, Machine, Services, Sockets},
    pulse::{Looks, Moment, Program, Programs, Pulse, Quiet, Rooms},
};

use crate::{
    connection::{Connection, StatusChanged},
    graph::{self, Points},
    motion,
    settings::{self, Part},
    theme,
};

/// The history of every graph, in seconds.
const KEPT: f64 = 3600.;
/// The second answer tells the first speeds. Nobody wants to wait for it.
const SECOND: Duration = Duration::from_secs(1);
/// Disks and people change slowly.
const ROOMS: Duration = Duration::from_secs(30);
/// Services and connections, while their page is open.
const DETAILS: Duration = Duration::from_secs(10);
/// After the server has not answered at all.
const REST: Duration = Duration::from_secs(30);
/// A busy processor is worth a word only after so many seconds.
const LONG: f64 = 10.;
/// How long the graphs need to follow.
const GLIDE: Duration = Duration::from_millis(700);

/// The pages of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Overview,
    Processor,
    Memory,
    Processes,
    Disks,
    Network,
    Services,
    Containers,
    System,
}

/// What is known of a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sight {
    /// The first answer is on its way.
    Waiting,
    Known,
    /// It is no Linux.
    Unknown,
    /// It has stopped answering.
    Silent,
    /// It allows no session more.
    Full,
}

/// One moment of all graphs. Percent, and bytes in a second.
#[derive(Clone, Debug)]
struct Point {
    at: f64,
    cpu: Option<f64>,
    waiting: Option<f64>,
    cores: Box<[f32]>,
    memory: Option<f64>,
    swap: Option<f64>,
    traffic: Option<[f64; 2]>,
    disks: Option<[f64; 2]>,
    load: Option<f64>,
}

impl Point {
    fn is_busy(&self) -> bool {
        self.cpu.is_some_and(|cpu| cpu >= 90.)
    }
}

/// Which line of a graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Track {
    Cpu,
    Waiting,
    Core(usize),
    Memory,
    Swap,
    Down,
    Up,
    Read,
    Written,
    Load,
}

/// Something that is asked while its page is open.
pub struct Told<T> {
    /// `Some(None)` when it is not to be had there.
    pub said: Option<Option<T>>,
    /// The last question got no answer. What was known before still stands.
    pub is_late: bool,
    asked: Option<Instant>,
    asking: Option<Task<()>>,
}

impl<T> Default for Told<T> {
    fn default() -> Self {
        Self {
            said: None,
            is_late: false,
            asked: None,
            asking: None,
        }
    }
}

impl<T> Told<T> {
    pub fn known(&self) -> Option<&T> {
        self.said.as_ref()?.as_ref()
    }

    /// Why nothing is known.
    pub fn why(&self, absent: &'static str) -> &'static str {
        match (&self.said, self.is_late) {
            (Some(_), _) => absent,
            (None, true) => "The server did not answer. RMote asks again.",
            (None, false) => "Looking…",
        }
    }
}

/// Something that somebody should look after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Need {
    pub is_urgent: bool,
    pub text: String,
}

pub struct Statistics {
    /// Whoever looks does not keep the connection.
    connection: WeakEntity<Connection>,
    name: SharedString,
    in_bar: bool,
    /// The page of its window, while there is one.
    page: Option<Page>,
    /// So many cards are open that tell of programs.
    cards: usize,
    round: Option<usize>,
    pulse: Option<Pulse>,
    tick: Option<Task<()>>,
    is_asking: bool,
    sight: Sight,
    moment: Option<Moment>,
    rooms: Option<Rooms>,
    rooms_asked: Option<Instant>,
    programs: Option<Rc<Programs>>,
    /// When they were seen, by the clock of the server.
    programs_at: f64,
    history: VecDeque<Point>,
    /// When the newest came, and where the graphs ended before.
    came: Option<(Instant, f64)>,
    last: Option<SharedString>,
    pub services: Told<Services>,
    pub containers: Told<Containers>,
    pub sockets: Told<Sockets>,
    pub machine: Told<Machine>,
    _subscriptions: [Subscription; 2],
}

/// From these on it is worth a look, and from those on it is urgent.
pub const DISK: [u64; 2] = [85, 95];
pub const MEMORY: [u64; 2] = [90, 96];

impl Statistics {
    pub fn new(connection: &Entity<Connection>, cx: &mut Context<Self>) -> Self {
        Self {
            name: connection.read(cx).name(),
            in_bar: false,
            page: None,
            cards: 0,
            round: None,
            pulse: None,
            tick: None,
            is_asking: false,
            sight: Sight::Waiting,
            moment: None,
            rooms: None,
            rooms_asked: None,
            programs: None,
            programs_at: 0.,
            history: VecDeque::new(),
            came: None,
            last: None,
            services: Told::default(),
            containers: Told::default(),
            sockets: Told::default(),
            machine: Told::default(),
            _subscriptions: [
                cx.subscribe(connection, |this, _, _: &StatusChanged, cx| {
                    this.follow(cx);
                    cx.notify();
                }),
                cx.observe_release(connection, |this, _, cx| {
                    this.rest();
                    cx.notify();
                }),
            ],
            connection: connection.downgrade(),
        }
    }

    pub fn name(&self, cx: &App) -> SharedString {
        let connection = self.connection.upgrade();
        connection.map_or_else(|| self.name.clone(), |one| one.read(cx).name())
    }

    /// Whether the server can be asked now.
    pub fn works(&self, cx: &App) -> bool {
        let connection = self.connection.upgrade();
        connection.is_some_and(|one| one.read(cx).works())
    }

    pub fn sight(&self) -> Sight {
        self.sight
    }

    pub fn moment(&self) -> Option<&Moment> {
        self.moment.as_ref()
    }

    pub fn rooms(&self) -> Option<&Rooms> {
        self.rooms.as_ref()
    }

    /// Those of now. Who worked an hour ago says nothing.
    pub fn programs(&self) -> Option<&Rc<Programs>> {
        self.programs.as_ref()
    }

    /// When it has answered last, by the clock of this computer.
    pub fn last(&self) -> Option<SharedString> {
        self.last.clone()
    }

    pub fn show_in_bar(&mut self, is_shown: bool, cx: &mut Context<Self>) {
        if self.in_bar != is_shown {
            self.in_bar = is_shown;
            self.follow(cx);
        }
    }

    /// `None` when its window has closed.
    pub fn show_page(&mut self, page: Option<Page>, cx: &mut Context<Self>) {
        self.page = page;
        self.follow(cx);
        self.ask_details(cx);
        self.hurry(cx);
        cx.notify();
    }

    /// A card that tells of programs came, or went.
    pub(crate) fn count_cards(&mut self, is_there: bool, cx: &mut Context<Self>) {
        if is_there {
            self.cards += 1;
            self.hurry(cx);
        } else {
            self.cards = self.cards.saturating_sub(1);
        }
    }

    fn rest(&mut self) {
        self.tick = None;
        self.pulse = None;
        self.is_asking = false;
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let connection = self.connection.upgrade();
        let connection = connection.filter(|one| one.read(cx).works());
        let is_watched = self.in_bar || self.page.is_some();
        let Some(connection) = connection.filter(|_| is_watched) else {
            self.rest();
            return;
        };
        let round = connection.read(cx).round();
        if self.round != Some(round) {
            self.round = Some(round);
            self.rest();
            self.sight = Sight::Waiting;
            self.rooms_asked = None;
        }
        if self.tick.is_none() && self.sight != Sight::Unknown {
            self.look_after(Duration::ZERO, cx);
        }
    }

    /// Somebody waits for something that was not asked before.
    fn hurry(&mut self, cx: &mut Context<Self>) {
        if self.tick.is_some() && !self.is_asking {
            self.look_after(Duration::ZERO, cx);
        }
    }

    fn looks(&self) -> Looks {
        let pages = [
            Page::Overview,
            Page::Processor,
            Page::Memory,
            Page::Processes,
        ];
        Looks {
            rooms: self
                .rooms_asked
                .is_none_or(|asked| asked.elapsed() >= ROOMS),
            programs: self.cards > 0
                || self.page.is_some_and(|page| pages.contains(&page))
                // Somebody wants to know who it is.
                || self.history.back().is_some_and(Point::is_busy),
        }
    }

    fn look_after(&mut self, pause: Duration, cx: &mut Context<Self>) {
        self.tick = Some(cx.spawn(async move |this, cx| {
            if !pause.is_zero() {
                cx.background_executor().timer(pause).await;
            }
            let opening = this.update(cx, |this, cx| {
                this.is_asking = true;
                let connection = this.connection.upgrade().filter(|_| this.pulse.is_none());
                connection.map(|one| one.read(cx).pulse())
            });
            let Ok(opening) = opening else {
                return;
            };
            if let Some(opening) = opening {
                let pulse = opening.await;
                let _ = this.update(cx, |this, _| this.pulse = pulse);
            }
            let asking = this.update(cx, |this, _| {
                let looks = this.looks();
                Some((looks, this.pulse.as_ref()?.look(looks)))
            });
            let (looks, said) = match asking {
                Ok(Some((looks, asking))) => (looks, asking.await),
                Ok(None) => (Looks::default(), Err(Quiet::Lost)),
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| this.hear(looks, said, cx));
        }));
    }

    fn hear(&mut self, looks: Looks, said: Result<Moment, Quiet>, cx: &mut Context<Self>) {
        self.is_asking = false;
        let choices = settings::get(cx);
        let every = if self.page.is_some() {
            choices.window_looks_every
        } else {
            choices.looks_every
        };
        let every = Duration::from_secs(every.max(1).into());
        let pause = match said {
            Ok(moment) => {
                let is_first = self.sight != Sight::Known;
                self.sight = Sight::Known;
                self.last = Some(
                    Timestamp::now()
                        .to_zoned_datetime(TimeZone::system())
                        .strftime("%H:%M:%S")
                        .to_string()
                        .into(),
                );
                if looks.rooms {
                    self.rooms_asked = Some(Instant::now());
                }
                // Two looks at the programs tell what each of them works.
                let is_first = is_first || looks.programs && self.programs.is_none();
                self.keep(moment);
                self.ask_details(cx);
                if self.looks().programs && !looks.programs {
                    // Somebody has come to look at them meanwhile.
                    Duration::ZERO
                } else if is_first {
                    SECOND
                } else {
                    every
                }
            }
            Err(Quiet::Unknown) => {
                self.sight = Sight::Unknown;
                self.rest();
                cx.notify();
                return;
            }
            Err(Quiet::Silent) => {
                self.sight = Sight::Silent;
                every
            }
            Err(Quiet::Full) => {
                self.sight = Sight::Full;
                self.pulse = None;
                REST
            }
            Err(Quiet::Lost) => {
                self.sight = Sight::Silent;
                self.pulse = None;
                REST
            }
        };
        self.look_after(pause, cx);
        cx.notify();
    }

    fn keep(&mut self, mut moment: Moment) {
        let at = moment.up.as_secs_f64();
        self.came = Some((Instant::now(), self.end()));
        // It was started again: its clock begins anew.
        if self.history.back().is_some_and(|last| last.at > at) {
            self.history.clear();
        }
        if let Some(rooms) = moment.rooms.take() {
            self.rooms = Some(rooms);
        }
        if let Some(programs) = moment.programs.take() {
            self.programs = Some(Rc::new(programs));
            self.programs_at = at;
        } else if !(0. ..LONG).contains(&(at - self.programs_at)) {
            self.programs = None;
        }
        let percent = |room: rmote_core::Room| real(room.used) * 100. / real(room.total.max(1));
        let cores = moment.cores.iter();
        self.history.push_back(Point {
            at,
            cpu: moment.cpu.map(|cpu| f64::from(cpu.busy())),
            waiting: moment.cpu.map(|cpu| f64::from(cpu.waiting)),
            cores: cores
                .map(|core| core.map_or(f32::NAN, |core| core.busy()))
                .collect(),
            memory: moment.memory.map(|memory| percent(memory.room())),
            swap: moment.memory.and_then(|memory| memory.swap).map(percent),
            traffic: moment.traffic(),
            disks: moment.disk_traffic(),
            load: moment.load.map(|load| f64::from(load[0])),
        });
        while self.history.front().is_some_and(|one| one.at < at - KEPT) {
            self.history.pop_front();
        }
        self.moment = Some(moment);
    }

    /// The right end of the graphs.
    pub fn end(&self) -> f64 {
        self.history.back().map_or(0., |last| last.at)
    }

    /// The right end while the graphs glide on to the newest figures, and whether they still do.
    pub fn gliding_end(&self) -> (f64, bool) {
        let end = self.end();
        let Some((came, before)) = self.came else {
            return (end, false);
        };
        let part = motion::part(came.elapsed(), GLIDE);
        // After a pause there is nothing to follow with the eyes.
        if part >= 1. || !(0. ..theme::GRAPH_GAP).contains(&(end - before)) {
            return (end, false);
        }
        (
            end - (end - before) * f64::from(1. - motion::settle(part)),
            true,
        )
    }

    /// Asks now, and goes on with the pace that was chosen.
    pub(crate) fn change_pace(&mut self, cx: &mut Context<Self>) {
        self.hurry(cx);
    }

    /// The last seconds, in so many points at most.
    pub fn track(&self, track: Track, span: f64, most: usize) -> Points {
        let from = self.end() - span;
        let first = self.history.partition_point(|point| point.at < from);
        let points = self.history.range(first..).map(|point| {
            let how = match track {
                Track::Cpu => point.cpu,
                Track::Waiting => point.waiting,
                Track::Core(ix) => {
                    let core = point.cores.get(ix).copied().filter(|core| !core.is_nan());
                    core.map(f64::from)
                }
                Track::Memory => point.memory,
                Track::Swap => point.swap,
                Track::Down => point.traffic.map(|both| both[0]),
                Track::Up => point.traffic.map(|both| both[1]),
                Track::Read => point.disks.map(|both| both[0]),
                Track::Written => point.disks.map(|both| both[1]),
                Track::Load => point.load,
            };
            (point.at, how)
        });
        graph::thinned(points, span, most)
    }

    /// The processor has had no rest for a while.
    pub fn is_overloaded(&self) -> bool {
        let run = self.history.iter().rev();
        let run = run.take_while(|point| point.is_busy());
        run.last()
            .is_some_and(|first| self.end() - first.at >= LONG)
    }

    /// Those that work most, or take the most memory.
    pub fn first(&self, count: usize, by_memory: bool) -> Vec<&Program> {
        let all = self.programs.iter().flat_map(|programs| &programs.all);
        let mut all: Vec<_> = all.collect();
        if by_memory {
            all.sort_by_key(|one| std::cmp::Reverse(one.memory));
        } else {
            let cpu = |one: &Program| one.cpu.unwrap_or_default();
            all.sort_by(|one, other| cpu(other).total_cmp(&cpu(one)));
        }
        all.truncate(count);
        all
    }

    /// The worst first.
    pub fn needs(&self) -> Vec<Need> {
        let mut needs = Vec::new();
        let mut add = |is_urgent, text| needs.push(Need { is_urgent, text });
        if self.is_overloaded() {
            let busiest = self.first(1, false);
            let busiest = busiest.first().filter(|one| one.cpu.is_some());
            add(
                true,
                match busiest {
                    Some(one) => format!("The processor has no rest. {} works most", one.name),
                    None => "The processor has no rest".to_owned(),
                },
            );
        }
        if let Some(memory) = self.moment.as_ref().and_then(|moment| moment.memory) {
            let percent = memory.room().percent();
            if percent >= MEMORY[0] {
                add(percent >= MEMORY[1], format!("Memory is {percent}% full"));
            }
            let swap = memory.swap.map(rmote_core::Room::percent);
            if let Some(percent) = swap.filter(|percent| *percent >= 80) {
                add(false, format!("Swap is {percent}% full"));
            }
        }
        for one in self.rooms.iter().flat_map(|rooms| &rooms.places) {
            let (place, percent) = (&one.place, one.room.percent());
            if percent >= DISK[0] {
                add(
                    percent >= DISK[1],
                    format!("Disk {place} is {percent}% full"),
                );
            }
            let files = one.files.map(rmote_core::Room::percent);
            if let Some(percent) = files.filter(|percent| *percent >= 90) {
                add(
                    percent >= 97,
                    format!("Disk {place} has room for few new files only: {percent}% of them"),
                );
            }
            if one.is_read_only {
                add(false, format!("Disk {place} can only be read"));
            }
        }
        if let Some(services) = self.services.known() {
            let failed = services.all.iter().filter(|one| one.state == "failed");
            for one in failed.take(5) {
                add(true, format!("The service {} has failed", one.name));
            }
        }
        if let Some(machine) = self.machine.known() {
            let words = ["Updates", "Restart"];
            let facts = machine.system.iter();
            for (name, text) in facts.filter(|(name, _)| words.contains(name)) {
                let text = match *name {
                    "Restart" => "Its updates need a restart".to_owned(),
                    _ => text.clone(),
                };
                add(false, text);
            }
        }
        needs.sort_by_key(|need| !need.is_urgent);
        needs
    }

    fn ask_details(&mut self, cx: &mut Context<Self>) {
        fn ask<T: 'static>(
            this: &mut Statistics,
            of: fn(&mut Statistics) -> &mut Told<T>,
            every: Duration,
            asks: impl FnOnce(&Session) -> futures_lite::future::Boxed<Option<Option<T>>>,
            cx: &mut Context<Statistics>,
        ) {
            let told = of(this);
            if told.asking.is_some() || told.asked.is_some_and(|asked| asked.elapsed() < every) {
                return;
            }
            let connection = this.connection.upgrade();
            let connection = connection.filter(|one| one.read(cx).works());
            let Some(asking) = connection.and_then(|one| one.read(cx).asks(asks)) else {
                return;
            };
            of(this).asking = Some(cx.spawn(async move |this, cx| {
                let said = asking.await;
                let _ = this.update(cx, |this, cx| {
                    let works = this.works(cx);
                    let told = of(this);
                    told.asked = Some(Instant::now());
                    told.asking = None;
                    told.is_late = said.is_none() && works;
                    if said.is_some() {
                        told.said = said;
                    }
                    cx.notify();
                });
            }));
        }
        let Some(page) = self.page else {
            return;
        };
        if matches!(page, Page::Services | Page::Overview) {
            ask(
                self,
                |this| &mut this.services,
                DETAILS,
                |it| Box::pin(it.services()),
                cx,
            );
        }
        if page == Page::Containers {
            ask(
                self,
                |this| &mut this.containers,
                DETAILS,
                |it| Box::pin(it.containers()),
                cx,
            );
        }
        if page == Page::Network {
            ask(
                self,
                |this| &mut this.sockets,
                DETAILS,
                |it| Box::pin(it.sockets()),
                cx,
            );
        }
        if matches!(page, Page::System | Page::Overview | Page::Disks) {
            ask(
                self,
                |this| &mut this.machine,
                DETAILS * 6,
                |it| Box::pin(it.machine()),
                cx,
            );
        }
    }

    /// Whether this user can end it.
    pub fn may_end(&self, program: &Program) -> bool {
        self.rooms.as_ref().is_some_and(|rooms| {
            rooms.is_root || rooms.me.as_ref().is_some_and(|me| *me == program.user)
        })
    }

    pub(crate) fn end_program(
        &self,
        pid: u32,
        started: u64,
        force: Force,
        raised: Option<&Raised>,
        cx: &App,
    ) -> impl Future<Output = Ended> + use<> {
        let connection = self.connection.upgrade();
        let ending = connection.and_then(|one| {
            one.read(cx)
                .asks(|session| session.end_program(pid, started, force, raised))
        });
        async move {
            match ending {
                Some(ending) => ending.await,
                None => Ended::Unknown,
            }
        }
    }

    pub(crate) fn connection(&self) -> Option<Entity<Connection>> {
        self.connection.upgrade()
    }

    /// What an ended program leaves is seen at once.
    pub(crate) fn look_now(&mut self, cx: &mut Context<Self>) {
        (self.services.asked, self.containers.asked) = (None, None);
        self.hurry(cx);
    }
}

#[allow(clippy::cast_precision_loss, reason = "it is only shown")]
pub fn real(count: u64) -> f64 {
    count as f64
}

/// Which page tells more about it.
pub fn page_of(part: Part) -> Page {
    match part {
        Part::Processor => Page::Processor,
        Part::Memory => Page::Memory,
        Part::Network => Page::Network,
        Part::Uptime | Part::People => Page::System,
        Part::Disks => Page::Disks,
    }
}
