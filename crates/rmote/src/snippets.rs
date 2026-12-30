//! The commands that are kept. All windows of RMote share one file.

use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use gpui_kit::{App, Global, SharedString};
use rmote_core::{Snippets, Store, StoreError};

type Change = Box<dyn Fn(&mut Snippets) + Send>;

pub struct Held {
    snippets: Snippets,
    /// Why nothing that is changed now will stay.
    problem: Option<SharedString>,
    writer: Option<Arc<Writer>>,
}

impl Global for Held {}

/// Brings the changes into the file, in their order.
struct Writer {
    store: Store<Snippets>,
    waiting: Mutex<VecDeque<Change>>,
    /// Is held as long as one is on its way to the disk.
    turn: Mutex<()>,
}

impl Writer {
    fn waiting(&self) -> MutexGuard<'_, VecDeque<Change>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns what is in the file then. One that is damaged stays as it is: somebody has written
    /// all of it by hand.
    fn write(&self) -> Result<Snippets, StoreError> {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = std::mem::take(&mut *self.waiting());
        if changes.is_empty() {
            return self.store.read();
        }
        let written = self
            .store
            .change(|all| changes.iter().for_each(|change| change(all)));
        if written.is_err() {
            // The next time, before what has come since.
            let mut waiting = self.waiting();
            for change in changes.into_iter().rev() {
                waiting.push_front(change);
            }
        }
        written
    }
}

/// Before the first window is drawn. Without a folder nothing stays.
pub fn begin(folder: Option<&Path>, cx: &mut App) {
    let writer = folder.map(|folder| {
        Arc::new(Writer {
            store: Store::new(folder.join("snippets.json")),
            waiting: Mutex::default(),
            turn: Mutex::default(),
        })
    });
    cx.set_global(Held {
        snippets: Snippets::default(),
        problem: None,
        writer,
    });
    cx.on_app_quit(|cx| {
        let writer = cx.global::<Held>().writer.clone();
        async move {
            if let Some(writer) = writer {
                let _ = writer.write();
            }
        }
    })
    .detach();
    refresh(cx);
}

pub fn all(cx: &App) -> Snippets {
    let held = cx.try_global::<Held>();
    held.map(|held| held.snippets.clone()).unwrap_or_default()
}

pub fn problem(cx: &App) -> Option<SharedString> {
    cx.try_global::<Held>()?.problem.clone()
}

/// Is seen at once, and written beside everything else.
pub fn change(cx: &mut App, change: impl Fn(&mut Snippets) + Send + 'static) {
    if !cx.has_global::<Held>() {
        begin(None, cx);
    }
    let held = cx.global_mut::<Held>();
    change(&mut held.snippets);
    if let Some(writer) = &held.writer {
        writer.waiting().push_back(Box::new(change));
    }
    refresh(cx);
}

/// Brings everything into the file, and what other windows have changed out of it.
pub fn refresh(cx: &mut App) {
    let held = cx.try_global::<Held>();
    let Some(writer) = held.and_then(|held| held.writer.clone()) else {
        return;
    };
    let work = writer.clone();
    let writing = cx.background_executor().spawn(async move { work.write() });
    cx.spawn(async move |cx| {
        let written = writing.await;
        cx.update(|cx| {
            let held = cx.global_mut::<Held>();
            match written {
                // What has been changed since is not in it.
                Ok(snippets) if writer.waiting().is_empty() => {
                    held.snippets = snippets;
                    held.problem = None;
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "the snippets were not written");
                    let why = format!("snippets.json: {error}. Changes are lost at the end.");
                    held.problem = Some(why.into());
                }
            }
        });
    })
    .detach();
}
