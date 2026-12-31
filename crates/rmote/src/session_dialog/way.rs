//! The way to the server as it is typed, from this computer to its end.

use gpui_kit::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, TestSupportExt as _,
    assets::IconName,
    component::{ActiveTheme as _, Icon, h_flex},
    div,
};
use rmote_core::{Encryption, ProxyKind, SshOptions, TerminalOptions};

use super::{Kind, Part, SessionForm};
use crate::theme;

impl SessionForm {
    /// How the server calls itself, as far as anybody knows yet.
    pub(super) fn name_there(&self, cx: &App) -> String {
        let (field, usual) = if self.kind == Kind::Wsl {
            (&self.fields.system, "WSL")
        } else {
            (&self.fields.host, "server")
        };
        let name = Self::text(field, cx);
        if name.is_empty() {
            usual.to_owned()
        } else {
            name
        }
    }

    /// Who stands on it, this computer not counted.
    fn stops(&self, cx: &App) -> Vec<(IconName, String)> {
        let fields = &self.fields;
        if self.kind == Kind::Wsl {
            let system = Self::text(&fields.system, cx);
            let system = if system.is_empty() {
                "WSL".to_owned()
            } else {
                system
            };
            return vec![(IconName::SquareTerminal, system)];
        }
        let proxy = self.proxy.map(|kind| {
            let kind = match kind {
                ProxyKind::Socks5 => "SOCKS5",
                ProxyKind::Http => "HTTP",
            };
            let host = Self::text(&fields.proxy, cx);
            (IconName::Shield, format!("{kind} {host}").trim().to_owned())
        });
        let through = Self::text(&fields.through, cx);
        let through = (!through.is_empty() && self.kind != Kind::Ftp)
            .then_some((IconName::Waypoints, through));
        let host = Self::text(&fields.host, cx);
        let host = if host.is_empty() {
            "Server".to_owned()
        } else {
            host
        };
        let end = Some((IconName::Server, host));
        let safety = (self.kind == Kind::Ftp).then(|| match self.encryption {
            Encryption::None => (IconName::LockOpen, "Not encrypted".to_owned()),
            Encryption::Possible | Encryption::Implicit => (IconName::Lock, "FTPS".to_owned()),
        });
        [proxy, through, safety, end]
            .into_iter()
            .flatten()
            .collect()
    }

    pub(super) fn render_road(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let stops = self.stops(cx);
        let last = stops.len();
        let stop = |ix: usize, icon: IconName, name: String| {
            let is_end = ix == last;
            h_flex()
                .id(SharedString::from(format!("way {name}")))
                .test_support()
                .min_w_0()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded(theme::CHIP_RADIUS)
                .border_1()
                .border_color(if is_end {
                    colors.primary
                } else {
                    colors.border
                })
                .bg(colors.background)
                .child(
                    Icon::new(icon)
                        .flex_none()
                        .size(theme::SMALL_ICON)
                        .text_color(if is_end {
                            colors.primary
                        } else {
                            colors.muted_foreground
                        }),
                )
                .child(div().min_w_0().truncate().child(name))
        };
        let line = || {
            div()
                .flex_1()
                .min_w_4()
                .h(theme::HAIRLINE)
                .bg(colors.primary.opacity(0.6))
        };
        h_flex()
            .id("way")
            .test_support()
            .p_2()
            .rounded(colors.radius)
            .bg(colors.muted)
            .text_size(theme::SMALL_TEXT)
            .child(stop(0, IconName::Monitor, "This PC".to_owned()))
            .children(
                stops
                    .into_iter()
                    .enumerate()
                    .flat_map(|(ix, (icon, name))| {
                        [
                            line().into_any_element(),
                            stop(ix + 1, icon, name).into_any_element(),
                        ]
                    }),
            )
    }

    /// Whether something in this part is not as usual, so that nobody has to look into all of them.
    pub(super) fn is_changed(&self, part: Part, cx: &App) -> bool {
        let fields = &self.fields;
        let has = |field| !Self::text(field, cx).is_empty();
        match part {
            // It is the first one, and full of answers.
            Part::Connection => false,
            Part::Terminal => {
                let mut host = self.draft.clone();
                let ssh = SshOptions {
                    compression: false,
                    command: None,
                    ..host.options.ssh.clone()
                };
                self.read_terminal(&mut host, cx).is_err()
                    || host.options.terminal != TerminalOptions::default()
                    || self.kind == Kind::Ssh
                        && (has(&fields.command) || ssh != SshOptions::default())
            }
            Part::Network => {
                let compression = self.draft.options.ssh.compression;
                let is_ftp = self.kind == Kind::Ftp;
                self.proxy.is_some() || !is_ftp && (has(&fields.through) || compression)
            }
            Part::Bookmark => {
                let mark = &self.draft.options.bookmark;
                has(&fields.folder)
                    || has(&fields.note)
                    || mark.color.is_some()
                    || mark.locks_title
                    || mark.tells_of_loss
            }
        }
    }
}
