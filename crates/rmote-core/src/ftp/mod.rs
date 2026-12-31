//! Files of servers that speak FTP, with or without encryption.

mod line;
mod list;
mod pool;
mod reply;
mod session;
mod tls;

pub(crate) use pool::{Down, Ftp, Up};
use serde::{Deserialize, Serialize};

use crate::Certificates;

/// Whether anybody on the way can read along.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encryption {
    /// Without it only when the user allows that.
    #[default]
    Possible,
    /// From the first byte, on a port of its own.
    Implicit,
    /// The user knows.
    None,
}

impl Encryption {
    pub fn port(self) -> u16 {
        match self {
            Self::Possible | Self::None => 21,
            Self::Implicit => 990,
        }
    }
}

/// What a session needs to speak FTP instead of SSH.
#[derive(Clone, Debug)]
pub struct FtpSettings {
    pub encryption: Encryption,
    pub certificates: Certificates,
}
