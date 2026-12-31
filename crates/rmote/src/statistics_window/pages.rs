//! The pages, except the one of the processes.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _,
    component::{
        ActiveTheme as _, StyledExt as _, h_flex, input::Input, menu::ContextMenuExt as _, v_flex,
    },
    div,
};
use rmote_core::{
    Room,
    insight::{Containers, Service},
    pulse::Program,
};

use super::{
    StatisticsWindow,
    menus::{self, Subject},
    tables::{
        Column, Row,
        Width::{Number, Rest, Word},
        column, facts, figures, head, nothing, part, rows_in_sight, table,
    },
};
use crate::{
    file_panel::bytes,
    graph::{MOST_SMALL, spark},
    statistics::{DISK, Track, real},
    statistics_bar::{gliding_meter, level, percent, speed, uptime},
    theme,
};

const LOOKING: &str = "Looking…";

fn fits(one: &Service, sought: &str) -> bool {
    let words = format!("{} {} {}", one.name, one.about, one.state);
    words.to_lowercase().contains(sought)
}

fn count(number: f64) -> String {
    if number >= 10_000. {
        format!("{:.0}k", number / 1000.)
    } else {
        format!("{number:.0}")
    }
}

fn rate(number: Option<f64>) -> Option<String> {
    number.map(|number| format!("{}/s", count(number)))
}

fn told(value: Option<f64>, tell: fn(f64) -> String) -> String {
    value.map_or_else(|| "–".to_owned(), tell)
}

fn of_room(room: Room) -> String {
    format!(
        "{} of {}, {}%",
        bytes(room.used),
        bytes(room.total),
        room.percent()
    )
}

/// The short names of the kernel in words.
fn state(name: &str) -> String {
    match name {
        "ESTAB" => "Connected",
        "TIME-WAIT" => "Just ended",
        "CLOSE-WAIT" => "Ended by the other side",
        "SYN-SENT" => "Calling",
        "SYN-RECV" => "Being answered",
        "FIN-WAIT-1" | "FIN-WAIT-2" | "LAST-ACK" | "CLOSING" => "Ending",
        "UNCONN" => "Not connected",
        other => other,
    }
    .to_owned()
}

impl StatisticsWindow {
    /// The first few, by what they take.
    fn first(&self, by_memory: bool, many: usize, cx: &App) -> AnyElement {
        const COLUMNS: [Column; 4] = [
            column("Program", Rest),
            column("User", Word),
            column("CPU", Number),
            column("Memory", Number),
        ];
        let first = self.known(cx).first(many, by_memory).into_iter();
        let rows: Vec<_> = first
            .map(|one: &Program| {
                let cells = [
                    one.name.clone(),
                    one.user.clone(),
                    told(one.cpu.map(f64::from), percent),
                    bytes(one.memory),
                ];
                Row::new(format!("first {}", one.pid), cells)
            })
            .collect();
        if rows.is_empty() {
            return nothing("no programs", LOOKING, cx);
        }
        table(&COLUMNS, &rows, cx)
    }

