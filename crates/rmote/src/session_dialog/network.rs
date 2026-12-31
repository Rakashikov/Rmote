//! The way to the server.

use gpui_kit::{
    Context, Div, ParentElement as _, Styled as _,
    component::{input::Input, v_flex},
    prelude::FluentBuilder as _,
};
use rmote_core::ProxyKind;

use super::{Field, Kind, SessionForm};
use crate::{controls, theme};

impl SessionForm {
    pub(super) fn render_network(&self, cx: &Context<Self>) -> Div {
        let fields = &self.fields;
        let is_ssh = self.kind != Kind::Ftp;
        let hosts = self.hosts(cx).into_iter().map(|host| host.name).collect();
        let hosts = Self::suggest("servers in between", "Servers", hosts, &fields.through);
        let kinds = [
            (None, "None"),
            (Some(ProxyKind::Socks5), "SOCKS5"),
            (Some(ProxyKind::Http), "HTTP"),
        ];
        let kinds = Self::choose(
            "proxy",
            kinds,
            self.proxy,
            |this, kind| this.proxy = kind,
            cx,
        );
        let port = self.field(
            "proxy port",
            "Port",
            Some(Field::ProxyPort),
            Input::new(&fields.proxy_port),
            cx,
        );
        v_flex()
            .child(self.render_road(cx))
            .when(is_ssh, |part| {
                part.child(
                    v_flex()
                        .py_3()
                        .gap_1()
                        .child(self.field(
                            "through",
                            "Go through another server",
                            Some(Field::Through),
                            Input::new(&fields.through).suffix(hosts),
                            cx,
                        ))
                        .child(Self::small(
                            "When this one cannot be reached directly (jump host). One of your servers, or an address such as me@jump:22",
                            cx,
                        )),
                )
            })
            .child(controls::setting(
                "Use a proxy",
                "Usually in a company network",
                kinds,
                cx,
            ))
            .when(self.proxy.is_some(), |part| {
                part.child(
                    v_flex()
                        .py_3()
                        .gap_3()
                        .child(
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
                        .child(Self::small(
                            "RMote asks for its password when it is needed",
                            cx,
                        )),
                )
            })
            .when(is_ssh, |part| {
                part.child(Self::switch(
                    "compression",
                    "Compress",
                    "Helps only on slow lines",
                    self.draft.options.ssh.compression,
                    |this, is_on| this.draft.options.ssh.compression = is_on,
                    cx,
                ))
            })
    }
}
