//! What is remembered, and by which rules. Nothing in here can be read as a secret.

use std::{
    collections::BTreeMap,
    hash::{BuildHasher as _, RandomState},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};

use crate::{Address, Entry, lock::Master, store::Stored};

/// Whether a password that worked is remembered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    Always,
    Never,
    #[default]
    Ask,
}

/// Where the secrets are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keeping {
    /// In the Credential Manager.
    #[default]
    Windows,
    /// Encrypted, in the file of the list itself.
    File,
}

/// When the master password is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskMaster {
    AtStart,
    #[default]
    WhenNeeded,
    /// Once more when nobody has touched RMote for so many minutes.
    AfterIdle(u32),
}

/// A name with a password or a key, for as many servers as one likes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential {
    pub id: u64,
    pub name: String,
    pub user: String,
    pub with: With,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum With {
    Password,
    Key(PathBuf),
}

impl Credential {
    pub fn new(name: String, user: String, with: With) -> Self {
        Self {
            id: RandomState::new().hash_one(0) >> 12,
            name,
            user,
            with,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Passwords {
    pub policy: Policy,
    pub saves_passphrases: bool,
    pub ask_master: AskMaster,
    /// Those that the user never wants to save.
    pub never: Vec<Entry>,
    credentials: Vec<Credential>,
    pub(crate) keeping: Keeping,
    pub(crate) entries: Vec<Entry>,
    pub(crate) master: Option<Master>,
    /// The secrets by their names, encrypted, when they are kept here.
    pub(crate) sealed: BTreeMap<String, String>,
    /// What an RMote without this list has kept is in it now.
    pub(crate) is_adopted: bool,
}

impl Stored for Passwords {
    const VERSION: u32 = 1;
}

impl Passwords {
    /// Everything that has a secret.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// In the order of their names.
    pub fn credentials(&self) -> &[Credential] {
        &self.credentials
    }

    pub fn credential(&self, id: u64) -> Option<&Credential> {
        self.credentials.iter().find(|one| one.id == id)
    }

    pub fn keeping(&self) -> Keeping {
        self.keeping
    }

    pub fn is_mastered(&self) -> bool {
        self.master.is_some()
    }

    /// Adds it, or replaces the one with the same number.
    pub fn put_credential(&mut self, credential: Credential) {
        self.remove_credential(credential.id);
        self.credentials.push(credential);
        self.credentials
            .sort_by_cached_key(|one| one.name.to_lowercase());
    }

    pub(crate) fn remove_credential(&mut self, id: u64) {
        self.credentials.retain(|one| one.id != id);
    }

    /// Who has a password for this server. The newest first.
    pub fn names_at(&self, address: &Address) -> Vec<String> {
        let entries = self.entries.iter().rev();
        let names = entries.filter(|entry| entry.is_at(address));
        let names = names.filter_map(|entry| match entry {
            Entry::Password { user, .. } => Some(user.clone()),
            _ => None,
        });
        names.collect()
    }

    /// Whether what has just worked may be kept, before anybody is asked.
    pub(crate) fn policy_for(&self, entry: &Entry) -> Policy {
        let is_same_server = |never: &Entry| match (never, entry) {
            (
                Entry::Password { host, port, .. },
                Entry::Password {
                    host: other,
                    port: other_port,
                    ..
                },
            ) => (host, port) == (other, other_port),
            _ => never == entry,
        };
        match entry {
            Entry::Passphrase { .. } if !self.saves_passphrases => Policy::Never,
            _ if self.policy == Policy::Ask && self.never.iter().any(is_same_server) => {
                Policy::Never
            }
            _ => self.policy,
        }
    }

    pub(crate) fn note(&mut self, entry: &Entry) {
        if !self.entries.contains(entry) {
            self.entries.push(entry.clone());
        }
    }
}
