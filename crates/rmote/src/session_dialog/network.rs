//! The way to the server.

use gpui_kit::{
    Context, Div, ParentElement as _, Styled as _,
    component::{input::Input, v_flex},
    prelude::FluentBuilder as _,
};
use rmote_core::ProxyKind;

use super::{Field, SessionForm};
use crate::theme;

impl SessionForm {
    pub(super) fn render_network(&self, cx: &Context<Self>) -> Div {
        let fields = &self.fields;
        let hosts = self.hosts(cx).into_iter().map(|host| host.name).collect();
        let hosts = Self::suggest("servers in between", "Servers", hosts, &fields.through);
        let kinds = [
            (None, "None"),
            (Some(ProxyKind::Socks5), "SOCKS5"),
            (Some(ProxyKind::Http), "HTTP"),
        ];
        let set = |this: &mut Self, kind| this.proxy = kind;
        let port = self.field(
            "proxy port",
            "Port",
            Some(Field::ProxyPort),
            Input::new(&fields.proxy_port),
            cx,
        );
        v_flex()
            .gap_3()
            .child(self.field(
                "through",
                "Go through another server (jump host)",
                Some(Field::Through),
                Input::new(&fields.through).suffix(hosts),
                cx,
            ))
            .child(Self::faint(
                "Choose one of your servers, or type an address such as me@jump:22.",
                cx,
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(Self::faint("Proxy", cx))
                    .child(Self::choose("proxy", kinds, self.proxy, set, cx)),
            )
            .when(self.proxy.is_some(), |part| {
                part.child(
                    Self::row()
                        .child(self.field(
                            "proxy host",
                            "Proxy host",
                            Some(Field::Proxy),
                            Input::new(&fields.proxy),
                            cx,
                        ))
                        .child(port.flex_none().w(theme::PORT_WIDTH)),
                )
                .child(self.field(
                    "proxy user",
                    "User of the proxy",
                    None,
                    Input::new(&fields.proxy_user),
                    cx,
                ))
                .child(Self::faint(
                    "RMote asks for its password when it is needed.",
                    cx,
                ))
            })
    }
}
