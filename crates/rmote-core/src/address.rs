//! Who and where: `user@host:port`, as people write it.

use std::{env, fmt, net::Ipv6Addr, str::FromStr};

use serde::{Deserialize, Serialize};

const PORT: u16 = 22;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Address {
    pub user: Option<String>,
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    #[error("Enter a host, such as user@host")]
    NoHost,
    #[error("The host cannot be read. Write it as user@host or user@host:port")]
    Host,
    #[error("The user name cannot be read")]
    User,
    /// It would be shown, and written down with the address.
    #[error("Leave the password out of the address. RMote asks for it")]
    Password,
    #[error("The port is a number from 1 to 65535")]
    Port,
    #[error("Of the options of ssh only -p and -l are understood")]
    Option,
}

impl TryFrom<String> for Address {
    type Error = AddressError;

    fn try_from(text: String) -> Result<Self, AddressError> {
        text.parse()
    }
}

impl From<Address> for String {
    fn from(address: Address) -> Self {
        address.to_string()
    }
}

impl Address {
    /// Without a name it is the one of Windows, as with ssh.
    pub(crate) fn user_name(&self) -> String {
        self.user
            .clone()
            .unwrap_or_else(|| env::var("USERNAME").unwrap_or_default().to_lowercase())
    }

    /// `usual` is the port when there is none.
    pub(crate) fn read(text: &str, usual: u16) -> Result<Self, AddressError> {
        let (user, place) = match text.rsplit_once('@') {
            Some((user, place)) => (Some(read_user(user)?), place),
            None => (None, text),
        };
        let (host, port) = read_place(place, usual)?;
        Ok(Self { user, host, port })
    }

    /// Without the port when it is this one.
    pub(crate) fn written(&self, usual: u16) -> String {
        let Self { user, host, port } = self;
        let user = user.as_ref().map(|user| format!("{user}@"));
        let place = if *port == usual {
            host.clone()
        } else if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        user.unwrap_or_default() + &place
    }
}

impl FromStr for Address {
    type Err = AddressError;

    fn from_str(text: &str) -> Result<Self, AddressError> {
        let text = text.trim();
        if let Some(command) = text.strip_prefix("ssh ") {
            return read_command(command);
        }
        let text = text
            .strip_prefix("ssh://")
            .map_or(text, |rest| rest.strip_suffix('/').unwrap_or(rest));
        Self::read(text, PORT)
    }
}

/// `ssh -p 2222 user@host`, copied from somewhere.
fn read_command(command: &str) -> Result<Address, AddressError> {
    let (mut place, mut port, mut user) = (None, None, None);
    let mut words = command.split_whitespace();
    while let Some(word) = words.next() {
        let option = word.get(..2).filter(|option| option.starts_with('-'));
        match option {
            Some(option @ ("-p" | "-l")) => {
                let value = match word.get(2..) {
                    Some(value) if !value.is_empty() => value,
                    _ => words.next().ok_or(AddressError::Option)?,
                };
                if option == "-p" {
                    port = Some(read_port(value)?);
                } else {
                    user = Some(read_user(value)?);
                }
            }
            None if place.is_none() && word != "-" => place = Some(word.parse::<Address>()?),
            _ => return Err(AddressError::Option),
        }
    }
    let address = place.ok_or(AddressError::NoHost)?;
    Ok(Address {
        user: user.or(address.user),
        host: address.host,
        port: port.unwrap_or(address.port),
    })
}

fn read_user(user: &str) -> Result<String, AddressError> {
    // Letters only of those that are seen: the name is shown when asking for the password.
    let is_fine = |letter: char| letter.is_alphanumeric() || letter.is_ascii_graphic();
    if user.contains(':') {
        return Err(AddressError::Password);
    }
    if user.is_empty() || user.starts_with('-') || !user.chars().all(is_fine) {
        return Err(AddressError::User);
    }
    Ok(user.to_owned())
}

