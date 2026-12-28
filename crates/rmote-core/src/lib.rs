//! Starts shells and talks to servers. No window, and nothing about what is on the screen.

mod address;
mod known_hosts;
mod remote;
mod secret;
mod session;
mod shell;
mod sign_in;

pub use address::{Address, AddressError};
pub use known_hosts::{Known, KnownHosts};
pub use secret::Secret;
pub use session::{Agent, Answer, Prompt, Question, Session, Settings, Status, Times};
pub use shell::{Error, Program, Said, Shell, programs};
