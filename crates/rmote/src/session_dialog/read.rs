//! Makes a server of what was typed.

use std::path::PathBuf;

use gpui_kit::{App, Context, Entity, SharedString, Window, component::input::InputState};
use rmote_core::{
    Address, AddressError, Host, Network, Proxy, SshOptions, TERM, Through, Way, What, Wsl,
};

use super::{Choice, Field, Kind, SessionForm, Who, Wrong};

/// Windows copies a path together with quotation marks.
fn path(text: &str) -> Option<PathBuf> {
    let text = text.trim_matches('"');
    (!text.is_empty()).then(|| PathBuf::from(text))
}

impl SessionForm {
    fn some(field: &Entity<InputState>, cx: &App) -> Option<String> {
        Some(Self::text(field, cx)).filter(|text| !text.is_empty())
    }

    /// `me@web:2222` in the field of the host belongs into three, and so does `ssh -p 2222 me@web`.
    pub(super) fn take_apart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = Self::text(&self.fields.host, cx);
        let Ok(typed) = Host::typed(&text) else {
            return;
        };
        let address = typed.address;
        if address.host == text || self.kind == Kind::Wsl {
            return;
        }
        if let What::Ftp(encryption) = typed.what {
            self.with_port(
                |this| (this.kind, this.encryption) = (Kind::Ftp, encryption),
                window,
                cx,
            );
        }
        if let Some(user) = address.user {
            Self::write(&self.fields.user, user, window, cx);
            self.who = Who::User;
            self.credential = None;
        }
        // Without `ftp://` nobody has said that it is 22.
        if address.port != 22 || matches!(typed.what, What::Ftp(_)) {
            Self::write(&self.fields.port, address.port.to_string(), window, cx);
        }
        Self::write(&self.fields.host, address.host, window, cx);
        cx.notify();
    }

    pub(super) fn read(&self, cx: &App) -> Result<Host, Wrong> {
        let mut host = self.draft.clone();
        if self.kind == Kind::Wsl {
            self.read_system(&mut host, cx)?;
        } else {
            host.what = match self.kind {
                Kind::Sftp => What::Sftp,
                Kind::Ftp => What::Ftp(self.encryption),
                _ => What::Ssh,
            };
            host.address = self.read_address(cx)?;
            host.credential = self.credential.filter(|_| self.who == Who::Credential);
            if self.who == Who::Credential && host.credential.is_none() {
                return Err((Field::User, "Choose a credential".into()));
            }
            host.way = self.read_way(cx)?;
            host.options.network = self.read_network(cx)?;
            host.options.ssh.command = Self::some(&self.fields.command, cx);
            if self.kind == Kind::Ftp {
                host.options.ssh = SshOptions::default();
            }
        }
        self.read_terminal(&mut host, cx)?;
        host.name = Self::some(&self.fields.name, cx).unwrap_or_else(|| host.address.host.clone());
        host.folder = Self::some(&self.fields.folder, cx);
        host.options.bookmark.note = Self::text(&self.fields.note, cx);
        self.check_way_there(&host, cx)?;
        Ok(host)
    }

    fn read_system(&self, host: &mut Host, cx: &App) -> Result<(), Wrong> {
        let fields = &self.fields;
        let system = Self::some(&fields.system, cx);
        // The list shows and finds it by this.
        let name = system.as_deref().unwrap_or("WSL");
        let address = name.parse::<Address>();
        host.address = address
            .ok()
            .filter(|address| address.host == name)
            .ok_or_else(|| (Field::Host, "There is no system with such a name".into()))?;
        host.what = What::Wsl(Wsl {
            system,
            user: Self::some(&fields.system_user, cx),
            folder: Self::some(&fields.system_folder, cx),
            command: Self::some(&fields.system_command, cx),
        });
        host.credential = None;
        host.way = Way::Any;
        host.options.network = Network::default();
        Ok(())
    }

    fn port(text: &str, usual: u16, field: Field) -> Result<u16, Wrong> {
        if text.is_empty() {
            return Ok(usual);
        }
        let port = text.parse().ok().filter(|port| *port != 0);
        port.ok_or_else(|| (field, AddressError::Port.to_string().into()))
    }

    /// `user` may be nothing. Nothing gets in that could not be written down.
    fn address(
        host: &str,
        port: u16,
        user: Option<String>,
        fields: (Field, Field),
    ) -> Result<Address, Wrong> {
        let said = |error: AddressError| SharedString::from(error.to_string());
        let place = host.parse::<Address>();
        let place = place.map_err(|error| (fields.0, said(error)))?;
        let address = Address {
            user,
            port,
            ..place
        };
        match address.to_string().parse::<Address>() {
            Ok(read) if read == address => Ok(address),
            _ => Err((fields.1, said(AddressError::User))),
        }
    }

    fn read_address(&self, cx: &App) -> Result<Address, Wrong> {
        let host = Self::text(&self.fields.host, cx);
        if host.is_empty() {
            return Err((Field::Host, "Enter a server".into()));
        }
        let port = Self::port(
            &Self::text(&self.fields.port, cx),
            self.usual_port(),
            Field::Port,
        )?;
        let user = Self::some(&self.fields.user, cx);
        let user = user.filter(|_| self.who == Who::User);
        if user.is_none() && self.who == Who::User {
            return Err((Field::User, "Enter a name".into()));
        }
        Self::address(&host, port, user, (Field::Host, Field::User))
    }

    pub(super) fn read_way(&self, cx: &App) -> Result<Way, Wrong> {
        if self.kind == Kind::Ftp {
            return Ok(Way::Any);
        }
        Ok(match self.choice {
            Choice::Any => Way::Any,
            Choice::Password => Way::Password,
            Choice::Agent => Way::Agent,
            // The credential knows better.
            Choice::Key if self.who == Who::Credential => Way::Any,
            Choice::Key => match path(&Self::text(&self.fields.key, cx)) {
                Some(path) => Way::Key(path),
                None => return Err((Field::Key, "Choose the file of the key".into())),
            },
        })
    }

    pub(super) fn read_terminal(&self, host: &mut Host, cx: &App) -> Result<(), Wrong> {
        let fields = &self.fields;
        let number = |field: &Entity<InputState>, least: u16, most: u16, wrong: Field| {
            let Some(text) = Self::some(field, cx) else {
                return Ok(None);
            };
            let number = text.parse().ok();
            let number = number.filter(|number| (least..=most).contains(number));
            let said = || format!("Enter a number from {least} to {most}");
            number.map(Some).ok_or_else(|| (wrong, said().into()))
        };
        let terminal = &mut host.options.terminal;
        if self.has_own_look {
            terminal.font = Self::some(&fields.font, cx);
            terminal.size = number(&fields.size, 6, 72, Field::Size)?;
        } else {
            (terminal.font, terminal.size, terminal.colors) = (None, None, None);
        }
        terminal.paste_delay = number(&fields.delay, 0, 10_000, Field::Delay)?.filter(|it| *it > 0);
        terminal.kind = Self::some(&fields.term, cx).unwrap_or_else(|| TERM.to_owned());
        terminal.log = path(&Self::text(&fields.log, cx));
        Ok(())
    }

    fn read_network(&self, cx: &App) -> Result<Network, Wrong> {
        let fields = &self.fields;
        let through = Self::some(&fields.through, cx).filter(|_| self.kind != Kind::Ftp);
        let through = through.map(|text| {
            let known = self.hosts(cx).into_iter().find(|host| host.name == text);
            match known {
                Some(host) => Ok(Through::Host(host.id)),
                None => match text.parse::<Address>() {
                    Ok(address) => Ok(Through::Address(address)),
                    Err(error) => Err((Field::Through, SharedString::from(error.to_string()))),
                },
            }
        });
        let proxy = self.proxy.map(|kind| {
            let host = Self::text(&fields.proxy, cx);
            if host.is_empty() {
                return Err((Field::Proxy, "Enter where the proxy is".into()));
            }
            let usual = match kind {
                rmote_core::ProxyKind::Socks5 => 1080,
                rmote_core::ProxyKind::Http => 8080,
            };
            let port = Self::text(&fields.proxy_port, cx);
            let port = Self::port(&port, usual, Field::ProxyPort)?;
            let user = Self::some(&fields.proxy_user, cx);
            let address = Self::address(&host, port, user, (Field::Proxy, Field::Proxy))?;
            Ok(Proxy { kind, address })
        });
        Ok(Network {
            through: through.transpose()?,
            proxy: proxy.transpose()?,
        })
    }

    fn check_way_there(&self, host: &Host, cx: &App) -> Result<(), Wrong> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Ok(());
        };
        let library = workspace.read(cx).library().read(cx);
        // As it will be when this one is in the list.
        let mut hosts = library.hosts().clone();
        hosts.apply(rmote_core::Change::Put(host.clone()));
        match hosts.route(host).problem {
            Some(problem) => Err((Field::Through, problem.into())),
            None => Ok(()),
        }
    }

    /// Those that this one could go through.
    pub(super) fn hosts(&self, cx: &App) -> Vec<Host> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let library = workspace.read(cx).library().read(cx);
        let hosts = library.hosts().hosts().iter();
        let fits = |host: &&Host| host.is_ssh() && host.id != self.draft.id;
        hosts.filter(fits).cloned().collect()
    }
}
