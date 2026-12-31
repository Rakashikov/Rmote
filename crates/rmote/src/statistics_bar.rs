//! How the server of the tab in sight works, in one line. Under the mouse each part tells more, and a
//! click opens the window with everything.

use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, EventEmitter, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window,
    assets::IconName,
    component::{ActiveTheme as _, Icon, StyledExt as _, h_flex, v_flex},
    div,
    prelude::FluentBuilder as _,
    relative,
};
use rmote_core::pulse::{Moment, Place, Program};

use crate::{
    controls,
    file_panel::bytes,
    graph::{Graph, Line, MOST, MOST_SMALL, spark},
    settings::{self, Part},
    statistics::{DISK, MEMORY, Page, Sight, Statistics, Track, page_of},
    theme,
};

pub struct StatisticsBar {
    statistics: Entity<Statistics>,
    _subscription: Subscription,
}

/// The user wants to see more of this.
pub struct ShowPage(pub Page);

impl EventEmitter<ShowPage> for StatisticsBar {}

/// Green would be everywhere. Only what needs a look has a colour.
pub fn level(percent: u64, limits: [u64; 2], cx: &App) -> Option<Hsla> {
    let colors = cx.theme();
    if percent >= limits[1] {
        Some(colors.danger)
    } else {
        (percent >= limits[0]).then_some(colors.warning)
    }
}

/// `1.2 MB/s`
pub fn speed(per_second: f64) -> String {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "never less than nothing"
    )]
    let count = per_second.max(0.) as u64;
    format!("{}/s", bytes(count))
}

pub fn percent(share: f64) -> String {
    format!("{share:.0}%")
}

/// How long the server runs.
pub fn uptime(moment: &Moment) -> String {
    let minutes = moment.up.as_secs() / 60;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, minutes) => format!("{minutes} min"),
        (0, hours, minutes) => format!("{hours} h {minutes} min"),
        (days, hours, _) => format!("{days} d {hours} h"),
    }
}

/// A bar that is as full as what it stands for.
pub fn meter(share: f64, color: Hsla, cx: &App) -> impl IntoElement + use<> {
    #[allow(clippy::cast_possible_truncation, reason = "it is a width")]
    let share = (share / 100.).clamp(0., 1.) as f32;
    div()
        .w_full()
        .h(theme::METER_HEIGHT)
        .rounded_full()
        .bg(cx.theme().border)
        .child(div().h_full().w(relative(share)).rounded_full().bg(color))
}