fn read_place(place: &str, usual: u16) -> Result<(String, u16), AddressError> {
    if place.is_empty() {
        return Err(AddressError::NoHost);
    }
    if let Some(rest) = place.strip_prefix('[') {
        let (host, port) = rest.split_once(']').ok_or(AddressError::Host)?;
        let port = match port.strip_prefix(':') {
            Some(port) => read_port(port)?,
            None if port.is_empty() => usual,
            None => return Err(AddressError::Host),
        };
        return Ok((read_long(host)?, port));
    }
    match place.split_once(':') {
        Some((_, rest)) if rest.contains(':') => Ok((read_long(place)?, usual)),
        Some((host, port)) => Ok((read_name(host)?, read_port(port)?)),
        None => Ok((read_name(place)?, usual)),
    }
}

/// An address of IPv6, perhaps with the number of the network card: `fe80::1%12`.
fn read_long(host: &str) -> Result<String, AddressError> {
    let (address, card) = host.split_once('%').unwrap_or((host, "0"));
    let is_card = !card.is_empty() && card.chars().all(|sign| sign.is_ascii_alphanumeric());
    if address.parse::<Ipv6Addr>().is_err() || !is_card {
        return Err(AddressError::Host);
    }
    Ok(host.to_owned())
}

fn read_name(host: &str) -> Result<String, AddressError> {
    let is_fine = |letter: char| letter.is_alphanumeric() || matches!(letter, '.' | '-' | '_');
    if host.is_empty() || host.starts_with('-') || !host.chars().all(is_fine) {
        return Err(AddressError::Host);
    }
    Ok(host.to_owned())
}

fn read_port(port: &str) -> Result<u16, AddressError> {
    port.parse()
        .ok()
        .filter(|port| *port != 0)
        .ok_or(AddressError::Port)
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.written(PORT))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    fn read(text: &str) -> (Option<String>, String, u16) {
        let Address { user, host, port } = text.parse().unwrap();
        (user, host, port)
    }

    fn is(user: &str, host: &str, port: u16) -> (Option<String>, String, u16) {
        let user = (!user.is_empty()).then(|| user.to_owned());
        (user, host.to_owned(), port)
    }

    #[test]
    fn a_password_does_not_belong_into_an_address() {
        for text in [
            "ssh://me:secret@web",
            "me:se@cret@web:22",
            "ssh -l me:secret web",
        ] {
            let error = text.parse::<Address>().unwrap_err();
            assert_eq!(error, AddressError::Password, "{text}");
            assert!(!error.to_string().contains("secret"));
        }
    }

    #[test]
    fn the_usual_ways_to_write_it_are_read() {
        assert_eq!(read("deploy@10.0.4.11"), is("deploy", "10.0.4.11", 22));
        assert_eq!(read(" deploy@web:2222 "), is("deploy", "web", 2222));
        assert_eq!(read("web"), is("", "web", 22));
        assert_eq!(read("ssh://deploy@web:2222/"), is("deploy", "web", 2222));
        assert_eq!(read("ssh deploy@web -p 2222"), is("deploy", "web", 2222));
        assert_eq!(read("ssh -p2222 -l deploy web"), is("deploy", "web", 2222));
    }

    #[test]
    fn long_addresses_are_read() {
        assert_eq!(read("me@[fe80::1]:2222"), is("me", "fe80::1", 2222));
        assert_eq!(read("fe80::1"), is("", "fe80::1", 22));
        assert_eq!(read("fe80::1%12"), is("", "fe80::1%12", 22));
    }

    #[test]
    fn users_may_have_signs_in_their_names() {
        assert_eq!(read(r"DOMAIN\me@web"), is(r"DOMAIN\me", "web", 22));
        assert_eq!(read("a@b@web"), is("a@b", "web", 22));
    }

    #[test]
    fn what_is_no_address_is_refused() {
        for text in [
            "",
            "  ",
            "@web",
            "me@",
            "web:0",
            "web:99999",
            "web:",
            "web:ssh",
            "we b",
            "web\u{1b}[2J",
            "web\u{202e}",
            "-oProxyCommand=x",
            "me@-x",
            "[fe80::1",
            "[web]:22",
            "a:b:c",
            "ssh web -o ProxyCommand=x",
            "ssh web -p",
            "m\u{7}e@web",
        ] {
            assert!(text.parse::<Address>().is_err(), "{text:?}");
        }
    }

    #[test]
    fn it_is_written_as_it_is_read() {
        for text in ["me@web", "web:2222", "me@[fe80::1]:2222", "me@fe80::1"] {
            assert_eq!(text.parse::<Address>().unwrap().to_string(), text);
        }
    }
}
