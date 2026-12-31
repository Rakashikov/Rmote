//! What a server or a WSL system wants to have its own way. Whatever is as usual is not written down.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Address, Color, Encryption, TunnelList, Way};

pub(crate) fn is_usual<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// What opens with it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    #[default]
    Ssh,
    /// Only the files.
    Sftp,
    /// Only the files, from a server that does not speak SSH.
    Ftp(Encryption),
    Wsl(Wsl),
}

impl What {
    /// Where it is, as somebody could type it.
    pub fn place(&self, address: &Address) -> String {
        match self {
            Self::Ftp(encryption) => {
                let kind = match encryption {
                    Encryption::Implicit => "ftps",
                    Encryption::Possible | Encryption::None => "ftp",
                };
                format!("{kind}://{}", address.written(encryption.port()))
            }
            Self::Ssh | Self::Sftp | Self::Wsl(_) => address.to_string(),
        }
    }
}

/// A system of Linux on this computer. Its name stands in the address of the host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wsl {
    /// The one that Windows takes when nobody says which.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    #[serde(skip_serializing_if = "is_usual")]
    pub ssh: SshOptions,
    #[serde(skip_serializing_if = "is_usual")]
    pub terminal: TerminalOptions,
    #[serde(skip_serializing_if = "is_usual")]
    pub network: Network,
    #[serde(skip_serializing_if = "is_usual")]
    pub bookmark: Bookmark,
    #[serde(skip_serializing_if = "is_usual")]
    pub tunnels: TunnelList,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshOptions {
    pub compression: bool,
    /// Instead of a shell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// A shell follows the command.
    pub stays_open: bool,
    pub shows_files: bool,
    /// The files go where the terminal goes.
    pub follows_folder: bool,
    /// Whether RMote may ask if it shall work with the files as root.
    pub offers_root: bool,
    /// Terminals outlive the connection. `None` is what the settings of RMote say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keeps: Option<bool>,
}

impl Default for SshOptions {
    fn default() -> Self {
        Self {
            compression: false,
            command: None,
            stays_open: false,
            shows_files: true,
            follows_folder: false,
            offers_root: true,
            keeps: None,
        }
    }
}

/// What programs may expect of the terminal.
pub const TERM: &str = "xterm-256color";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// In pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u16>,
    /// `None` is what the settings of RMote say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colors: Option<Scheme>,
    /// `^H` instead of `DEL`, for old systems.
    pub backspace_is_h: bool,
    pub kind: String,
    /// Everything that programs write goes there as well.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<PathBuf>,
    /// Milliseconds between two pasted lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paste_delay: Option<u16>,
    /// Colours for words such as `error`.
    pub highlights: bool,
    /// Whether its shell marks its commands. `None` is what the settings of RMote say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marks: Option<bool>,
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self {
            font: None,
            size: None,
            colors: None,
            backspace_is_h: false,
            kind: TERM.to_owned(),
            log: None,
            paste_delay: None,
            highlights: false,
            marks: None,
        }
    }
}

/// By name, so that the look can change without the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    #[default]
    Rmote,
    Light,
    SolarizedDark,
    SolarizedLight,
}

impl Scheme {
    pub const ALL: [Self; 4] = [
        Self::Rmote,
        Self::Light,
        Self::SolarizedDark,
        Self::SolarizedLight,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Rmote => "RMote",
            Self::Light => "Light",
            Self::SolarizedDark => "Solarized Dark",
            Self::SolarizedLight => "Solarized Light",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Network {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<Through>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy: Option<Proxy>,
}

/// The server in between.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Through {
    /// One of the list, with its own way to sign in and its own way there.
    Host(u64),
    Address(Address),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyKind {
    #[default]
    Socks5,
    Http,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proxy {
    pub kind: ProxyKind,
    /// Its name, if it wants one, and where it is.
    pub address: Address,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bookmark {
    /// Programs cannot change what the tab is called.
    pub locks_title: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Says so when the connection is lost while nobody looks.
    pub tells_of_loss: bool,
}

/// How to get to a server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Route {
    /// In front of everything else.
    pub proxy: Option<Proxy>,
    /// The nearest first. The server itself is not one of them.
    pub hops: Vec<Hop>,
    /// There is no such way, and why.
    pub problem: Option<String>,
}

/// A server in between.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hop {
    pub name: String,
    pub address: Address,
    pub way: Way,
    pub credential: Option<u64>,
}
