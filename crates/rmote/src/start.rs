//! Where something new begins: an address, one of the servers that were visited last, or a shell.

use std::collections::BTreeSet;

use gpui_kit::{
    App, Bounds, ClipboardItem, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Icon, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Input,
        menu::{ContextMenuExt as _, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    div, fill, point, size,
};
use jiff::{Timestamp, tz::TimeZone};
use rmote_core::{Recent, Seen};

use crate::{
    actions::{CloseStart, START},
    controls::{Dot, dot, kind_icon},
    logo::logo,
    session_dialog, theme,
    workspace::{Workspace, now},
};

/// So many servers that need somebody are shown.
const NEEDY: usize = 3;

impl Workspace {
    pub(crate) fn render_start(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let library = self.library().read(cx);
        let recent = library.hosts().recent().iter().enumerate();
        let recent: Vec<_> = recent
            .map(|(ix, recent)| self.render_recent(ix, recent, cx))
            .collect();
        let has_recent = !recent.is_empty();
        let needy = self.render_needy(cx);
        let is_wide = window.viewport_size().width >= theme::CARDS_FROM;
        let heading = |text: &'static str| {
            div()
                .pb_2()
                .text_size(theme::SMALL_TEXT)
                .font_semibold()
                .text_color(colors.muted_foreground)
                .child(text)
        };
        let column = v_flex()
            .flex_none()
            .w(theme::START_WIDTH)
            .max_w_full()
            .px_4()
            .py_6()
            .gap_5()
            .child(
                v_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(theme::START_LOGO)
                            .child(logo(colors.background).size_full()),
                    )
                    .child(div().text_lg().font_medium().child("Where to?")),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .child(div().id("address").test_support().flex_1().min_w_0().child(
                        Input::new(self.address()).font_family(colors.mono_font_family.clone()),
                    ))
                    .child(Button::new("connect").primary().label("Connect").on_click(
                        cx.listener(|this, _, window, cx| {
                            this.connect_as_typed(window, cx);
                        }),
                    )),
            )
            .children(self.complaint().map(|complaint| {
                div()
                    .id("wrong address")
                    .test_support()
                    .text_color(colors.danger)
                    .child(complaint.clone())
            }))
            .children(has_recent.then(|| {
                v_flex().child(heading("Recent")).child(
                    div()
                        .grid()
                        .grid_cols(if is_wide { 2 } else { 1 })
                        .gap_2()
                        .children(recent),
                )
            }))
            .children(needy.map(|needy| {
                v_flex()
                    .id("needy")
                    .test_support()
                    .child(heading("Needs attention"))
                    .child(needy)
            }))
            .child(
                v_flex()
                    .child(heading("On this computer"))
                    .child(self.render_quick(cx)),
            )
            .child(
                v_flex()
                    .items_center()
                    .gap_3()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(div().id("start facts").test_support().child(self.facts(cx)))
                    .child(render_keys(cx)),
            );
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(grid())
            .child(
                self.arriving()
                    .page(v_flex())
                    .id("start")
                    .key_context(START)
                    .on_action(cx.listener(|this, _: &CloseStart, window, cx| {
                        this.leave_start(window, cx);
                    }))
                    .size_full()
                    .overflow_y_scroll()
                    .items_center()
                    .child(div().flex_1())
                    .child(column)
                    .child(div().flex_1()),
            )
    }

    /// What there is altogether.
    pub fn facts(&self, cx: &App) -> String {
        let hosts = self.library().read(cx).hosts();
        let folders: BTreeSet<_> = hosts
            .hosts()
            .iter()
            .filter_map(|host| host.folder.as_ref())
            .collect();
        let many = |count: usize, one: &str| match count {
            1 => format!("1 {one}"),
            count => format!("{count} {one}s"),
        };
        if hosts.hosts().is_empty() {
            return "Servers that you save stand in the list on the left".to_owned();
        }
        let mut facts = many(hosts.hosts().len(), "server");
        if !folders.is_empty() {
            facts = format!("{facts}, {}", many(folders.len(), "folder"));
        }
        let ids = hosts.hosts().iter().map(|host| host.id);
        let works = ids.filter_map(|id| self.connection_of(id, cx));
        match works.filter(|one| one.read(cx).works()).count() {
            0 => facts,
            count => format!("{facts}, {count} connected"),
        }
    }

    /// The servers of the last visits that somebody should look after.
    fn render_needy(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let colors = cx.theme();
        let hosts = self.library().read(cx).hosts();
        let needy = hosts
            .recent()
            .iter()
            .enumerate()
            .filter_map(|(ix, recent)| {
                let seen = recent.seen.as_ref()?;
                let (first, rest) = seen.needs.split_first()?;
                let id = recent.host.filter(|id| hosts.host(*id).is_some());
                let name = id.and_then(|id| hosts.host(id));
                let name =
                    name.map_or_else(|| recent.address.host.clone(), |host| host.name.clone());
                let text = match rest.len() {
                    0 => first.clone(),
                    more => format!("{first}, and {more} more"),
                };
                let color = if seen.is_urgent {
                    colors.danger
                } else {
                    colors.warning
                };
                let target = recent.address.clone();
                let all = SharedString::from(seen.needs.join("\n"));
                Some(
                    h_flex()
                        .id(("needy", ix))
                        .test_support()
                        .h(theme::CONTROL_HEIGHT)
                        .min_w_0()
                        .px_3()
                        .gap_3()
                        .rounded(colors.radius)
                        .cursor_pointer()
                        .hover(|row| row.bg(colors.list_hover))
                        .tooltip(move |window, cx| Tooltip::new(all.clone()).build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| match id {
                            Some(id) => this.open_host(id, window, cx),
                            None => this.connect(target.clone(), window, cx),
                        }))
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(theme::SMALL_ICON)
                                .flex_none()
                                .text_color(color),
                        )
                        .child(div().flex_none().font_medium().child(name))
                        .child(div().flex_1().min_w_0().truncate().child(text))
                        .child(
                            div()
                                .flex_none()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child(ago(recent.at, now(), &TimeZone::system())),
                        ),
                )
            });
        let needy: Vec<_> = needy.take(NEEDY).collect();
        (!needy.is_empty()).then(|| {
            v_flex()
                .py_1()
                .rounded(colors.radius)
                .border_1()
                .border_color(colors.border)
                .bg(colors.muted)
                .children(needy)
        })
    }

    fn render_quick(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let shells = self
            .programs()
            .iter()
            .take(theme::QUICK_MOST)
            .map(|program| {
                let start = program.clone();
                Button::new(SharedString::from(format!("quick {}", program.name)))
                    .h(theme::CONTROL_HEIGHT)
                    .icon(IconName::SquareTerminal)
                    .label(program.name.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open(start.clone(), window, cx);
                    }))
            });
        let shells: Vec<_> = shells.collect();
        h_flex().flex_wrap().gap_2().children(shells).child(
            Button::new("quick passwords")
                .h(theme::CONTROL_HEIGHT)
                .icon(IconName::KeyRound)
                .label("Passwords")
                .on_click(cx.listener(|this, _, window, cx| this.show_passwords(window, cx))),
        )
    }

    fn render_recent(
        &self,
        ix: usize,
        recent: &Recent,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let hosts = self.library().read(cx).hosts();
        let host = recent.host.and_then(|id| hosts.host(id));
        let host = host.or_else(|| hosts.by_address(&recent.address));
        let color = theme::folder(host.and_then(|host| hosts.color(host)));
        let address = recent.address.to_string();
        let name = host.map_or_else(|| recent.address.host.clone(), |host| host.name.clone());
        let id = host.map(|host| host.id);
        let (target, view, copied) = (recent.address.clone(), cx.entity(), address.clone());
        let saved = recent.address.clone();
        let connection = match id {
            Some(id) => self.connection_of(id, cx),
            None => self.connection_at(&recent.address, cx),
        };
        let works = connection.is_some_and(|one| one.read(cx).works());
        let shape = connection.map_or(Dot::Hollow, |one| one.read(cx).dot());
        let icon = host.and_then(|host| kind_icon(&host.what));
        let known = recent.seen.as_ref().map(state_of);
        let folder = host.and_then(|host| host.folder.clone());
        let known = known.filter(|known| !known.is_empty()).or(folder);
        let known = known.unwrap_or_else(|| {
            let known = if host.is_some() {
                "No folder"
            } else {
                "Not in your list"
            };
            known.to_owned()
        });
        h_flex()
            .id(("recent", ix))
            .test_support()
            .relative()
            .h(theme::RECENT_HEIGHT)
            .min_w_0()
            .pl_4()
            .pr_3()
            .gap_3()
            .overflow_hidden()
            .rounded(colors.radius)
            .border_1()
            .border_color(colors.border)
            .bg(colors.muted)
            .cursor_pointer()
            .hover(|row| row.border_color(color).bg(colors.list_hover))
            .on_click(cx.listener(move |this, _, window, cx| match id {
                Some(id) => this.open_host(id, window, cx),
                None => this.connect(target.clone(), window, cx),
            }))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(theme::MARK_WIDTH)
                    .bg(color),
            )
            .child(dot(color, shape))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(div().min_w_0().truncate().font_medium().child(name))
                            .children(icon.map(|icon| {
                                Icon::new(icon)
                                    .size(theme::SMALL_ICON)
                                    .flex_none()
                                    .text_color(colors.muted_foreground)
                            })),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(address),
                    )
                    .child(
                        div()
                            .id(("seen", ix))
                            .test_support()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(known),
                    ),
            )
            .child(
                div()
                    .id((if works { "works" } else { "visited" }, ix))
                    .test_support()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(if works {
                        colors.success
                    } else {
                        colors.muted_foreground
                    })
                    .child(if works {
                        "Connected".to_owned()
                    } else {
                        ago(recent.at, now(), &TimeZone::system())
                    }),
            )
            .context_menu(move |menu, _, _| {
                let copied = copied.clone();
                let menu = menu.item(PopupMenuItem::new("Copy Address").on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    },
                ));
                if id.is_some() {
                    return menu;
                }
                let (view, saved) = (view.clone(), saved.clone());
                menu.item(
                    PopupMenuItem::new("Save to the List…").on_click(move |_, window, cx| {
                        session_dialog::add(Some(saved.clone()), &view, window, cx);
                    }),
                )
            })
    }
}

