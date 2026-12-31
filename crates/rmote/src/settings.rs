//! What the user has chosen for RMote itself. All its windows share one file.

use std::{
    collections::VecDeque,
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

use gpui_kit::{App, Global};
use rmote_core::{Scheme, Store, StoreError, Stored};
use rmote_terminal::CursorShape;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::{
    motion::Motion,
    theme::{self, Accent, TextSize, Tone},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "every one is a switch of its own"
)]
pub struct Choices {
    /// Start with the tabs that were open the last time.
    pub reopens: bool,
    pub asks_before_closing: bool,
    /// A terminal on a server begins with where one is.
    pub greets: bool,
    /// Shells tell where their commands begin and how they end.
    pub marks: bool,
    /// Terminals on servers outlive the connection.
    pub keeps: bool,
    /// The commands of each server are written down on this computer.
    pub remembers: bool,
    /// What a command line may go on with stands after the cursor.
    pub suggests: bool,
    /// When the list with the next words comes.
    pub completes: Completes,
    /// How a link or a path in the text is opened.
    pub opens_links: LinkClick,
    /// A command that took so many seconds is told about when nobody watches.
    pub tells_after: Option<u16>,
    /// How a server works stands below its terminal.
    pub shows_statistics: bool,
    /// Without these.
    pub hidden_parts: Vec<Part>,
    /// Every so many seconds.
    pub looks_every: u16,
    pub accent: Accent,
    pub tone: Tone,
    /// Soft light behind everything.
    pub has_glow: bool,
    /// Small dots behind everything.
    pub has_grid: bool,
    pub text: TextSize,
    /// Lower rows: more servers and files on the screen.
    pub is_compact: bool,
    /// Files that begin with a dot.
    pub shows_hidden: bool,
    /// Of terminals. `None` is the font that comes with RMote.
    pub font: Option<String>,
    /// In pixels.
    pub letters: u16,
    pub scheme: Scheme,
    pub cursor: Cursor,
    pub animations: Motion,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            reopens: true,
            asks_before_closing: false,
            greets: true,
            marks: true,
            keeps: false,
            remembers: true,
            suggests: true,
            completes: Completes::AfterPause,
            opens_links: LinkClick::Control,
            tells_after: Some(10),
            shows_statistics: true,
            hidden_parts: Vec::new(),
            looks_every: 2,
            accent: Accent::Ice,
            tone: Tone::Black,
            has_glow: true,
            has_grid: true,
            text: TextSize::Normal,
            is_compact: false,
            shows_hidden: true,
            font: None,
            letters: 13,
            scheme: Scheme::default(),
            cursor: Cursor::Block,
            animations: Motion::default(),
        }
    }
}

/// When a terminal offers the next word of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Completes {
    AfterPause,
    OnTab,
    Never,
}

/// What the bar below a terminal tells of the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Part {
    Processor,
    Memory,
    Network,
    Uptime,
    People,
    Disks,
}

impl Part {
    /// In a small window the last ones go first.
    pub const ALL: [Self; 6] = [
        Self::Processor,
        Self::Memory,
        Self::Network,
        Self::Uptime,
        Self::People,
        Self::Disks,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Processor => "CPU",
            Self::Memory => "Memory",
            Self::Network => "Network",
            Self::Uptime => "Uptime",
            Self::People => "Users",
            Self::Disks => "Disks",
        }
    }
}

/// What opens a link in a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkClick {
    /// Together with the key.
    Control,
    Plain,
}

/// Until a program wants another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cursor {
    Block,
    Line,
    Underline,
}

impl Cursor {
    pub const ALL: [Self; 3] = [Self::Block, Self::Line, Self::Underline];

    pub fn shape(self) -> CursorShape {
        match self {
            Self::Block => CursorShape::Block,
            Self::Line => CursorShape::Beam,
            Self::Underline => CursorShape::Underline,
        }
    }
}

impl Choices {
    /// The look as it was in the beginning. What is not on that page stays.
    pub fn reset_look(&mut self) {
        let Self {
            accent,
            tone,
            has_glow,
            has_grid,
            text,
            is_compact,
            animations,
            ..
        } = Self::default();
        (self.accent, self.tone, self.text) = (accent, tone, text);
        (self.is_compact, self.animations) = (is_compact, animations);
        (self.has_glow, self.has_grid) = (has_glow, has_grid);
    }

    pub fn has_own_look(&self) -> bool {
        let mut usual = self.clone();
        usual.reset_look();
        usual != *self
    }
}