impl StatisticsBar {
    pub fn new(statistics: Entity<Statistics>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscription: cx.observe(&statistics, |_, _, cx| cx.notify()),
            statistics,
        }
    }

    pub fn statistics(&self) -> &Entity<Statistics> {
        &self.statistics
    }

    fn part(&self, part: Part, cx: &Context<Self>) -> Option<AnyElement> {
        let statistics = self.statistics.read(cx);
        let moment = statistics.moment()?;
        let colors = cx.theme();
        let value = |text: String, color: Option<Hsla>| {
            div()
                .flex_none()
                .text_color(color.unwrap_or(colors.foreground))
                .when(color.is_some(), |text| text.font_semibold())
                .child(text)
        };
        let label = |text: &'static str| div().flex_none().child(text);
        let content: Vec<AnyElement> = match part {
            Part::Processor => {
                let is_hot = statistics.is_overloaded();
                let color = is_hot.then_some(colors.danger);
                let line = spark(
                    statistics.track(Track::Cpu, 120., MOST_SMALL),
                    statistics.end(),
                    120.,
                    color.unwrap_or(colors.primary),
                );
                let share = moment.cpu.map(|cpu| percent(cpu.busy().into()));
                let busiest = statistics.first(1, false);
                let busiest = busiest.first().filter(|one| one.cpu.is_some());
                let busiest = busiest.map(|one| one.name.clone());
                vec![
                    label("CPU").into_any_element(),
                    line.into_any_element(),
                    value(share.unwrap_or_else(|| "–".to_owned()), color)
                        .min_w(theme::STATISTICS_PERCENT)
                        .into_any_element(),
                    div()
                        .children(busiest.filter(|_| is_hot))
                        .into_any_element(),
                ]
            }
            Part::Memory => {
                let room = moment.memory?.room();
                let color = level(room.percent(), MEMORY, cx);
                let text = format!("{} of {}", bytes(room.used), bytes(room.total));
                vec![
                    label("Memory").into_any_element(),
                    value(text, color).into_any_element(),
                ]
            }
            Part::Network => {
                let [down, up] = moment.traffic()?;
                let side = |icon: IconName, color: Hsla, count: f64| {
                    h_flex()
                        .gap_1()
                        .min_w(theme::STATISTICS_SPEED)
                        .child(Icon::new(icon).size_3().text_color(color))
                        .child(value(speed(count), None))
                        .into_any_element()
                };
                vec![
                    side(IconName::ArrowDown, theme::comes_in(), down),
                    side(IconName::ArrowUp, theme::goes_out(), up),
                ]
            }
            Part::Uptime => vec![
                label("Up").into_any_element(),
                value(uptime(moment), None).into_any_element(),
            ],
            Part::People => {
                let people = &statistics.rooms()?.people;
                if people.is_empty() {
                    return None;
                }
                vec![
                    Icon::new(IconName::Users).size_3().into_any_element(),
                    value(names(people), None).into_any_element(),
                ]
            }
            Part::Disks => {
                let places = in_bar(&statistics.rooms()?.places);
                let places = places.into_iter().map(|one| {
                    let percent = one.room.percent();
                    h_flex()
                        .gap_1()
                        .child(div().flex_none().child(one.place.clone()))
                        .child(value(format!("{percent}%"), level(percent, DISK, cx)))
                        .into_any_element()
                });
                let places: Vec<_> = places.collect();
                if places.is_empty() {
                    return None;
                }
                places
            }
        };
        let page = page_of(part);
        let of_card = self.statistics.clone();
        Some(
            h_flex()
                .id(SharedString::from(format!("bar {}", part.name())))
                .test_support()
                .flex_none()
                .h(theme::STATISTICS_BAR)
                .px_2()
                .gap_1p5()
                .rounded(theme::CHIP_RADIUS)
                .cursor_pointer()
                .hover(|part| part.bg(colors.list_hover))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ShowPage(page))))
                .tooltip(move |_, cx| Card::open(part, &of_card, cx))
                .children(content)
                .into_any_element(),
        )
    }
}

/// `me (x2), root`
fn names(people: &[rmote_core::pulse::Person]) -> String {
    let mut names: Vec<(&str, usize)> = Vec::new();
    for one in people {
        match names.iter_mut().find(|(name, _)| *name == one.name) {
            Some((_, count)) => *count += 1,
            None => names.push((&one.name, 1)),
        }
    }
    let more = names.len().saturating_sub(3);
    let names = names.iter().take(3).map(|(name, count)| match count {
        1 => (*name).to_owned(),
        count => format!("{name} (x{count})"),
    });
    let mut names: Vec<_> = names.collect();
    if more > 0 {
        names.push(format!("{more} more"));
    }
    names.join(", ")
}

/// The one of the system, and those that will be full soon.
fn in_bar(places: &[Place]) -> Vec<&Place> {
    let places = places.iter();
    places
        .filter(|one| ["/", "/boot"].contains(&&*one.place) || one.room.percent() >= DISK[0])
        .take(4)
        .collect()
}