/// How a server was at the last visit, in one line.
fn state_of(seen: &Seen) -> String {
    let memory = seen.memory.map(|memory| format!("memory {memory}%"));
    let disk = seen.disk.map(|disk| format!("disk {disk}%"));
    let parts = [seen.system.clone(), memory, disk];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// The keys that help most here.
fn render_keys(cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let keys = [
        ("Ctrl+K", "Find"),
        ("Ctrl+N", "New server"),
        ("Ctrl+Shift+T", "New tab"),
        ("Ctrl+Shift+P", "Passwords"),
        ("Ctrl+,", "Settings"),
    ];
    let keys = keys.map(|(keys, what)| {
        h_flex()
            .gap_1p5()
            .child(
                div()
                    .px_1p5()
                    .rounded(colors.radius)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.muted)
                    .child(keys),
            )
            .child(what)
    });
    h_flex()
        .flex_wrap()
        .justify_center()
        .gap_x_4()
        .gap_y_2()
        .children(keys)
}

/// How much is seen of a dot that is so far from the middle, 1 being the end of the patch.
fn glimmer(away: f32) -> f32 {
    0.09 * (1. - away).max(0.).powi(2)
}

/// A faint patch of the grid behind the graph of RGit. It stands still: behind words, dots that
/// move or shine only flicker.
fn grid() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, (), window, _| {
            let step = theme::GRID_STEP;
            let middle = bounds.center();
            let (wide, high) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let (wide, high) = ((wide / 2.).max(1.), (high / 2.).max(1.));
            let mut y = bounds.top() + step / 2.;
            while y < bounds.bottom() {
                let mut x = bounds.left() + step / 2.;
                while x < bounds.right() {
                    let across = f32::from(x - middle.x) / wide;
                    let light = glimmer(across.hypot(f32::from(y - middle.y) / high));
                    if light > 0.01 {
                        // On whole pixels all of them look the same.
                        let at = point(x.round(), y.round());
                        let dot = Bounds::new(at, size(theme::GRID_DOT, theme::GRID_DOT));
                        window.paint_quad(fill(dot, theme::bright().opacity(light)));
                    }
                    x += step;
                }
                y += step;
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// How long ago a visit was, in the words of people.
pub(crate) fn ago(at: u64, now: u64, zone: &TimeZone) -> String {
    match now.saturating_sub(at) {
        0..60 => return "Just now".to_owned(),
        passed @ 60..3600 => return format!("{} min ago", passed / 60),
        _ => {}
    }
    let day = |time: u64| {
        let time = Timestamp::from_second(i64::try_from(time).ok()?).ok()?;
        Some(time.to_zoned_datetime(zone.clone()).date())
    };
    let (Some(then), Some(today)) = (day(at), day(now)) else {
        return String::new();
    };
    if then == today {
        format!("{} h ago", now.saturating_sub(at) / 3600)
    } else if then.tomorrow().is_ok_and(|next| next == today) {
        "Yesterday".to_owned()
    } else if then.year() == today.year() {
        then.strftime("%b %-d").to_string()
    } else {
        then.strftime("%b %Y").to_string()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    #[test]
    fn the_dots_are_faint_and_end_before_the_edge() {
        assert!(super::glimmer(0.) < 0.1);
        assert!(super::glimmer(0.5) < super::glimmer(0.));
        assert_eq!(super::glimmer(1.).to_bits(), 0_f32.to_bits());
        assert_eq!(super::glimmer(1.4).to_bits(), 0_f32.to_bits());
    }

    use super::*;

    #[test]
    fn a_visit_is_told_in_the_words_of_people() {
        let at = |text: &str| -> u64 {
            let time: Timestamp = text.parse().unwrap();
            time.as_second().try_into().unwrap()
        };
        let zone = TimeZone::fixed(jiff::tz::offset(5));
        // Five hours later on the clock of the user.
        let now = at("2026-12-28T20:00:00Z");
        for (visit, wanted) in [
            ("2026-12-28T20:00:10Z", "Just now"),
            ("2026-12-28T19:59:30Z", "Just now"),
            ("2026-12-28T19:55:00Z", "5 min ago"),
            // Before midnight, though not long ago.
            ("2026-12-28T18:30:00Z", "Yesterday"),
            ("2026-12-26T12:00:00Z", "Dec 26"),
            ("2025-12-26T12:00:00Z", "Dec 2025"),
        ] {
            assert_eq!(ago(at(visit), now, &zone), wanted, "{visit}");
        }
        let evening = at("2026-12-28T16:00:00Z");
        assert_eq!(ago(at("2026-12-28T14:30:00Z"), evening, &zone), "1 h ago");
    }
}
