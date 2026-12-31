//! Which keys do what, and which RMote this is.

use gpui_kit::{
    App, InteractiveElement as _, ParentElement as _, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, StyledExt as _, WindowExt as _, dialog::DialogFooter, h_flex, v_flex,
    },
    div,
};

use crate::{controls, logo::logo, theme};

const KEYS: [(&str, &[(&str, &str)]); 3] = [
    (
        "Everywhere",
        &[
            ("Find a server or run a command", "Ctrl+K"),
            ("New connection", "Ctrl+N"),
            ("New terminal here", "Ctrl+Shift+T"),
            ("Start page", "Ctrl+Shift+N"),
            ("Passwords", "Ctrl+Shift+P"),
            ("Settings", "Ctrl+,"),
            ("Next or previous tab", "Ctrl+Tab, Ctrl+Shift+Tab"),
            ("Close the pane, or the tab", "Ctrl+Shift+W"),
            ("Split right or down", "Alt+Shift++, Alt+Shift+-"),
            ("Go to another pane", "Ctrl+Alt+arrows"),
            ("One pane in the whole tab", "Ctrl+Shift+Enter"),
            ("Show or hide servers", "Ctrl+Shift+B"),
            ("Show or hide files", "Ctrl+Shift+E"),
            ("Show or hide both sides", "Ctrl+Shift+M"),
        ],
    ),
    (
        "In a terminal",
        &[
            ("Copy and paste", "Ctrl+Shift+C, Ctrl+Shift+V"),
            ("Find text", "Ctrl+Shift+F"),
            ("Commands of the past", "Ctrl+Shift+R"),
            ("Snippets", "Ctrl+Shift+S"),
            ("Tunnels of the server", "Ctrl+Shift+L"),
            ("Statistics of the server", "Ctrl+Shift+Y"),
            ("Type into several servers at once", "Ctrl+Shift+I"),
            ("Open a link or a path", "Ctrl+Click"),
            ("More for a link or a path", "Ctrl+Right Click"),
            (
                "Take what is suggested, or a word of it",
                "Right, Ctrl+Right",
            ),
            ("Take what the list offers", "Tab, or Down and Enter"),
            ("What can come next", "Ctrl+Space"),
            ("Previous or next command", "Ctrl+Shift+Up, Ctrl+Shift+Down"),
            ("Larger or smaller text", "Ctrl+=, Ctrl+-"),
            ("Scroll a page", "Shift+Page Up, Shift+Page Down"),
        ],
    ),
    (
        "In the files of a server",
        &[
            ("Open, or go up one folder", "Enter, Backspace"),
            ("Edit a file here", "F4"),
            ("Download", "Ctrl+D"),
            ("Cut, copy, and paste", "Ctrl+X, Ctrl+C, Ctrl+V"),
            ("Rename", "F2"),
            ("Rights and properties", "Alt+Enter"),
            ("Refresh", "F5"),
            ("Pick everything", "Ctrl+A"),
            ("Delete", "Delete"),
        ],
    ),
];

pub fn shortcuts(window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, |dialog, _, cx| {
        let colors = cx.theme();
        let groups = KEYS.map(|(title, keys)| {
            let rows = keys.iter().map(|(what, keys)| {
                h_flex()
                    .gap_4()
                    .child(div().flex_1().min_w_0().child(*what))
                    .child(
                        div()
                            .flex_none()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(*keys),
                    )
            });
            v_flex()
                .gap_1()
                .child(div().pb_1().font_semibold().child(title))
                .children(rows)
        });
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title("Keyboard shortcuts")
            .child(
                v_flex()
                    .id("shortcuts")
                    .test_support()
                    .gap_4()
                    .children(groups),
            )
            .footer(DialogFooter::new().child(close()))
    });
}

pub fn about(window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, |dialog, _, cx| {
        let colors = cx.theme();
        dialog
            .confirm()
            .width(theme::QUESTION_WIDTH)
            .title("About RMote")
            .child(
                h_flex()
                    .id("about")
                    .test_support()
                    .gap_4()
                    .child(
                        div()
                            .flex_none()
                            .size(theme::START_LOGO)
                            .child(logo(colors.popover).size_full()),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .child(concat!("RMote ", env!("CARGO_PKG_VERSION"))),
                            )
                            .child(
                                div()
                                    .text_color(colors.muted_foreground)
                                    .child("Terminals and files of your servers, in one window."),
                            ),
                    ),
            )
            .footer(DialogFooter::new().child(close()))
    });
}

fn close() -> gpui_kit::component::button::Button {
    controls::main_action("close help")
        .label("Close")
        .on_click(|_, window, cx| window.close_dialog(cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_new_key_is_in_the_help() {
        let (_, keys) = KEYS[1];
        let all: Vec<_> = keys.iter().map(|(_, keys)| *keys).collect();
        let all = all.join(", ");
        for key in [
            "Tab",
            "Ctrl+Space",
            "Ctrl+Shift+R",
            "Ctrl+Shift+Up",
            "Ctrl+Right",
        ] {
            assert!(all.contains(key), "{key}");
        }
    }
}