    pub(super) fn overview(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        let statistics = self.known(cx);
        let needs = statistics.needs();
        let needs = if needs.is_empty() {
            nothing("no needs", "Nothing needs attention.", cx)
        } else {
            let needs = needs.into_iter().map(|need| {
                let color = if need.is_urgent {
                    colors.danger
                } else {
                    colors.warning
                };
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .size(theme::DOT_SIZE)
                            .rounded_full()
                            .bg(color),
                    )
                    .child(need.text)
            });
            v_flex()
                .id("needs")
                .test_support()
                .gap_1()
                .children(needs)
                .into_any_element()
        };
        let moment = statistics.moment();
        let room = |room: Option<Room>| room.map(of_room);
        let short = figures(
            [
                ("Uptime", moment.map(uptime)),
                (
                    "Load in 1, 5, 15 min",
                    moment.and_then(|it| it.load).map(|load| {
                        let [one, five, fifteen] = load;
                        format!("{one:.2} {five:.2} {fifteen:.2}")
                    }),
                ),
                (
                    "Programs",
                    moment.and_then(|it| it.count).map(|it| it.to_string()),
                ),
                (
                    "Connections",
                    moment
                        .and_then(|it| it.connections)
                        .map(|it| it.to_string()),
                ),
                (
                    "Signed in",
                    statistics.rooms().map(|it| it.people.len().to_string()),
                ),
            ],
            cx,
        );
        let memory = moment.and_then(|moment| moment.memory);
        let both = |one: AnyElement, other: AnyElement| {
            h_flex()
                .items_stretch()
                .gap_4()
                .child(div().flex_1().min_w_0().child(one))
                .child(div().flex_1().min_w_0().child(other))
                .into_any_element()
        };
        let cpu = self.line("CPU", colors.primary, Track::Cpu, cx);
        let used = self.line("Memory", theme::of_memory(), Track::Memory, cx);
        let of_memory = v_flex()
            .gap_1()
            .child(self.graph("graph memory", vec![used], Some(100.), percent))
            .into_any_element();
        let title = room(memory.map(|it| it.room()));
        let title = title.map_or_else(|| "Memory".to_owned(), |room| format!("Memory: {room}"));
        let mut parts = vec![
            part("Needs attention", needs, cx),
            part("Now", short, cx),
            both(
                part(
                    "Processor",
                    self.graph("graph cpu", vec![cpu], Some(100.), percent),
                    cx,
                ),
                part(title, of_memory, cx),
            ),
            both(
                part("Network", self.traffic("graph network", cx), cx),
                part("Disks", self.disk_traffic("graph disks", cx), cx),
            ),
        ];
        parts.push(both(
            part("Works most, of one core", self.first(false, 6, cx), cx),
            part("Takes most memory", self.first(true, 6, cx), cx),
        ));
        parts.push(part("Room on disks", self.places(cx), cx));
        parts
    }

    fn traffic(&self, id: &'static str, cx: &App) -> AnyElement {
        let lines = vec![
            self.line("Down", theme::comes_in(), Track::Down, cx),
            self.line("Up", theme::goes_out(), Track::Up, cx),
        ];
        self.graph(id, lines, None, speed)
    }

    fn disk_traffic(&self, id: &'static str, cx: &App) -> AnyElement {
        let lines = vec![
            self.line("Read", theme::comes_in(), Track::Read, cx),
            self.line("Written", theme::goes_out(), Track::Written, cx),
        ];
        self.graph(id, lines, None, speed)
    }

    pub(super) fn processor(&self, cx: &App) -> Vec<AnyElement> {
        let colors = cx.theme();
        let statistics = self.known(cx);
        let Some(moment) = statistics.moment() else {
            return vec![nothing("no processor", LOOKING, cx)];
        };
        let lines = vec![
            self.line("Works", colors.primary, Track::Cpu, cx),
            self.line("Waits for a disk", theme::goes_out(), Track::Waiting, cx),
        ];
        let part_of = |share: Option<f32>| share.map(|share| percent(share.into()));
        let speeds = statistics.programs().map_or(&[][..], |it| &it.speeds);
        let fastest = speeds.iter().copied().reduce(f32::max);
        let heat = statistics.programs().map_or(&[][..], |it| &it.heat);
        let hottest = heat.iter().map(|(_, degrees)| *degrees).reduce(f32::max);
        let now = figures(
            [
                ("Programs", part_of(moment.cpu.map(|it| it.user))),
                ("System", part_of(moment.cpu.map(|it| it.system))),
                ("Waits for a disk", part_of(moment.cpu.map(|it| it.waiting))),
                ("Taken by the host", part_of(moment.cpu.map(|it| it.stolen))),
                ("Want to work now", moment.running.map(|it| it.to_string())),
                ("Wait for a disk", moment.blocked.map(|it| it.to_string())),
                ("Switches", rate(moment.switches)),
                ("Interrupts", rate(moment.interrupts)),
                ("New programs", rate(moment.starts)),
                ("Fastest core", fastest.map(|it| format!("{it:.0} MHz"))),
                ("Hottest", hottest.map(|it| format!("{it:.0} °C"))),
            ],
            cx,
        );
        let load = vec![self.line("Load", colors.primary, Track::Load, cx)];
        let title = moment.load.map(|[one, five, fifteen]| {
            let cores = moment.cores.len();
            format!("Load: {one:.2} in 1 min, {five:.2} in 5, {fifteen:.2} in 15, on {cores} cores")
        });
        let cores = moment.cores.iter().enumerate().map(|(ix, core)| {
            v_flex()
                .w(theme::STATISTICS_CORE)
                .gap_1()
                .child(
                    h_flex()
                        .text_size(theme::SMALL_TEXT)
                        .child(
                            div()
                                .flex_1()
                                .text_color(colors.muted_foreground)
                                .child(format!("Core {}", ix + 1)),
                        )
                        .child(told(core.map(|core| core.busy().into()), percent)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            spark(
                                vec![(
                                    colors.primary,
                                    statistics.track(
                                        Track::Core(ix),
                                        self.span.seconds() + theme::GRAPH_GAP,
                                        MOST_SMALL,
                                    ),
                                )],
                                self.end,
                                self.span.seconds(),
                                Some(100.),
                            )
                            .flex_none()
                            .w(theme::SPARK_WIDTH),
                        )
                        .child(gliding_meter(
                            format!("meter of core {ix}"),
                            core.map_or(0., |core| core.busy().into()),
                            colors.primary,
                        )),
                )
        });
        let cores = h_flex()
            .flex_wrap()
            .gap_x_5()
            .gap_y_3()
            .children(cores.collect::<Vec<_>>())
            .into_any_element();
        let mut parts = vec![
            part(
                "All cores together",
                self.graph("graph cpu", lines, Some(100.), percent),
                cx,
            ),
            part("Now", now, cx),
            part("Every core", cores, cx),
            part(
                title.unwrap_or_else(|| "Load".to_owned()),
                self.graph("graph load", load, None, |load| format!("{load:.2}")),
                cx,
            ),
        ];
        let [cpu, memory, disks] = moment.pressure;
        if cpu.or(memory).or(disks).is_some() {
            let waits = figures(
                [
                    ("For the processor", part_of(cpu)),
                    ("For memory", part_of(memory)),
                    ("For disks", part_of(disks)),
                ],
                cx,
            );
            let title = "How long programs had to wait in the last 10 seconds";
            parts.push(part(title, waits, cx));
        }
        if !heat.is_empty() {
            let heat = heat.iter();
            let heat = heat.map(|(name, degrees)| (&**name, format!("{degrees:.0} °C")));
            parts.push(part("Temperatures", facts(heat, cx), cx));
        }
        parts.push(part(
            "Works most, of one core",
            self.first(false, 10, cx),
            cx,
        ));
        parts
    }

    pub(super) fn memory(&self, cx: &App) -> Vec<AnyElement> {
        let colors = cx.theme();
        let known = self.known(cx).moment();
        let Some((moment, memory)) = known.and_then(|it| Some((it, it.memory?))) else {
            return vec![nothing("no memory", LOOKING, cx)];
        };
        let mut lines = vec![self.line("Used", theme::of_memory(), Track::Memory, cx)];
        if memory.swap.is_some() {
            lines.push(self.line("Swap", theme::comes_in(), Track::Swap, cx));
        }
        let share = |bytes: u64| real(bytes) * 100. / real(memory.total);
        let made = [
            ("Programs", memory.programs, theme::of_memory()),
            ("Files kept to be fast", memory.cache, theme::comes_in()),
            ("Buffers", memory.buffers, theme::comes_in()),
            ("System itself", memory.kernel, theme::goes_out()),
            ("Free", memory.free, colors.muted_foreground),
        ];
        let made = made.map(|(name, size, color)| {
            h_flex()
                .gap_3()
                .child(div().flex_none().w(theme::STATISTICS_LABEL).child(name))
                .child(div().flex_1().child(gliding_meter(
                    format!("meter of {name}"),
                    share(size),
                    color,
                )))
                .child(
                    div()
                        .flex_none()
                        .w(theme::STATISTICS_NUMBER)
                        .text_right()
                        .child(bytes(size)),
                )
        });
        let now = figures(
            [
                ("Used", Some(of_room(memory.room()))),
                ("Could be used now", Some(bytes(memory.available))),
                ("Shared by programs", Some(bytes(memory.shared))),
                ("Not on a disk yet", Some(bytes(memory.dirty))),
                ("Swap", memory.swap.map(of_room)),
                ("Read from swap", moment.swapped_in.map(speed)),
                ("Written to swap", moment.swapped_out.map(speed)),
                ("Waits for memory", rate(moment.faults)),
                (
                    "Ended for want of it",
                    moment.killed.map(|it| it.to_string()),
                ),
                (
                    "Open files",
                    moment.open_files.map(|it| it.used.to_string()),
                ),
            ],
            cx,
        );
        vec![
            part(
                format!("Memory: {}", of_room(memory.room())),
                self.graph("graph memory", lines, Some(100.), percent),
                cx,
            ),
            part(
                "What it is used for",
                v_flex().gap_1().children(made).into_any_element(),
                cx,
            ),
            part("Now", now, cx),
            part("Takes most", self.first(true, 12, cx), cx),
        ]
    }

    fn places(&self, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let places = self.known(cx).rooms().map_or(&[][..], |it| &it.places);
        if places.is_empty() {
            let text = match self.known(cx).rooms() {
                None => LOOKING,
                Some(_) => "The server does not tell its disks.",
            };
            return nothing("no disks", text, cx);
        }
        let view = cx.entity();
        let places = places.iter().map(|one| {
            let percent = one.room.percent();
            let color = level(percent, DISK, cx);
            let mut about: Vec<String> = [&one.kind, &one.device]
                .into_iter()
                .flatten()
                .cloned()
                .collect();
            if one.is_read_only {
                about.push("only for reading".to_owned());
            }
            if let Some(files) = one.files {
                about.push(format!("{} files, {}%", files.used, files.percent()));
            }
            let free = one.room.total.saturating_sub(one.room.used);
            let menu = menus::of_place(&view, &one.place);
            v_flex()
                .id(SharedString::from(format!("disk {}", one.place)))
                .test_support()
                .context_menu(move |all, _, cx| menu(all, cx))
                .gap_1()
                .child(
                    h_flex()
                        .gap_3()
                        .child(div().flex_none().font_medium().child(one.place.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child(about.join(", ")),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(color.unwrap_or(colors.foreground))
                                .child(format!("{}, {} free", of_room(one.room), bytes(free))),
                        ),
                )
                .child(gliding_meter(
                    format!("meter of {}", one.place),
                    real(percent),
                    color.unwrap_or(colors.primary),
                ))
        });
        v_flex().gap_3().children(places).into_any_element()
    }

    pub(super) fn disks(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        const COLUMNS: [Column; 7] = [
            column("Disk", Rest),
            column("Read", Number),
            column("Written", Number),
            column("Reads", Number),
            column("Writes", Number),
            column("Busy", Number),
            column("Wait", Number),
        ];
        let statistics = self.known(cx);
        let drives = statistics.moment().map_or(&[][..], |it| &it.drives);
        let hardware = statistics.machine.known().map_or(&[][..], |it| &it.drives);
        let rows = drives.iter().map(|one| {
            let made = hardware.iter().find(|it| it.name == one.name);
            let name = match made {
                Some(made) if !made.model.is_empty() => {
                    format!("{}  {}, {}", one.name, made.model, bytes(made.size))
                }
                Some(made) => format!("{}  {}", one.name, bytes(made.size)),
                None => one.name.clone(),
            };
            let mut row = Row::new(
                format!("drive {}", one.name),
                [
                    name,
                    told(one.read, speed),
                    told(one.written, speed),
                    rate(one.reads).unwrap_or_else(|| "–".to_owned()),
                    rate(one.writes).unwrap_or_else(|| "–".to_owned()),
                    told(one.busy.map(f64::from), percent),
                    told(one.wait.map(f64::from), |wait| format!("{wait:.1} ms")),
                ],
            );
            row.color = one
                .busy
                .filter(|busy| *busy >= 90.)
                .map(|_| cx.theme().warning);
            row
        });
        let rows: Vec<_> = rows.collect();
        vec![
            part("Read and written", self.disk_traffic("graph disks", cx), cx),
            part("Room", self.places(cx), cx),
            part("Every disk", table(&COLUMNS, &rows, cx), cx),
        ]
    }

    pub(super) fn network(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        const WIRES: [Column; 9] = [
            column("Interface", Rest),
            column("Down", Number),
            column("Up", Number),
            column("Packets in", Number),
            column("Packets out", Number),
            column("Received", Number),
            column("Sent", Number),
            column("Errors", Number),
            column("Dropped", Number),
        ];
        const LISTENING: [Column; 4] = [
            column("Port", Number),
            column("Kind", Word),
            column("Address", Rest),
            column("Program", Word),
        ];
        const PEERS: [Column; 2] = [column("Address", Rest), column("Connections", Number)];
        let statistics = self.known(cx);
        let moment = statistics.moment();
        let wires = moment.map_or(&[][..], |it| &it.wires).iter().map(|one| {
            Row::new(
                format!("wire {}", one.name),
                [
                    one.name.clone(),
                    told(one.down, speed),
                    told(one.up, speed),
                    rate(one.packets_in).unwrap_or_else(|| "–".to_owned()),
                    rate(one.packets_out).unwrap_or_else(|| "–".to_owned()),
                    bytes(one.received),
                    bytes(one.sent),
                    one.errors.to_string(),
                    one.dropped.to_string(),
                ],
            )
        });
        let wires: Vec<_> = wires.collect();
        let mut parts = vec![
            part(
                "From other computers and to them",
                self.traffic("graph network", cx),
                cx,
            ),
            part("Interfaces since the start", table(&WIRES, &wires, cx), cx),
        ];
        let Some(sockets) = statistics.sockets.known() else {
            let absent = "The server does not tell its connections: it has no `ss`.";
            let text = statistics.sockets.why(absent);
            parts.push(nothing("no sockets", text, cx));
            return parts;
        };
        let cards = sockets.cards.iter().map(|card| {
            let mut about = vec![card.state.clone()];
            about.extend(card.speed.map(|speed| format!("{speed} Mbit/s")));
            about.extend(card.addresses.iter().cloned());
            (&*card.name, about.join(", "))
        });
        let states = sockets
            .states
            .iter()
            .map(|(name, count)| (state(name), count.to_string()));
        let mut states: Vec<_> = states.collect();
        if let Some(again) = moment.and_then(|it| it.sent_again) {
            states.push(("Had to be sent again".to_owned(), format!("{again:.1}%")));
        }
        let states = states.iter().map(|(name, count)| (&**name, count.clone()));
        let view = cx.entity();
        let listening = sockets.listening.iter().enumerate().map(|(ix, one)| {
            let address = if one.is_inside() {
                format!("{}, only from the server itself", one.address)
            } else {
                one.address.clone()
            };
            Row {
                menu: Some(menus::of_listener(&view, one)),
                ..Row::new(
                    format!("listener {ix}"),
                    [
                        one.port.to_string(),
                        one.protocol.to_uppercase(),
                        address,
                        one.program.clone().unwrap_or_else(|| "–".to_owned()),
                    ],
                )
            }
        });
        let listening: Vec<_> = listening.collect();
        let peers = sockets.peers.iter().map(|(name, count)| Row {
            menu: Some(menus::of_address(name)),
            ..Row::new(format!("peer {name}"), [name.clone(), count.to_string()])
        });
        let peers: Vec<_> = peers.collect();
        parts.push(part("Addresses", facts(cards, cx), cx));
        parts.push(part("Connections", facts(states, cx), cx));
        if !peers.is_empty() {
            parts.push(part("Who is connected", table(&PEERS, &peers, cx), cx));
        }
        parts.push(part("Who listens", table(&LISTENING, &listening, cx), cx));
        parts
    }

    pub(super) fn system(&self, cx: &App) -> Vec<AnyElement> {
        let statistics = self.known(cx);
        let Some(machine) = statistics.machine.known() else {
            let absent = "The server does not tell what it is made of.";
            let text = statistics.machine.why(absent);
            return vec![nothing("no machine", text, cx)];
        };
        let known = |all: &[(&'static str, String)]| {
            facts(all.iter().map(|(name, fact)| (*name, fact.clone())), cx)
        };
        let mut parts = vec![
            part("System", known(&machine.system), cx),
            part("Hardware", known(&machine.hardware), cx),
        ];
        if !machine.gpus.is_empty() {
            let gpus = machine.gpus.iter().map(|gpu| {
                let mut about = Vec::new();
                about.extend(gpu.busy.map(|it| format!("busy {it:.0}%")));
                let memory = gpu.memory;
                about.extend(memory.map(|[used, all]| format!("{used:.0} of {all:.0} MB")));
                about.extend(gpu.degrees.map(|it| format!("{it:.0} °C")));
                (&*gpu.name, about.join(", "))
            });
            parts.push(part("Graphics cards", facts(gpus, cx), cx));
        }
        if !machine.drives.is_empty() {
            let drives = machine.drives.iter().map(|one| {
                let kind = if one.is_turning {
                    "turning"
                } else {
                    "solid state"
                };
                let model = if one.model.is_empty() {
                    String::new()
                } else {
                    format!("{}, ", one.model)
                };
                (&*one.name, format!("{model}{}, {kind}", bytes(one.size)))
            });
            parts.push(part("Disks", facts(drives, cx), cx));
        }
        if let Some(rooms) = statistics.rooms() {
            let people = rooms.people.iter().map(|one| {
                let from = one.from.as_deref().unwrap_or("at the server");
                let about = format!("{from}, {}, since {}", one.terminal, one.since);
                (&*one.name, about)
            });
            let people: Vec<_> = people.collect();
            let people = if people.is_empty() {
                nothing("nobody", "Nobody has a terminal there.", cx)
            } else {
                facts(people, cx)
            };
            parts.push(part("Signed in now", people, cx));
        }
        let lines = |lines: &[String]| {
            v_flex()
                .gap_0p5()
                .text_size(theme::SMALL_TEXT)
                .children(lines.iter().map(|line| div().child(line.clone())))
                .into_any_element()
        };
        if !machine.sign_ins.is_empty() {
            parts.push(part("Last sign-ins", lines(&machine.sign_ins), cx));
        }
        if let Some(refused) = machine.refused {
            let text = format!("{refused} since yesterday");
            parts.push(part(
                "Refused sign-ins",
                div().child(text).into_any_element(),
                cx,
            ));
        }
        parts
    }

    /// What was typed into the field above a list.
    pub(super) fn sought(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    pub(super) fn render_search(&self) -> impl IntoElement + use<> {
        div()
            .id("search statistics")
            .test_support()
            .flex_none()
            .w(theme::PASSWORD_SEARCH)
            .child(Input::new(&self.search).aria_label("Search"))
    }

    pub(super) fn services(&self, cx: &App) -> Vec<Subject> {
        let sought = self.sought(cx);
        let services = self.known(cx).services.known();
        let all = services.iter().flat_map(|services| &services.all);
        all.filter(|one| fits(one, &sought))
            .map(Subject::service)
            .collect()
    }

    pub(super) fn containers(&self, cx: &App) -> Vec<Subject> {
        match self.known(cx).containers.known() {
            Some(Containers::All(tool, all)) => {
                let all = all.iter();
                all.map(|one| Subject::container(tool, one)).collect()
            }
            _ => Vec::new(),
        }
    }

    fn row_of(&self, subject: &Subject, view: &gpui_kit::Entity<Self>) -> Row {
        let (view, name) = (view.clone(), subject.name.clone());
        Row {
            is_chosen: self.picked.as_ref() == Some(&name),
            click: Some(Rc::new(move |_, cx| {
                view.update(cx, |this, cx| {
                    this.picked = Some(name.clone());
                    cx.notify();
                });
            })),
            ..Row::default()
        }
    }

    pub(super) fn render_services(&self, cx: &Context<Self>) -> AnyElement {
        const COLUMNS: [Column; 5] = [
            column("Service", Word),
            column("About", Rest),
            column("State", Word),
            column("With the server", Word),
            column("Memory", Number),
        ];
        let colors = cx.theme();
        let statistics = self.known(cx);
        let Some(services) = statistics.services.known() else {
            let absent = "The server does not tell its services: it does not use systemd.";
            let text = statistics.services.why(absent);
            return nothing("no services", text, cx);
        };
        let sought = self.sought(cx);
        let view = cx.entity();
        let rows = services
            .all
            .iter()
            .filter(|one| fits(one, &sought))
            .map(|one| {
                let color = match (&*one.state, &*one.detail) {
                    ("failed", _) => colors.danger,
                    ("active", "running") => colors.success,
                    ("activating" | "deactivating" | "reloading", _) => colors.warning,
                    _ => colors.muted_foreground.opacity(0.5),
                };
                let state = match one.restarts {
                    0 if one.state == one.detail => one.state.clone(),
                    0 => format!("{}, {}", one.state, one.detail),
                    times => format!("{}, restarted {times}x", one.detail),
                };
                let cells = [
                    one.name.clone(),
                    one.about.clone(),
                    state,
                    match one.starts_itself {
                        Some(true) => "starts".to_owned(),
                        Some(false) => "does not start".to_owned(),
                        None => String::new(),
                    },
                    one.memory.map(bytes).unwrap_or_default(),
                ];
                Row {
                    id: format!("service {}", one.name).into(),
                    cells: cells.map(SharedString::from).into(),
                    dot: Some(color),
                    menu: Some(menus::of_service(&view, one)),
                    ..self.row_of(&Subject::service(one), &view)
                }
            });
        let rows: Vec<_> = rows.collect();
        let failed = services.all.iter().filter(|one| one.state == "failed");
        let running = services.all.iter().filter(|one| one.detail == "running");
        let summary = format!(
            "{} run, {} failed, {} in all",
            running.count(),
            failed.count(),
            services.all.len()
        );
        let errors = (!services.errors.is_empty()).then(|| {
            let lines = services.errors.iter().take(6);
            let lines = lines.map(|line| div().truncate().child(line.clone()));
            let lines = v_flex()
                .id("errors")
                .test_support()
                .gap_0p5()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .children(lines);
            part("Last errors in the journal", lines.into_any_element(), cx)
        });
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .child(self.render_search())
                    .child(div().text_color(colors.muted_foreground).child(summary)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(head(&COLUMNS, cx))
                    .child(rows_in_sight("services", &COLUMNS, rows, &self.scroll)),
            )
            .child(self.render_picked(self.picked(cx), "service", cx))
            .children(errors)
            .into_any_element()
    }

    pub(super) fn render_containers(&self, cx: &Context<Self>) -> AnyElement {
        const COLUMNS: [Column; 7] = [
            column("Container", Word),
            column("Image", Rest),
            column("State", Word),
            column("CPU", Number),
            column("Memory", Word),
            column("Network", Word),
            column("Ports", Word),
        ];
        let colors = cx.theme();
        let told = &self.known(cx).containers;
        let (tool, all) = match told.known() {
            Some(Containers::All(tool, all)) if all.is_empty() => {
                return nothing("no containers", format!("{tool} has no containers."), cx);
            }
            Some(Containers::All(tool, all)) => (tool, all),
            Some(Containers::None) => {
                let text = "There is neither Docker nor Podman on this server.";
                return nothing("no containers", text, cx);
            }
            Some(Containers::Refused(tool, why)) => {
                let text = format!("{tool} does not tell its containers to you: {why}");
                return nothing("no containers", text, cx);
            }
            None => {
                let text = told.why("The server does not tell its containers.");
                return nothing("no containers", text, cx);
            }
        };
        let view = cx.entity();
        let rows = all.iter().map(|one| {
            let color = if one.status.contains("unhealthy") {
                colors.danger
            } else if one.runs() {
                colors.success
            } else {
                colors.muted_foreground.opacity(0.5)
            };
            let known = |text: &Option<String>| text.clone().unwrap_or_default();
            let cells = [
                one.name.clone(),
                one.image.clone(),
                one.status.clone(),
                known(&one.cpu),
                known(&one.memory),
                known(&one.traffic),
                one.ports.clone(),
            ];
            Row {
                id: format!("container {}", one.name).into(),
                cells: cells.map(SharedString::from).into(),
                dot: Some(color),
                menu: Some(menus::of_container(&view, tool, one)),
                ..self.row_of(&Subject::container(tool, one), &view)
            }
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .size_full()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(head(&COLUMNS, cx))
                    .child(rows_in_sight("containers", &COLUMNS, rows, &self.scroll)),
            )
            .child(self.render_picked(self.picked(cx), "container", cx))
            .into_any_element()
    }
}
