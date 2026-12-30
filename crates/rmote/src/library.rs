//! The list of servers, as the window sees it. What the user changes is there at once, and is
//! written beside everything else.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use async_channel::Sender;
use gpui_kit::{App, AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity};
use rmote_core::{Address, Change, Entry, Hosts, Store, StoreError, Vault};

use crate::{place::Place, remembering, settings::Choices};

/// What was read before the window opened.
pub struct Kept {
    store: Option<Store<Hosts>>,
    hosts: Result<Hosts, StoreError>,
    pub(crate) places: Option<Store<Place>>,
    pub place: Place,
    pub(crate) choices_store: Option<Store<Choices>>,
    pub choices: Choices,
    /// Where all of it is.
    pub(crate) folder: Option<PathBuf>,
    /// Where shortcuts go. `None` when nobody knows.
    pub desktop: Option<PathBuf>,
}

impl Kept {
    /// Reads the files of RMote in this folder. Waits for the disk.
    pub fn read(folder: &Path) -> Self {
        let store = Store::new(folder.join("hosts.json"));
        let places = Store::new(folder.join("session.json"));
        let choices = Store::new(folder.join("settings.json"));
        Self {
            choices: choices.read().unwrap_or_default(),
            choices_store: Some(choices),
            // Without it RMote simply begins anew.
            place: places.read().unwrap_or_default(),
            places: Some(places),
            hosts: store.read(),
            store: Some(store),
            folder: Some(folder.to_owned()),
            desktop: None,
        }
    }

    /// For a window that a shortcut opens beside the usual one, which remembers its tabs itself.
    #[must_use]
    pub fn for_a_visit(mut self) -> Self {
        self.place.tabs.clear();
        self.place.splits.clear();
        self.places = None;
        self
    }

    /// Nothing is there, and nothing will stay.
    pub fn nowhere() -> Self {
        Self {
            store: None,
            hosts: Ok(Hosts::default()),
            places: None,
            place: Place::default(),
            choices_store: None,
            choices: Choices::default(),
            folder: None,
            desktop: None,
        }
    }

    /// Where Windows wants the files of programs to be.
    pub fn folder_of_the_user() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("RMote"))
    }
}

pub struct Library {
    hosts: Hosts,
    /// Why the list cannot be used.
    problem: Option<SharedString>,
    vault: Vault,
    /// `None` when nothing is written.
    writer: Option<Arc<Writer>>,
    /// Says that there is something to write.
    wake: Sender<()>,
    _writing: Task<()>,
}

/// Brings the changes into the file, in their order.
struct Writer {
    store: Store<Hosts>,
    waiting: Mutex<VecDeque<Change>>,
    /// Is held as long as one is on its way to the disk.
    turn: Mutex<()>,
}

type Written = Result<Hosts, (StoreError, Option<Hosts>)>;

impl Writer {
    fn add(&self, change: Change) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.push_back(change);
    }

    fn next(&self) -> Option<Change> {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.pop_front()
    }

    fn is_done(&self) -> bool {
        let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.is_empty()
    }

    /// Waits for the disk. `None` when there was nothing to write.
    fn write_one(&self) -> Option<Written> {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let change = self.next()?;
        let written = self.store.change(|hosts| hosts.apply(change));
        // What is there counts, and not what the window wishes.
        Some(written.map_err(|error| (error, self.store.read().ok())))
    }
}

/// A change could not be written, and why.
pub struct NotWritten(pub SharedString);

impl EventEmitter<NotWritten> for Library {}

impl Library {
    pub fn new(kept: Kept, vault: Vault, cx: &mut Context<Self>) -> Self {
        let Kept { store, hosts, .. } = kept;
        let problem = hosts.as_ref().err().map(|error| {
            let what = format!(
                "The list of servers cannot be read: {error}. RMote leaves the file as it is."
            );
            what.into()
        });
        let hosts = hosts.unwrap_or_default();
        let (wake, woken) = async_channel::unbounded();
        let store = store.filter(|_| problem.is_none());
        let writer = store.map(|store| {
            Arc::new(Writer {
                store,
                waiting: Mutex::default(),
                turn: Mutex::default(),
            })
        });
        let writes = writer.clone();
        let writing = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Some(writer) = writes else {
                return;
            };
            while let Ok(()) = woken.recv().await {
                let one = writer.clone();
                let written = cx
                    .background_executor()
                    .spawn(async move { one.write_one() });
                let Some(written) = written.await else {
                    continue;
                };
                let is_last = writer.is_done();
                let told = this.update(cx, |this, cx| this.hear(written, is_last, cx));
                if told.is_err() {
                    return;
                }
            }
        });
        Self {
            hosts,
            problem,
            vault,
            writer,
            wake,
            _writing: writing,
        }
    }

    pub fn hosts(&self) -> &Hosts {
        &self.hosts
    }

    pub fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref()
    }

    pub fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        if let Some(problem) = &self.problem {
            // Nobody has to hear that a visit was not written down.
            if !matches!(change, Change::Used(_) | Change::Saw(..)) {
                cx.emit(NotWritten(problem.clone()));
            }
            return;
        }
        self.hosts.apply(change.clone());
        if let Change::Remove(id) = change {
            remembering::remove(id, cx);
        }
        if let Some(writer) = &self.writer {
            writer.add(change);
            let _ = self.wake.try_send(());
        }
        cx.notify();
    }

    /// The program ends, so this waits for the disk.
    pub fn write_now(&self) {
        let Some(writer) = &self.writer else {
            return;
        };
        while let Some(written) = writer.write_one() {
            if let Err((error, _)) = written {
                tracing::warn!(%error, "the list of servers was not saved");
                // Whatever is wrong takes time with every single one.
                return;
            }
        }
    }

    fn hear(&mut self, written: Written, is_last: bool, cx: &mut Context<Self>) {
        let there = match written {
            Ok(hosts) => Some(hosts),
            Err((error, there)) => {
                let why = format!("The list of servers was not saved: {error}");
                cx.emit(NotWritten(why.into()));
                there
            }
        };
        // Otherwise a change that still waits would vanish for a moment.
        if let Some(there) = there.filter(|there| is_last && *there != self.hosts) {
            self.hosts = there;
            cx.notify();
        }
    }

    /// Those that an RMote without a list of passwords has kept come into it.
    pub fn adopt_secrets(&self, keys: &[PathBuf], cx: &App) {
        // Without the servers nobody knows where to look. The next start may.
        if self.problem.is_some() {
            return;
        }
        let (vault, wanted) = (self.vault.clone(), self.hosts.may_have_secrets(keys));
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = vault.adopt(&wanted) {
                    tracing::warn!(%error, "the older passwords are not in the list");
                }
            })
            .detach();
    }

    /// The password for this address, unless a server of the list still uses it.
    pub fn forget(&self, address: &Address, cx: &Context<Self>) {
        let entry = Entry::password(address);
        let is_used = |host: &rmote_core::Host| {
            let other = &host.address;
            let is_same_name = other.user.is_none() || other.user == address.user;
            entry.is_at(other) && (is_same_name || address.user.is_none())
        };
        if self.hosts.hosts().iter().any(is_used) {
            return;
        }
        let (vault, address) = (self.vault.clone(), address.clone());
        cx.background_executor()
            .spawn(async move {
                // Without a name it was open to everybody.
                let forgotten = match address.user {
                    Some(_) => vault.forget(&entry),
                    None => vault.forget_server(&address),
                };
                if let Err(error) = forgotten {
                    tracing::warn!(%error, "a password was not forgotten");
                }
            })
            .detach();
    }
}
