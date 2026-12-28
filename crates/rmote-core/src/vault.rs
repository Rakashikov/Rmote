//! Secrets that the user wants to be remembered. They are kept by Windows, for this user on this
//! computer.

use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use keyring_core::{Error, api::CredentialStoreApi as _};
use zeroize::Zeroizing;

use crate::{Address, Secret};

#[derive(Clone, Debug)]
pub enum Vault {
    /// The Credential Manager. Every name in it begins with `prefix`.
    Windows { prefix: String },
    /// Forgets everything with the program. For tests.
    Memory(Arc<Mutex<HashMap<String, Secret>>>),
}

/// What a secret is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Password {
        user: String,
        host: String,
        port: u16,
    },
    Passphrase {
        file: PathBuf,
    },
}

impl Entry {
    pub fn password(address: &Address) -> Self {
        Self::Password {
            user: address.user_name(),
            host: address.host.to_lowercase(),
            port: address.port,
        }
    }

    fn name(&self) -> String {
        match self {
            Self::Password { user, host, port } => format!("password/{user}@{host}:{port}"),
            Self::Passphrase { file } => format!("passphrase/{}", file.display()),
        }
    }
}

/// The library asks for this: Windows may mix up calls about the same entry.
static ONE_BY_ONE: Mutex<()> = Mutex::new(());

impl Vault {
    pub fn of_the_user() -> Self {
        Self::Windows {
            prefix: "RMote".to_owned(),
        }
    }

    pub fn in_memory() -> Self {
        Self::Memory(Arc::default())
    }

    /// These may take a moment, so never call them from the thread of the window.
    pub fn get(&self, entry: &Entry) -> io::Result<Option<Secret>> {
        match self {
            Self::Memory(kept) => {
                let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(kept.get(&entry.name()).cloned())
            }
            Self::Windows { prefix } => {
                let found = in_windows(prefix, entry, keyring_core::Entry::get_secret)?;
                let Some(bytes) = found.map(Zeroizing::new) else {
                    return Ok(None);
                };
                // Something else, if another program has written it.
                let text = str::from_utf8(&bytes).map_err(io::Error::other)?;
                Ok(Some(text.to_owned().into()))
            }
        }
    }

    pub fn put(&self, entry: &Entry, secret: &Secret) -> io::Result<()> {
        match self {
            Self::Memory(kept) => {
                let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                kept.insert(entry.name(), secret.clone());
            }
            Self::Windows { prefix } => {
                in_windows(prefix, entry, |one| {
                    one.set_secret(secret.text().as_bytes())
                })?;
            }
        }
        Ok(())
    }

    /// Also when there is none.
    pub fn forget(&self, entry: &Entry) -> io::Result<()> {
        match self {
            Self::Memory(kept) => {
                let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                kept.remove(&entry.name());
            }
            Self::Windows { prefix } => {
                in_windows(prefix, entry, keyring_core::Entry::delete_credential)?;
            }
        }
        Ok(())
    }
}

/// `None` when there is no such entry.
fn in_windows<T>(
    prefix: &str,
    entry: &Entry,
    act: impl FnOnce(&keyring_core::Entry) -> keyring_core::Result<T>,
) -> io::Result<Option<T>> {
    let _one = ONE_BY_ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let target = format!("{prefix}/{}", entry.name());
    let user = match entry {
        Entry::Password { user, .. } => user,
        Entry::Passphrase { .. } => "passphrase",
    };
    // Otherwise a domain would copy it to other computers.
    let how = HashMap::from([("target", target.as_str()), ("persistence", "Local")]);
    let done = windows_native_keyring_store::Store::new()
        .and_then(|store| store.build(prefix, user, Some(&how)))
        .and_then(|one| act(&one));
    match done {
        Ok(done) => Ok(Some(done)),
        Err(Error::NoEntry) => Ok(None),
        // The words of the library could show a part of the secret.
        Err(Error::TooLong(_, most)) => Err(io::Error::other(format!(
            "Windows keeps secrets of up to {most} bytes"
        ))),
        Err(_) => Err(io::Error::other("Windows does not give access to it")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    /// Leaves nothing behind in the Credential Manager, also when the test fails.
    struct Tidy(Vault, [Entry; 2]);

    impl Drop for Tidy {
        fn drop(&mut self) {
            for entry in &self.1 {
                let _ = self.0.forget(entry);
            }
        }
    }

    fn says(vault: &Vault, entry: &Entry) -> Option<String> {
        let secret = vault.get(entry).unwrap()?;
        Some(secret.text().to_owned())
    }

    fn keeps_and_forgets(vault: Vault) -> Tidy {
        let password = Entry::password(&"me@WEB:2222".parse().unwrap());
        let passphrase = Entry::Passphrase {
            file: r"C:\keys\id".into(),
        };
        let tidy = Tidy(vault, [password, passphrase]);
        let Tidy(vault, [password, passphrase]) = &tidy;
        assert_eq!(says(vault, password), None);
        vault.forget(password).unwrap();
        vault.put(password, &"пароль".to_owned().into()).unwrap();
        vault.put(passphrase, &"фраза".to_owned().into()).unwrap();
        assert_eq!(says(vault, password).as_deref(), Some("пароль"));
        vault.put(password, &"new".to_owned().into()).unwrap();
        let same = Entry::password(&"me@web:2222".parse().unwrap());
        assert_eq!(says(vault, &same).as_deref(), Some("new"));
        let other = Entry::password(&"me@web".parse().unwrap());
        assert_eq!(says(vault, &other), None);
        vault.forget(password).unwrap();
        assert_eq!(says(vault, password), None);
        assert_eq!(says(vault, passphrase).as_deref(), Some("фраза"));
        tidy
    }

    #[test]
    fn the_one_in_memory_keeps_and_forgets() {
        keeps_and_forgets(Vault::in_memory());
    }

    #[test]
    fn the_one_of_windows_keeps_and_forgets() {
        let prefix = format!("RMote-test-{}", std::process::id());
        let tidy = keeps_and_forgets(Vault::Windows { prefix });
        let long = "x".repeat(2561).into();
        let error = tidy.0.put(&tidy.1[0], &long).unwrap_err().to_string();
        assert_eq!(error, "Windows keeps secrets of up to 2560 bytes");
    }
}
