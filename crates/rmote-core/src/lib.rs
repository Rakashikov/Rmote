//! Starts shells and talks to servers. No window, and nothing about what is on the screen.

mod shell;

pub use shell::{Error, Program, Said, Shell, programs};
