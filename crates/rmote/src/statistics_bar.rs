//! How the server of the tab in sight works, in one line. Under the mouse each part tells more, and a
//! click opens the window with everything.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, EventEmitter, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Icon, StyledExt as _, h_flex,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    div, relative,
};
use rmote_core::pulse::{Moment, Place, Program};

use crate::{
    controls,
    file_panel::bytes,
    graph::{Graph, Line, MOST, MOST_SMALL, spark},
    motion,
    settings::{self, Kind, Part, Shown},
    statistics::{DISK, MEMORY, Page, Sight, Statistics, Track, page_of, real},
    theme,
};

pub struct StatisticsBar {
    statistics: Entity<Statistics>,
    is_named: bool,
    /// How wide the place of the parts was, the last time that it was drawn.
    room: Rc<Cell<Pixels>>,
    _subscription: Subscription,
}

/// The user wants to see more of this.
pub struct ShowPage(pub Page);

impl EventEmitter<ShowPage> for StatisticsBar {}

/// The user wants another line.
pub struct Customize;

impl EventEmitter<Customize> for StatisticsBar {}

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

/// The same in a window of its own, where it may move: it goes softly to the next figure.
#[derive(IntoElement)]
pub struct GlidingMeter {
    id: SharedString,
    share: f64,
    color: Hsla,
}

pub fn gliding_meter(id: impl Into<SharedString>, share: f64, color: Hsla) -> GlidingMeter {
    GlidingMeter {
        id: id.into(),
        share,
        color,
    }
}

impl RenderOnce for GlidingMeter {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        #[allow(clippy::cast_possible_truncation, reason = "it is a width")]
        let target = self.share as f32;
        let state = window.use_keyed_state(self.id, cx, |_, _| (target, Instant::now()));
        let (mut now, seen) = *state.read(cx);
        let passed = seen.elapsed().as_secs_f32().min(0.05);
        if !motion::is_smooth(cx) {
            now = target;
        } else if motion::approach(&mut now, target, passed, 8., cx) {
            window.request_animation_frame();
        }
        state.update(cx, |state, _| *state = (now, Instant::now()));
        meter(now.into(), self.color, cx)
    }
}

