//! What a program prints, as a screen, and what is typed, as bytes. No window and no connection.

mod blocks;
mod frame;
mod keys;
mod limits;
mod line;
mod links;
mod screen;
mod snapshot;
mod words;

/// The window must get its turn while output pours in, so this lock is a fair one.
pub use alacritty_terminal::sync::FairMutex;

pub use blocks::{Block, BlockState, Seen};
pub use keys::{Act, Button, Held, Key, paste, paste_starts_commands, point, press};
pub use line::{Line, Word, is_only_data, words};
pub use links::{Link, Target};
pub use screen::{Back, Colors, Extent, Screen, ScreenEvent, Spot, Way};
pub use snapshot::{Cursor, CursorShape, Ink, Modes, Mouse, Row, Run, Size, Snapshot, Style};
