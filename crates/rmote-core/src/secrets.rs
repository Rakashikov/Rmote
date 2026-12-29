//! Which secret to use without a question, and which to remember afterwards.

use crate::{Entry, Secret, Vault, session::aside};

/// A server that hangs up instead of an answer gets a remembered secret once more, because the
/// network may have been the reason. After that it may be wrong, and somebody has to look at it.
const TRIES: usize = 2;

pub(crate) struct Secrets {
    vault: Vault,
    /// Typed before the connection began.
    first: Option<(Secret, bool)>,
    /// The entries whose secret did not work. They are not used again: servers lock an account
    /// after a few wrong ones.
    wrong: Vec<Entry>,
    /// How often one from the vault was sent since the last success.
    sent: usize,
    /// In use now, but nobody knows whether it is right.
    open: Option<Used>,
    /// Was right. Is written down when the user is in.
    right: Vec<Used>,
}

struct Used {
    entry: Entry,
    secret: Secret,
    /// `None` when it comes from the vault.
    remember: Option<bool>,
}

impl Secrets {
    pub(crate) fn new(vault: Vault, first: Option<(Secret, bool)>) -> Self {
        Self {
            vault,
            first,
            wrong: Vec::new(),
            sent: 0,
            open: None,
            right: Vec::new(),
        }
    }

    /// Typed before, for the first question about a password.
    pub(crate) fn typed(&mut self, entry: &Entry) -> Option<(Secret, bool)> {
        match entry {
            Entry::Password { .. } => self.first.take(),
            Entry::Passphrase { .. } | Entry::Credential(_) => None,
        }
    }

    pub(crate) async fn kept(&mut self, entry: &Entry) -> Option<Secret> {
        if self.wrong.contains(entry) {
            return None;
        }
        let (vault, wanted) = (self.vault.clone(), entry.clone());
        // Without the vault there is simply a question.
        let secret = aside(move || Ok(vault.get(&wanted).ok().flatten())).await;
        let secret = secret.ok().flatten()?;
        if matches!(entry, Entry::Password { .. }) {
            if self.sent >= TRIES {
                self.wrong.push(entry.clone());
                return None;
            }
            self.sent += 1;
        }
        self.uses(entry, &secret, None);
        Some(secret)
    }

    pub(crate) fn is_wrong(&self, entry: &Entry) -> bool {
        self.wrong.contains(entry)
    }

    pub(crate) fn uses(&mut self, entry: &Entry, secret: &Secret, remember: Option<bool>) {
        self.open = Some(Used {
            entry: entry.clone(),
            secret: secret.clone(),
            remember,
        });
    }

    pub(crate) fn was_right(&mut self) {
        self.right.extend(self.open.take());
    }

    pub(crate) fn was_wrong(&mut self) {
        if let Some(used) = self.open.take()
            && used.remember.is_none()
        {
            self.wrong.push(used.entry);
        }
    }

    /// Forgets what a connection that failed has found out.
    pub(crate) fn begin(&mut self) {
        self.open = None;
        self.right.clear();
    }

    /// The user is in. Secrets are only worth remembering now.
    pub(crate) async fn settle(&mut self) {
        self.was_right();
        self.sent = 0;
        for used in std::mem::take(&mut self.right) {
            let Used {
                entry,
                secret,
                remember,
            } = used;
            let Some(remember) = remember else {
                continue;
            };
            let vault = self.vault.clone();
            let wanted = entry.clone();
            let done = aside(move || {
                let done = if remember {
                    vault.put(&wanted, &secret)
                } else {
                    // An old one would only be wrong next time.
                    vault.forget(&wanted)
                };
                done.map_err(std::io::Error::other)
            });
            if done.await.is_ok() {
                self.wrong.retain(|one| *one != entry);
            }
        }
    }
}
