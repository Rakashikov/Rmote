//! Which secret to use without a question, and which to remember afterwards.

use async_channel::Sender;

use crate::{Entry, Policy, Secret, Vault, VaultError, session::aside};

/// A server that hangs up instead of an answer gets a remembered secret once more, because the
/// network may have been the reason. After that it may be wrong, and somebody has to look at it.
const TRIES: usize = 2;

/// Something worked, and the rules say that the user decides whether it is remembered. Forgets the
/// secret when it is dropped.
#[derive(Clone, Debug)]
pub struct Offer {
    pub entry: Entry,
    /// There is one already, and it is not right any more.
    pub is_newer: bool,
    secret: Secret,
    vault: Vault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Yes,
    NotNow,
    /// Nobody asks again for this server.
    Never,
}

impl Offer {
    /// Takes a moment, so never call it from the thread of the window.
    pub fn answer(&self, keep: Keep) -> Result<(), VaultError> {
        match keep {
            Keep::Yes => return self.vault.put(&self.entry, &self.secret),
            Keep::NotNow => {}
            Keep::Never => {
                self.vault.change(|list| {
                    if !list.never.contains(&self.entry) {
                        list.never.push(self.entry.clone());
                    }
                })?;
            }
        }
        if self.is_newer {
            drop_old(&self.vault, &self.entry)?;
        }
        Ok(())
    }
}

/// An old one would only be wrong next time. Other servers may still take that of a credential.
fn drop_old(vault: &Vault, entry: &Entry) -> Result<(), VaultError> {
    match entry {
        Entry::Credential(_) => Ok(()),
        _ => vault.forget(entry),
    }
}

pub(crate) enum Kept {
    Yes(Secret),
    No,
    /// There is one, behind the master password.
    Locked,
}

pub(crate) struct Secrets {
    vault: Vault,
    offers: Sender<Offer>,
    /// Those that did not work. They are not used again: servers lock an account after a few wrong
    /// ones.
    wrong: Vec<(Entry, Secret)>,
    /// Typed, and right. They are known as long as the connection comes back by itself.
    held: Vec<(Entry, Secret)>,
    /// How often one from the vault was sent since the last success.
    sent: usize,
    /// In use now, but nobody knows whether it is right.
    open: Option<Used>,
    /// Was right. Is written down when the user is in.
    right: Vec<Used>,
    /// Nobody is asked twice about the same.
    offered: Vec<(Entry, Secret)>,
    /// The user does not want to unlock the vault now.
    stays_locked: bool,
}

struct Used {
    entry: Entry,
    secret: Secret,
    is_typed: bool,
}

fn is_in(list: &[(Entry, Secret)], entry: &Entry, secret: &Secret) -> bool {
    let is_it = |(one, other): &(Entry, Secret)| one == entry && other.text() == secret.text();
    list.iter().any(is_it)
}

impl Secrets {
    pub(crate) fn new(vault: Vault, offers: Sender<Offer>) -> Self {
        Self {
            vault,
            offers,
            wrong: Vec::new(),
            held: Vec::new(),
            sent: 0,
            open: None,
            right: Vec::new(),
            offered: Vec::new(),
            stays_locked: false,
        }
    }

    /// `goes_out`: the server will see it, and count wrong ones.
    pub(crate) async fn kept(&mut self, entry: &Entry, goes_out: bool) -> Kept {
        let held = self.held.iter().find(|(one, _)| one == entry);
        let secret = if let Some((_, secret)) = held {
            secret.clone()
        } else {
            let (vault, wanted) = (self.vault.clone(), entry.clone());
            let looking = aside(move || {
                Ok(match vault.get(&wanted) {
                    Ok(Some(secret)) => Kept::Yes(secret),
                    Err(VaultError::Locked) => Kept::Locked,
                    // Without the vault there is simply a question.
                    Ok(None) | Err(_) => Kept::No,
                })
            });
            match looking.await.unwrap_or(Kept::No) {
                Kept::Yes(secret) => secret,
                Kept::Locked if !self.stays_locked => return Kept::Locked,
                _ => return Kept::No,
            }
        };
        // Somebody may have changed it meanwhile. Then it gets its chance.
        if is_in(&self.wrong, entry, &secret) {
            return Kept::No;
        }
        if goes_out {
            if self.sent >= TRIES {
                self.held.retain(|(one, _)| one != entry);
                self.wrong.push((entry.clone(), secret));
                return Kept::No;
            }
            self.sent += 1;
        }
        self.uses(entry, &secret, false);
        Kept::Yes(secret)
    }

    pub(crate) fn stay_locked(&mut self) {
        self.stays_locked = true;
    }

    pub(crate) fn is_wrong(&self, entry: &Entry) -> bool {
        self.wrong.iter().any(|(one, _)| one == entry)
    }

    pub(crate) fn uses(&mut self, entry: &Entry, secret: &Secret, is_typed: bool) {
        self.open = Some(Used {
            entry: entry.clone(),
            secret: secret.clone(),
            is_typed,
        });
    }

    /// The attempt has failed for another reason, so it does not count.
    pub(crate) fn is_innocent(&mut self) {
        if self.open.as_ref().is_some_and(|used| !used.is_typed) {
            self.sent = self.sent.saturating_sub(1);
        }
    }

    pub(crate) fn was_right(&mut self) {
        self.right.extend(self.open.take());
    }

    pub(crate) fn was_wrong(&mut self) {
        if let Some(used) = self.open.take()
            && !used.is_typed
        {
            self.held.retain(|(one, _)| *one != used.entry);
            self.wrong.push((used.entry, used.secret));
        }
    }

    /// Forgets what a connection that failed has found out.
    pub(crate) fn begin(&mut self) {
        self.open = None;
        self.right.clear();
    }

    /// The user begins anew, and may think otherwise about the vault.
    pub(crate) fn begin_anew(&mut self) {
        self.stays_locked = false;
        self.held.clear();
    }

    /// The user is in. Secrets are only worth remembering now.
    pub(crate) async fn settle(&mut self) {
        self.was_right();
        self.sent = 0;
        let typed = std::mem::take(&mut self.right).into_iter();
        for used in typed.filter(|used| used.is_typed && !used.secret.text().is_empty()) {
            let Used { entry, secret, .. } = used;
            let is_newer = self.is_wrong(&entry);
            self.held.retain(|(one, _)| *one != entry);
            self.held.push((entry.clone(), secret.clone()));
            let (vault, wanted, kept) = (self.vault.clone(), entry.clone(), secret.clone());
            let done = aside(move || {
                let policy = vault.rules().map(|list| list.policy_for(&wanted));
                let done = match policy {
                    // The window can say why not, and try again.
                    Ok(Policy::Always) => return Ok(vault.put(&wanted, &kept).is_err()),
                    Ok(Policy::Never) if is_newer => drop_old(&vault, &wanted),
                    Ok(Policy::Never) => Ok(()),
                    Ok(Policy::Ask) => return Ok(true),
                    Err(error) => Err(error),
                };
                done.map(|()| false).map_err(std::io::Error::other)
            });
            match done.await {
                Ok(true) if !is_in(&self.offered, &entry, &secret) => {
                    self.offered.push((entry.clone(), secret.clone()));
                    let _ = self.offers.try_send(Offer {
                        entry,
                        is_newer,
                        secret,
                        vault: self.vault.clone(),
                    });
                }
                Ok(false) => self.wrong.retain(|(one, _)| *one != entry),
                _ => {}
            }
        }
    }
}