impl Render for StatisticsBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let statistics = self.statistics.read(cx);
        let colors = cx.theme();
        let is_known = statistics.sight() == Sight::Known;
        let note = match (statistics.works(cx), statistics.sight()) {
            (false, _) => Some(match statistics.last() {
                Some(last) => format!("No connection, last seen {last}"),
                None => "No connection".to_owned(),
            }),
            (true, Sight::Waiting) => Some("Looking how it works…".to_owned()),
            (true, Sight::Unknown) => Some(
                "This server does not tell its statistics. RMote reads them on Linux".to_owned(),
            ),
            (true, Sight::Silent) => Some("The server is slow to tell its statistics".to_owned()),
            (true, Sight::Full) => {
                Some("The server allows no more sessions, so there are no statistics".to_owned())
            }
            (true, Sight::Known) => None,
        };
        let hidden = &settings::get(cx).hidden_parts;
        let shown = Part::ALL.into_iter().filter(|part| !hidden.contains(part));
        let parts: Vec<_> = if note.is_none() {
            shown.filter_map(|part| self.part(part, cx)).collect()
        } else {
            Vec::new()
        };
        h_flex()
            .id("statistics bar")
            .test_support()
            .flex_none()
            .h(theme::STATISTICS_BAR)
            .px_1()
            .gap_1()
            .border_t_1()
            .border_color(colors.border)
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(
                div()
                    .flex_none()
                    .max_w(theme::STATISTICS_WORD)
                    .px_2()
                    .truncate()
                    .font_semibold()
                    .text_color(colors.foreground)
                    .child(statistics.name(cx)),
            )
            .child(
                // What has no room any more goes to a second line, which nobody sees.
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex_wrap()
                    .items_start()
                    .content_start()
                    .overflow_hidden()
                    .children(note.map(|note| {
                        h_flex()
                            .id("bar note")
                            .test_support()
                            .h_full()
                            .px_2()
                            .child(note)
                    }))
                    .children(parts),
            )
            .child(
                controls::tool("open statistics")
                    .h(theme::STATISTICS_BAR - theme::HAIRLINE * 4.)
                    .icon(IconName::Activity)
                    .label("Statistics")
                    .tooltip("Everything about how it works (Ctrl+Shift+Y)")
                    .when(!is_known, |button| button.opacity(0.7))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ShowPage(Page::Overview)))),
            )
    }
}

/// What a part tells under the mouse. As long as it is there, the programs are asked as well.
struct Card {
    part: Part,
    statistics: Entity<Statistics>,
    _subscription: Subscription,
}

impl Card {
    fn open(part: Part, statistics: &Entity<Statistics>, cx: &mut App) -> AnyView {
        let statistics = statistics.clone();
        let tells_programs = matches!(part, Part::Processor | Part::Memory);
        if tells_programs {
            statistics.update(cx, |this, cx| this.count_cards(true, cx));
        }
        cx.new(|cx| {
            if tells_programs {
                cx.on_release(|this: &mut Self, cx| {
                    this.statistics
                        .update(cx, |this, cx| this.count_cards(false, cx));
                })
                .detach();
            }
            Self {
                part,
                _subscription: cx.observe(&statistics, |_, _, cx| cx.notify()),
                statistics,
            }
        })
        .into()
    }

