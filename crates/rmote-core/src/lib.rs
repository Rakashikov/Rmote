//! Starts shells and talks to servers. No window, and nothing about what is on the screen.

mod address;
mod known_hosts;
mod shell;

pub use address::{Address, AddressError};
pub use known_hosts::{Known, KnownHosts};
pub use shell::{Error, Program, Said, Shell, programs};
