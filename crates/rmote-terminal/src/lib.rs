//! What a program prints, as a screen, and what is typed, as bytes. No window and no connection.

mod screen;
mod snapshot;

/// The window must get its turn while output pours in, so this lock is a fair one.
pub use alacritty_terminal::sync::FairMutex;

pub use screen::{Colors, Screen, ScreenEvent};
pub use snapshot::{Cursor, CursorShape, Ink, Modes, Mouse, Row, Run, Size, Snapshot, Style};
