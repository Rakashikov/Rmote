//! Starts shells and talks to servers. No window, and nothing about what is on the screen.

mod address;
mod completion;
mod confirm;
mod editing;
mod errand;
mod file_work;
mod files;
mod health;
mod history;
mod hook;
mod hosts;
pub mod insight;
mod kept;
mod known_hosts;
mod lock;
mod options;
mod passwords;
pub mod pulse;
mod remote;
mod remote_path;
mod route;
mod secret;
mod secrets;
mod session;
mod shell;
mod shortcut;
mod sign_in;
mod snippets;
mod socks;
mod store;
mod tmux;
mod transfer;
mod transfers;
mod tunnels;
mod vault;

pub use address::{Address, AddressError};
pub use completion::{Asked, Helper, Offered};
pub use confirm::Confirmed;
pub use editing::{Editing, Saved};
pub use files::{FileError, Files, Inside, Item, Kind};
pub use health::{Disk, Health, Need, Room, Seen};
pub use history::{Done, History, has_secret, may_be_kept};
pub use hook::{ShellKind, hook, hook_here, new_word};
pub use hosts::{Change, Color, Folder, Host, Hosts, Recent, Way};
pub use kept::{Hold, Picture};
pub use known_hosts::{Known, KnownHosts};
pub use options::{
    Bookmark, Hop, Network, Options, Proxy, ProxyKind, Route, Scheme, SshOptions, TERM,
    TerminalOptions, Through, What, Wsl,
};
pub use passwords::{Credential, Keeping, Passwords, Policy, With};
pub use remote_path::{RemotePath, safe_name, shown};
pub use secret::Secret;
pub use secrets::{Keep, Offer};
pub use session::{Agent, Answer, Prompt, Question, Session, Settings, Start, Status, Times};
pub use shell::{Error, Program, Said, Shell, choose_program, edit, programs};
pub use shortcut::{OPEN, desktop, shortcut};
pub use snippets::{Field, Snippet, Snippets, Where, fields, fill, import};
pub use store::{Store, StoreError, Stored};
pub use tmux::KeptSession;
pub use transfer::{Clash, Clashing, Outcome, Progress, Side, download, upload};
pub use transfers::{Direction, State, Transfer, Transfers};
pub use tunnels::{Course, End, Obstacle, Tunnel, TunnelList, TunnelState, Tunnels, free_port};
pub use vault::{Entry, Vault, VaultError};
