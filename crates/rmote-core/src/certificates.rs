//! Certificates of servers that Windows does not trust, but the user does.

use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, Stored};

/// A certificate as people can compare it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    /// Whom it belongs to.
    pub to: String,
    pub by: String,
    /// Nobody else vouches for it.
    pub is_own: bool,
    /// Seconds since 1970.
    pub until: Option<i64>,
    /// `AB:CD:…`, of SHA-256.
    pub fingerprint: String,
    /// What is wrong with it.
    pub why: String,
}

/// What was agreed with one server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Agreed {
    /// The one that the user has allowed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) fingerprint: Option<String>,
    /// It has encrypted before, so it should be able to do it again.
    pub(crate) encrypts: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct List {
    servers: BTreeMap<String, Agreed>,
}

impl Stored for List {
    const VERSION: u32 = 1;
}

#[derive(Clone)]
pub struct Certificates {
    store: Store<List>,
}

impl std::fmt::Debug for Certificates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Certificates")
    }
}

fn name(host: &str, port: u16) -> String {
    format!("{}:{port}", host.to_lowercase())
}

impl Certificates {
    pub fn new(path: PathBuf) -> Self {
        Self {
            store: Store::new(path),
        }
    }

    pub(crate) fn of(&self, host: &str, port: u16) -> Result<Agreed, StoreError> {
        let mut list = self.store.read()?;
        Ok(list.servers.remove(&name(host, port)).unwrap_or_default())
    }

    pub(crate) fn trust(
        &self,
        host: &str,
        port: u16,
        fingerprint: String,
    ) -> Result<(), StoreError> {
        self.store.change(|list| {
            let agreed = list.servers.entry(name(host, port)).or_default();
            agreed.fingerprint = Some(fingerprint);
        })?;
        Ok(())
    }

    pub(crate) fn encrypts(&self, host: &str, port: u16) -> Result<(), StoreError> {
        self.store.change(|list| {
            list.servers.entry(name(host, port)).or_default().encrypts = true;
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_server_has_its_own() {
        let folder = tempfile::tempdir().unwrap();
        let certificates = Certificates::new(folder.path().join("certificates.json"));
        assert_eq!(certificates.of("web", 21).unwrap(), Agreed::default());
        certificates.trust("Web", 21, "AB".to_owned()).unwrap();
        certificates.encrypts("web", 21).unwrap();
        certificates.trust("web", 990, "CD".to_owned()).unwrap();
        let agreed = certificates.of("web", 21).unwrap();
        assert_eq!(agreed.fingerprint.as_deref(), Some("AB"));
        assert!(agreed.encrypts);
        let other = certificates.of("web", 990).unwrap();
        assert_eq!(other.fingerprint.as_deref(), Some("CD"));
        assert!(!other.encrypts);
    }
}