impl Serialize for Choices {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

/// A word that this RMote does not know costs only the setting it stands for.
impl<'de> Deserialize<'de> for Choices {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields = serde_json::Map::<String, Value>::deserialize(deserializer)?;
        let understood = fields.into_iter().filter(|(name, value)| {
            let one = serde_json::Map::from_iter([(name.clone(), value.clone())]);
            Self::deserialize(Value::Object(one)).is_ok()
        });
        let understood = Value::Object(understood.collect());
        Self::deserialize(understood).map_err(serde::de::Error::custom)
    }
}

impl Stored for Choices {
    const VERSION: u32 = 1;
}

type Change = Box<dyn Fn(&mut Choices) + Send>;

/// Whoever wants to hear of changes observes this global.
pub struct Held {
    settings: Choices,
    /// `None` when nothing is written.
    writer: Option<Arc<Writer>>,
}

impl Global for Held {}

/// Brings the changes into the file, in their order.
struct Writer {
    store: Store<Choices>,
    waiting: Mutex<VecDeque<Change>>,
    /// Is held as long as one is on its way to the disk.
    turn: Mutex<()>,
}

impl Writer {
    fn waiting(&self) -> std::sync::MutexGuard<'_, VecDeque<Change>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes what is in the file now: another window may have changed something else.
    fn write(&self) {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = std::mem::take(&mut *self.waiting());
        if changes.is_empty() {
            return;
        }
        let act = |settings: &mut Choices| changes.iter().for_each(|change| change(settings));
        let written = match self.store.change(act) {
            // It is not worth repairing.
            Err(StoreError::Broken) => {
                let mut settings = Choices::default();
                act(&mut settings);
                self.store.replace(&settings)
            }
            written => written.map(drop),
        };
        if let Err(error) = written {
            tracing::warn!(%error, "the settings were not written");
        }
    }
}

/// Before the first window is drawn.
pub fn begin(settings: Choices, store: Option<Store<Choices>>, cx: &mut App) {
    let writer = store.map(|store| {
        Arc::new(Writer {
            store,
            waiting: Mutex::default(),
            turn: Mutex::default(),
        })
    });
    theme::apply(&settings, cx);
    cx.set_global(Held { settings, writer });
    cx.on_app_quit(|cx| {
        let writer = cx.global::<Held>().writer.clone();
        async move {
            if let Some(writer) = writer {
                writer.write();
            }
        }
    })
    .detach();
}

static USUAL: LazyLock<Choices> = LazyLock::new(Choices::default);

pub fn get(cx: &App) -> &Choices {
    cx.try_global::<Held>()
        .map_or(&*USUAL, |held| &held.settings)
}

/// Is seen at once, and written beside everything else.
pub fn change(cx: &mut App, change: impl Fn(&mut Choices) + Send + 'static) {
    if !cx.has_global::<Held>() {
        begin(Choices::default(), None, cx);
    }
    let held = cx.global_mut::<Held>();
    change(&mut held.settings);
    let (settings, writer) = (held.settings.clone(), held.writer.clone());
    theme::apply(&settings, cx);
    cx.refresh_windows();
    if let Some(writer) = writer {
        writer.waiting().push_back(Box::new(change));
        cx.background_executor()
            .spawn(async move { writer.write() })
            .detach();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_word_costs_only_itself() {
        let text = r#"{"version":1,"accent":"Plaid","tone":"Midnight","letters":-4,
            "is_compact":true,"animations":"Bonkers","later":{"a":1}}"#;
        let settings: Choices = serde_json::from_str(text).unwrap();
        let wanted = Choices {
            tone: Tone::Midnight,
            is_compact: true,
            ..Choices::default()
        };
        assert_eq!(settings, wanted);
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(serde_json::from_str::<Choices>(&text).unwrap(), wanted);
    }

    #[test]
    fn another_window_keeps_its_change() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        let writer = |change: fn(&mut Choices)| Writer {
            store: Store::new(path.clone()),
            waiting: Mutex::new(VecDeque::from([Box::new(change) as Change])),
            turn: Mutex::default(),
        };
        writer(|settings| settings.tone = Tone::Graphite).write();
        writer(|settings| settings.letters = 16).write();
        let kept: Choices = Store::new(path.clone()).read().unwrap();
        assert_eq!((kept.tone, kept.letters), (Tone::Graphite, 16));
        // A damaged file does not stay in the way.
        std::fs::write(&path, "{").unwrap();
        writer(|settings| settings.letters = 11).write();
        let kept: Choices = Store::new(path).read().unwrap();
        assert_eq!((kept.tone, kept.letters), (Tone::Black, 11));
    }

    #[test]
    fn a_reset_is_about_the_look_only() {
        let mut settings = Choices {
            accent: Accent::Rose,
            has_glow: false,
            letters: 17,
            reopens: false,
            ..Choices::default()
        };
        assert!(settings.has_own_look());
        settings.reset_look();
        assert!(!settings.has_own_look());
        assert_eq!((settings.letters, settings.reopens), (17, false));
    }
}