    fn lines(&self, cx: &App) -> Vec<AnyElement> {
        let statistics = self.statistics.read(cx);
        let Some(moment) = statistics.moment() else {
            return Vec::new();
        };
        let colors = cx.theme();
        let line = |name: String, value: String| {
            h_flex()
                .gap_3()
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().flex_none().text_color(colors.foreground).child(value))
                .into_any_element()
        };
        let graph = |lines: Vec<Line>, most: Option<f64>, tell: fn(f64) -> String| {
            Graph {
                id: "card graph".into(),
                lines,
                span: 120.,
                end: statistics.end(),
                most,
                height: theme::GRAPH_SMALL,
                tell,
            }
            .into_any_element()
        };
        let track = |name, color, track| Line {
            name,
            color,
            points: statistics.track(track, 120., MOST),
        };
        let head = |text: &'static str| {
            div()
                .pt_1()
                .font_semibold()
                .text_color(colors.foreground)
                .child(text)
                .into_any_element()
        };
        let programs = |by_memory: bool, tell: fn(&Program) -> String| {
            let first = statistics.first(5, by_memory).into_iter();
            let lines: Vec<_> = first.map(|one| line(one.name.clone(), tell(one))).collect();
            if lines.is_empty() {
                vec![line("Looking…".to_owned(), String::new())]
            } else {
                lines
            }
        };
        match self.part {
            Part::Processor => {
                let cpu = track("CPU", colors.primary, Track::Cpu);
                let mut lines = vec![graph(vec![cpu], Some(100.), percent)];
                if let Some([one, five, fifteen]) = moment.load {
                    let load = format!("{one:.2}  {five:.2}  {fifteen:.2}");
                    lines.push(line("Load in 1, 5 and 15 min".to_owned(), load));
                }
                lines.push(head("Works most, of one core"));
                lines.extend(programs(false, |one| {
                    let cpu = one.cpu.map(f64::from);
                    cpu.map_or_else(|| "–".to_owned(), percent)
                }));
                lines
            }
            Part::Memory => {
                let memory = track("Memory", theme::of_memory(), Track::Memory);
                let mut lines = vec![graph(vec![memory], Some(100.), percent)];
                if let Some(memory) = moment.memory {
                    lines.push(line("Used".to_owned(), bytes(memory.room().used)));
                    let cache = bytes(memory.cache + memory.buffers);
                    lines.push(line("Files in it, can be freed".to_owned(), cache));
                    if let Some(swap) = memory.swap {
                        let swap = format!("{} of {}", bytes(swap.used), bytes(swap.total));
                        lines.push(line("Swap".to_owned(), swap));
                    }
                }
                lines.push(head("Takes most"));
                lines.extend(programs(true, |one| bytes(one.memory)));
                lines
            }
            Part::Network => {
                let mut lines = vec![graph(
                    vec![
                        track("Down", theme::comes_in(), Track::Down),
                        track("Up", theme::goes_out(), Track::Up),
                    ],
                    None,
                    speed,
                )];
                for wire in moment.ways_out() {
                    let all = format!("{} in, {} out", bytes(wire.received), bytes(wire.sent));
                    lines.push(line(wire.name.clone(), all));
                }
                lines
            }
            Part::Uptime => vec![
                line("Runs for".to_owned(), uptime(moment)),
                line(
                    "Programs".to_owned(),
                    moment.count.unwrap_or_default().to_string(),
                ),
            ],
            Part::People => {
                let people = statistics.rooms().map_or(&[][..], |rooms| &rooms.people);
                let people = people.iter().map(|one| {
                    let from = one.from.as_deref().unwrap_or("at the server");
                    line(
                        format!("{} from {from}", one.name),
                        format!("since {}", one.since),
                    )
                });
                people.collect()
            }
            Part::Disks => {
                let places = statistics.rooms().map_or(&[][..], |rooms| &rooms.places);
                let places = places.iter().take(12).map(|one| {
                    let percent = one.room.percent();
                    let color = level(percent, DISK, cx).unwrap_or(colors.primary);
                    let room = format!(
                        "{} of {}, {percent}%",
                        bytes(one.room.used),
                        bytes(one.room.total)
                    );
                    v_flex()
                        .gap_1()
                        .child(line(one.place.clone(), room))
                        .child(meter(crate::statistics::real(percent), color, cx))
                        .into_any_element()
                });
                places.collect()
            }
        }
    }
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        v_flex()
            .id("statistics card")
            .test_support()
            .w(theme::STATISTICS_CARD)
            .p_3()
            .gap_1()
            .rounded(colors.radius)
            .border_1()
            .border_color(colors.border)
            .bg(colors.popover)
            .shadow_lg()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .children(self.lines(cx))
    }
}