impl StatisticsBar {
    pub fn new(statistics: Entity<Statistics>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscription: cx.observe(&statistics, |_, _, cx| cx.notify()),
            statistics,
            is_named: false,
            room: Rc::default(),
        }
    }

    pub fn statistics(&self) -> &Entity<Statistics> {
        &self.statistics
    }

    /// Two servers in one tab: whose figures are these?
    pub fn name_itself(&mut self, is_named: bool, cx: &mut Context<Self>) {
        if self.is_named != is_named {
            self.is_named = is_named;
            cx.notify();
        }
    }

    /// What a part tells now. `None` when the server does not say it.
    fn told(&self, part: Part, cx: &App) -> Option<Told> {
        let statistics = self.statistics.read(cx);
        let moment = statistics.moment()?;
        let colors = cx.theme();
        let none = || "–".to_owned();
        Some(match part {
            Part::Processor => {
                let busy = moment.cpu.map(|cpu| f64::from(cpu.busy()));
                let is_hot = statistics.is_overloaded();
                let busiest = statistics.first(1, false);
                let busiest = busiest.first().filter(|one| one.cpu.is_some() && is_hot);
                Told {
                    icon: IconName::Cpu,
                    label: busiest.map_or_else(|| "CPU".into(), |one| one.name.clone().into()),
                    value: busy.map_or_else(none, percent),
                    share: busy.unwrap_or_default(),
                    alarm: is_hot.then_some(colors.danger),
                }
            }
            Part::Memory => {
                let room = moment.memory?.room();
                Told {
                    icon: IconName::MemoryStick,
                    label: "Memory".into(),
                    value: of(room.used, room.total),
                    share: real(room.percent()),
                    alarm: level(room.percent(), MEMORY, cx),
                }
            }
            Part::Network => {
                let [down, up] = moment.traffic()?;
                Told {
                    icon: IconName::Network,
                    label: "Network".into(),
                    value: format!("↓ {}  ↑ {}", speed(down), speed(up)),
                    share: 0.,
                    alarm: None,
                }
            }
            Part::Disks => {
                let place = in_bar(&statistics.rooms()?.places)?;
                let full = place.room.percent();
                Told {
                    icon: IconName::HardDrive,
                    label: format!("Disk {}", place.place).into(),
                    value: format!("{full}%"),
                    share: real(full),
                    alarm: level(full, DISK, cx),
                }
            }
            Part::Uptime => Told {
                icon: IconName::Clock,
                label: "Uptime".into(),
                value: uptime(moment),
                share: 0.,
                alarm: None,
            },
            Part::People => {
                let people = &statistics.rooms()?.people;
                Told {
                    icon: IconName::Users,
                    label: "Users".into(),
                    value: if people.is_empty() {
                        "Nobody".to_owned()
                    } else {
                        names(people)
                    },
                    share: 0.,
                    alarm: None,
                }
            }
        })
    }

    fn render_part(&self, shown: Shown, told: &Told, cx: &Context<Self>) -> AnyElement {
        let Shown { part, kind, .. } = shown;
        let statistics = self.statistics.read(cx);
        let colors = cx.theme();
        let color = told.alarm.unwrap_or(match part {
            Part::Memory => theme::of_memory(),
            _ => colors.primary,
        });
        let track = |color, track| (color, statistics.track(track, 120., MOST_SMALL));
        let lines = |lines, most| {
            spark(lines, statistics.end(), 120., most)
                .w_full()
                .into_any_element()
        };
        let value = div()
            .min_w_0()
            .truncate()
            .font_semibold()
            .text_color(told.alarm.unwrap_or(colors.foreground))
            .child(told.value.clone());
        let is_wordy = matches!(part, Part::Network | Part::Uptime | Part::People);
        let picture = match (part, kind) {
            (Part::Processor, Kind::Graph) => {
                Some(lines(vec![track(color, Track::Cpu)], Some(100.)))
            }
            (Part::Memory, Kind::Graph) => {
                Some(lines(vec![track(color, Track::Memory)], Some(100.)))
            }
            (Part::Network, Kind::Graph) => Some(lines(
                vec![
                    track(theme::comes_in(), Track::Down),
                    track(theme::goes_out(), Track::Up),
                ],
                None,
            )),
            (_, Kind::Line) => Some(meter(told.share, color, cx).into_any_element()),
            _ => None,
        };
        let head = h_flex()
            .w_full()
            .gap_1p5()
            .child(Icon::new(told.icon).flex_none().size(theme::SMALL_ICON));
        // With a graph, the arrows say already that it is the network.
        let block = if is_wordy && picture.is_none() {
            v_flex().child(head.child(told.label.clone())).child(value)
        } else if is_wordy {
            v_flex().child(head.child(value))
        } else {
            v_flex().child(
                head.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(told.label.clone()),
                )
                .child(value.flex_none()),
            )
        };
        let page = page_of(part);
        let (of_card, view) = (self.statistics.clone(), cx.entity());
        block
            .id(SharedString::from(format!("bar {}", part.name())))
            .test_support()
            .flex_none()
            .w(theme::part_width(part, kind))
            .h_full()
            .px_2p5()
            .gap_1()
            .justify_center()
            .border_r_1()
            .border_color(colors.border)
            .cursor_pointer()
            .hover(|part| part.bg(colors.list_hover))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ShowPage(page))))
            .tooltip(move |_, cx| Card::open(part, &of_card, cx))
            .children(picture)
            .context_menu(move |menu, _, _| {
                let menu = part.kinds().iter().fold(menu, |menu, one| {
                    let one = *one;
                    let item = PopupMenuItem::new(one.name()).checked(one == kind);
                    menu.item(item.on_click(move |_, _, cx| {
                        settings::change(cx, move |choices| {
                            choices.change_part(part, |shown| shown.kind = one);
                        });
                    }))
                });
                menu.separator()
                    .item(
                        PopupMenuItem::new(format!("Hide {}", part.name())).on_click(
                            move |_, _, cx| {
                                settings::change(cx, move |choices| {
                                    choices.change_part(part, |shown| shown.is_shown = false);
                                });
                            },
                        ),
                    )
                    .item(customize(&view))
            })
            .into_any_element()
    }

    /// What had no room, and what else there is.
    fn render_more(&self, rest: Vec<(Part, Told)>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        controls::icon("more statistics")
            .icon(IconName::Ellipsis)
            .tooltip("More, and how this line looks")
            .dropdown_menu(move |menu, _, _| {
                let is_empty = rest.is_empty();
                let menu = rest.iter().fold(menu, |menu, (part, told)| {
                    let (view, page) = (view.clone(), page_of(*part));
                    let text = format!("{}: {}", told.label, told.value);
                    let item = PopupMenuItem::new(text).icon(Icon::new(told.icon));
                    menu.item(item.on_click(move |_, _, cx| {
                        view.update(cx, |_, cx| cx.emit(ShowPage(page)));
                    }))
                });
                let menu = if is_empty { menu } else { menu.separator() };
                let all = view.clone();
                menu.item(
                    PopupMenuItem::new("Open Statistics")
                        .icon(Icon::new(IconName::Activity))
                        .on_click(move |_, _, cx| {
                            all.update(cx, |_, cx| cx.emit(ShowPage(Page::Overview)));
                        }),
                )
                .item(customize(&view))
            })
    }

    /// Draws again when another part fits.
    fn measure(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (room, bar) = (self.room.clone(), cx.entity().downgrade());
        canvas(
            move |bounds, _, cx| {
                if room.replace(bounds.size.width) != bounds.size.width {
                    cx.defer(move |cx| {
                        let _ = bar.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, (), _, _| (),
        )
        .absolute()
        .size_full()
    }
}

fn customize(view: &Entity<StatisticsBar>) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new("Customize…")
        .icon(Icon::new(IconName::SlidersHorizontal))
        .on_click(move |_, _, cx| view.update(cx, |_, cx| cx.emit(Customize)))
}

/// One part of the bar in words.
struct Told {
    icon: IconName,
    label: SharedString,
    value: String,
    /// How full, of a hundred.
    share: f64,
    /// It needs a look.
    alarm: Option<Hsla>,
}

/// How many of these stand in the room beside one another, from the first on.
fn fitting(widths: impl IntoIterator<Item = Pixels>, room: Pixels) -> usize {
    let mut left = room;
    let fits = widths.into_iter().take_while(|width| {
        left -= *width;
        left >= Pixels::ZERO
    });
    fits.count()
}

/// `5.0 / 15.6 GB`, in one unit when both have the same.
fn of(used: u64, total: u64) -> String {
    let (used, total) = (bytes(used), bytes(total));
    match (used.split_once(' '), total.split_once(' ')) {
        (Some((count, unit)), Some((_, other))) if unit == other => format!("{count} / {total}"),
        _ => format!("{used} / {total}"),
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

/// The one that is nearly full, or else the one of the system.
fn in_bar(places: &[Place]) -> Option<&Place> {
    let full = places.iter().filter(|one| one.room.percent() >= DISK[0]);
    let fullest = full.max_by_key(|one| one.room.percent());
    let of_system = || places.iter().find(|one| &*one.place == "/");
    fullest.or_else(of_system).or_else(|| places.first())
}

impl Render for StatisticsBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let statistics = self.statistics.read(cx);
        let colors = cx.theme();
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
        let name = self.is_named.then(|| statistics.name(cx));
        let shown = settings::get(cx).bar_parts().into_iter();
        let shown = shown.filter(|one| one.is_shown && note.is_none());
        let mut shown: Vec<_> = shown
            .filter_map(|one| Some((one, self.told(one.part, cx)?)))
            .collect();
        let widths = shown
            .iter()
            .map(|(one, _)| theme::part_width(one.part, one.kind));
        let rest = shown.split_off(fitting(widths, self.room.get()));
        let rest = rest.into_iter().map(|(one, told)| (one.part, told));
        let more = self.render_more(rest.collect(), cx);
        let parts = shown
            .iter()
            .map(|(one, told)| self.render_part(*one, told, cx));
        let parts: Vec<_> = parts.collect();
        let view = cx.entity();
        h_flex()
            .id("statistics bar")
            .test_support()
            .flex_none()
            .w_full()
            .h(theme::STATISTICS_BAR)
            .border_t_1()
            .border_color(colors.border)
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .children(name.map(|name| {
                div()
                    .flex_none()
                    .max_w(theme::STATISTICS_NAME)
                    .px_2p5()
                    .truncate()
                    .font_semibold()
                    .text_color(colors.foreground)
                    .child(name)
            }))
            .child(
                h_flex()
                    .id("place of the parts")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(self.measure(cx))
                    .children(note.map(|note| {
                        div()
                            .id("bar note")
                            .test_support()
                            .px_2p5()
                            .min_w_0()
                            .truncate()
                            .child(note)
                    }))
                    .children(parts),
            )
            .child(
                h_flex()
                    .id("end of the bar")
                    .flex_none()
                    .w(theme::STATISTICS_MORE)
                    .justify_center()
                    .child(more)
                    .context_menu(move |menu, _, _| menu.item(customize(&view))),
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
                        .child(meter(real(percent), color, cx))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_no_room_is_left_out_as_a_whole() {
        let widths = [100_f32, 80., 60.].map(Pixels::from);
        let fits = |room: f32| fitting(widths, Pixels::from(room));
        assert_eq!(
            [fits(0.), fits(99.), fits(100.), fits(239.), fits(240.)],
            [0, 0, 1, 2, 3]
        );
        assert_eq!(of(5 << 30, 16 << 30), "5.0 / 16.0 GB");
        assert_eq!(of(300 << 20, 16 << 30), "300 MB / 16.0 GB");
    }
}
