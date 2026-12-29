//! Where something new begins: an address, or one of the servers that were visited last.

use gpui_kit::{
    ClipboardItem, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    component::{
        ActiveTheme as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Input,
        menu::{ContextMenuExt as _, PopupMenuItem},
        v_flex,
    },
    div,
};
use jiff::{Timestamp, tz::TimeZone};
use rmote_core::Recent;

use crate::{
    actions::{CloseStart, START},
    controls::{Dot, dot},
    logo::logo,
    session_dialog, theme,
    workspace::{Workspace, now},
};

impl Workspace {
    pub(crate) fn render_start(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let recent = self.library().read(cx).hosts().recent().iter().enumerate();
        let recent: Vec<_> = recent
            .map(|(ix, recent)| self.render_recent(ix, recent, cx))
            .collect();
        let has_recent = !recent.is_empty();
        v_flex()
            .id("start")
            .key_context(START)
            .on_action(cx.listener(|this, _: &CloseStart, window, cx| {
                this.leave_start(window, cx);
            }))
            .size_full()
            .overflow_y_scroll()
            .items_center()
            .child(div().flex_1())
            .child(
                v_flex()
                    .flex_none()
                    .w(theme::START_WIDTH)
                    .max_w_full()
                    .px_2()
                    .py_6()
                    .gap_4()
                    .child(
                        div()
                            .self_center()
                            .size(theme::START_LOGO)
                            .child(logo(colors.background).size_full()),
                    )
                    .child(
                        div()
                            .self_center()
                            .text_lg()
                            .font_medium()
                            .child("Where to?"),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(
                                div().id("address").test_support().flex_1().min_w_0().child(
                                    Input::new(self.address())
                                        .font_family(colors.mono_font_family.clone()),
                                ),
                            )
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
                        v_flex()
                            .child(
                                div()
                                    .px_2p5()
                                    .pb_1p5()
                                    .text_size(theme::SMALL_TEXT)
                                    .font_semibold()
                                    .text_color(colors.muted_foreground)
                                    .child("Recent"),
                            )
                            .children(recent)
                    })),
            )
            .child(div().flex_1())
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
        h_flex()
            .id(("recent", ix))
            .test_support()
            .h(theme::RECENT_HEIGHT)
            .px_2p5()
            .gap_3()
            .rounded(colors.radius)
            .hover(|row| row.bg(colors.list_hover))
            .on_click(cx.listener(move |this, _, window, cx| match id {
                Some(id) => this.open_host(id, window, cx),
                None => this.connect(target.clone(), window, cx),
            }))
            .child(dot(color, Dot::Hollow))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_medium().child(name))
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(address),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(ago(recent.at, now(), &TimeZone::system())),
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

/// How long ago a visit was, in the words of people.
fn ago(at: u64, now: u64, zone: &TimeZone) -> String {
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
