//! Secrets that the user wants to be remembered. Windows keeps them for this user on this computer,
//! or the list itself does, encrypted. With a master password they are encrypted in both places.
//!
//! The master password guards the sight of them, not the way to the servers: Windows keeps the key that
//! it encrypts, too, so RMote signs in without a question. Only a list from another computer needs
//! the master password to be read.

use std::{
    collections::HashMap,
    env, fmt, io,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use data_encoding::BASE64;
use keyring_core::{Error, api::CredentialStoreApi as _};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    Address, Confirmed, Keeping, Passwords, Secret, confirm,
    lock::{Key, Master, is_sealed, new_key, seal, unseal},
    store::{Store, StoreError},
};

/// So many bytes a secret may have in the Credential Manager.
const MOST: usize = 2560;

/// Clones are the same vault, and one of them unlocks it for all.
#[derive(Clone)]
pub struct Vault(Arc<Inner>);

struct Inner {
    safe: Safe,
    list: List,
    /// Once it has been needed, with its number.
    key: Mutex<Option<(u64, Key)>>,
    /// What a user says who is not there. For tests.
    answer: Mutex<Confirmed>,
}

/// What Windows does for us.
enum Safe {
    /// The Credential Manager. Every name in it begins with this.
    Windows(String),
    /// Forgets everything with the program. For tests.
    Memory(Mutex<HashMap<String, Vec<u8>>>),
}

enum List {
    File(Store<Passwords>),
    Memory(Mutex<Passwords>),
}

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("The passwords are locked")]
    Locked,
    #[error("The encrypted file needs a master password")]
    NeedsMaster,
    #[error("It was changed outside RMote")]
    Damaged,
    #[error("The list of passwords cannot be used: {0}")]
    List(#[from] StoreError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// What a secret is for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Entry {
    Password {
        user: String,
        host: String,
        port: u16,
    },
    Passphrase {
        file: PathBuf,
    },
    /// By its number.
    Credential(u64),
    /// What `sudo` asks this user for.
    Root {
        user: String,
        host: String,
        port: u16,
    },
}

impl Entry {
    /// Without a name it is the one of Windows, as an older RMote kept it.
    pub fn password(address: &Address) -> Self {
        Self::password_of(&address.user_name(), address)
    }

    pub fn password_of(user: &str, address: &Address) -> Self {
        Self::Password {
            user: user.to_owned(),
            host: address.host.to_lowercase(),
            port: address.port,
        }
    }

    pub fn root_of(user: &str, address: &Address) -> Self {
        Self::Root {
            user: user.to_owned(),
            host: address.host.to_lowercase(),
            port: address.port,
        }
    }

    /// Whether it is a password for this server, whoever signs in.
    pub fn is_at(&self, address: &Address) -> bool {
        matches!(self, Self::Password { host, port, .. } | Self::Root { host, port, .. }
            if *port == address.port && *host == address.host.to_lowercase())
    }

    fn name(&self) -> String {
        match self {
            Self::Password { user, host, port } => format!("password/{user}@{host}:{port}"),
            Self::Passphrase { file } => format!("passphrase/{}", file.display()),
            Self::Credential(id) => format!("credential/{id}"),
            Self::Root { user, host, port } => format!("root/{user}@{host}:{port}"),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where Windows keeps the key of a list.
fn key_name(id: u64) -> String {
    format!("key/{id}")
}

fn into_secret(bytes: Zeroizing<Vec<u8>>) -> Result<Secret, VaultError> {
    // Something else, if another program has written it.
    let text = str::from_utf8(&bytes).map_err(|_| VaultError::Damaged)?;
    Ok(text.to_owned().into())
}

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Vault(…)")
    }
}

/// These may take a moment, so never call them from the thread of the window.
impl Vault {
    pub fn of_the_user() -> Self {
        let folder = env::var_os("APPDATA").map(PathBuf::from);
        let list = folder.map(|folder| folder.join("RMote").join("passwords.json"));
        Self::windows("RMote".to_owned(), list)
    }

    /// `prefix` begins every name in the Credential Manager.
    pub fn windows(prefix: String, list: Option<PathBuf>) -> Self {
        Self::new(Safe::Windows(prefix), list)
    }

    pub fn in_memory() -> Self {
        Self::new(Safe::Memory(Mutex::default()), None)
    }

    /// The secrets that Windows would keep end with it. For tests.
    pub fn with_list(list: PathBuf) -> Self {
        Self::new(Safe::Memory(Mutex::default()), Some(list))
    }

    fn new(safe: Safe, list: Option<PathBuf>) -> Self {
        let list = match list {
            Some(path) => List::File(Store::new(path)),
            None => List::Memory(Mutex::default()),
        };
        Self(Arc::new(Inner {
            safe,
            list,
            key: Mutex::default(),
            answer: Mutex::default(),
        }))
    }

    /// Whether it is the user who sits here. Waits for them.
    pub fn confirm(&self, message: &str) -> Confirmed {
        match self.0.safe {
            Safe::Windows(_) => confirm::by_windows(message),
            Safe::Memory(_) => *lock(&self.0.answer),
        }
    }

    /// For tests, where Windows is not asked.
    pub fn answer(&self, answer: Confirmed) {
        *lock(&self.0.answer) = answer;
    }

    /// The rules and the list, as they are now.
    pub fn rules(&self) -> Result<Passwords, VaultError> {
        match &self.0.list {
            List::File(store) => Ok(store.read()?),
            List::Memory(list) => Ok(lock(list).clone()),
        }
    }

    /// For the rules and the credentials.
    pub fn change(&self, act: impl FnOnce(&mut Passwords)) -> Result<Passwords, VaultError> {
        self.work(|list| {
            act(list);
            Ok(())
        })?;
        self.rules()
    }

    /// Other windows of RMote wait as long as this one changes something.
    fn work<R>(
        &self,
        act: impl FnOnce(&mut Passwords) -> Result<R, VaultError>,
    ) -> Result<R, VaultError> {
        match &self.0.list {
            List::File(store) => store.try_change(act),
            List::Memory(list) => {
                let mut list = lock(list);
                let mut changed = list.clone();
                let done = act(&mut changed)?;
                *list = changed;
                Ok(done)
            }
        }
    }

    /// `None` without a master password.
    fn key(&self, list: &Passwords) -> Result<Option<Key>, VaultError> {
        let Some(master) = &list.master else {
            return Ok(None);
        };
        let mut known = lock(&self.0.key);
        if let Some((id, key)) = &*known
            && *id == master.id
        {
            return Ok(Some(key.clone()));
        }
        let kept = self.0.safe.get(&key_name(master.id))?;
        let kept = kept.and_then(|bytes| <[u8; 32]>::try_from(bytes.as_slice()).ok());
        let key = Key::new(kept.ok_or(VaultError::Locked)?);
        *known = Some((master.id, key.clone()));
        Ok(Some(key))
    }

    fn bytes(
        &self,
        list: &Passwords,
        name: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        match list.keeping {
            Keeping::Windows => Ok(self.0.safe.get(name)?),
            Keeping::File => match list.sealed.get(name) {
                Some(text) => {
                    let bytes = BASE64.decode(text.as_bytes());
                    let bytes = bytes.ok().filter(|bytes| is_sealed(bytes));
                    Ok(Some(Zeroizing::new(bytes.ok_or(VaultError::Damaged)?)))
                }
                None => Ok(None),
            },
        }
    }

    /// Without the lock on it.
    fn open(&self, list: &Passwords, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        let Some(bytes) = self.bytes(list, name)? else {
            return Ok(None);
        };
        // Those from before the master password are read, too.
        if !is_sealed(&bytes) {
            return Ok(Some(bytes));
        }
        let Some(key) = self.key(list)? else {
            return Err(VaultError::Damaged);
        };
        let opened = unseal(&key, &bytes, name).ok_or(VaultError::Damaged)?;
        Ok(Some(opened))
    }

    pub fn get(&self, entry: &Entry) -> Result<Option<Secret>, VaultError> {
        let bytes = self.open(&self.rules()?, &entry.name())?;
        bytes.map(into_secret).transpose()
    }

    pub fn put(&self, entry: &Entry, secret: &Secret) -> Result<(), VaultError> {
        let name = entry.name();
        let mut is_new = false;
        let done = self.work(|list| {
            let bytes = secret.text().as_bytes();
            let bytes = match self.key(list)? {
                Some(key) => Zeroizing::new(seal(&key, bytes, &name)?),
                None => Zeroizing::new(bytes.to_vec()),
            };
            match list.keeping {
                Keeping::Windows => {
                    self.0.safe.put(&name, &bytes)?;
                    is_new = !list.entries.contains(entry);
                }
                Keeping::File => {
                    list.sealed.insert(name.clone(), BASE64.encode(&bytes));
                }
            }
            list.note(entry);
            Ok(())
        });
        if done.is_err() && is_new {
            // One that is not in the list could never be found again.
            let _ = self.0.safe.remove(&name);
        }
        done
    }

    /// The passwords of everybody who has been at this server.
    pub fn forget_server(&self, address: &Address) -> Result<(), VaultError> {
        self.work(|list| {
            for entry in list.entries.clone() {
                if entry.is_at(address) {
                    self.drop_one(list, &entry)?;
                }
            }
            Ok(())
        })
    }

    /// Also when there is none, and when it is locked.
    pub fn forget(&self, entry: &Entry) -> Result<(), VaultError> {
        self.work(|list| self.drop_one(list, entry))
    }

    fn drop_one(&self, list: &mut Passwords, entry: &Entry) -> Result<(), VaultError> {
        let name = entry.name();
        if list.keeping == Keeping::Windows {
            self.0.safe.remove(&name)?;
        }
        list.sealed.remove(&name);
        list.entries.retain(|one| one != entry);
        Ok(())
    }

    pub fn remove_credential(&self, id: u64) -> Result<(), VaultError> {
        self.work(|list| {
            self.drop_one(list, &Entry::Credential(id))?;
            list.remove_credential(id);
            Ok(())
        })
    }

    /// Once: finds what an RMote without a list has kept.
    pub fn adopt(&self, candidates: &[Entry]) -> Result<(), VaultError> {
        if self.rules()?.is_adopted {
            return Ok(());
        }
        self.work(|list| {
            for entry in candidates {
                if self.0.safe.get(&entry.name())?.is_some() {
                    list.note(entry);
                }
            }
            list.is_adopted = true;
            Ok(())
        })
    }

    // The master password.

    pub fn is_locked(&self) -> Result<bool, VaultError> {
        match self.key(&self.rules()?) {
            Err(VaultError::Locked) => Ok(true),
            other => other.map(|_| false),
        }
    }

    /// `false` when it is the wrong one. From now on this computer has the key.
    pub fn unlock(&self, password: &Secret) -> Result<bool, VaultError> {
        let list = self.rules()?;
        let Some(master) = &list.master else {
            return Ok(true);
        };
        let Some(key) = master.open(password)? else {
            return Ok(false);
        };
        // Without it the question comes again next time.
        let _ = self.0.safe.put(&key_name(master.id), key.as_slice());
        *lock(&self.0.key) = Some((master.id, key));
        // Something may have come between last time. They can be read anyway.
        let _ = self.seal_rest();
        Ok(true)
    }

    /// As if the list had come from another computer. For tests.
    pub fn lock(&self) {
        if let Ok(Passwords {
            master: Some(master),
            ..
        }) = self.rules()
        {
            self.drop_key(master.id);
        }
    }

    fn drop_key(&self, id: u64) {
        *lock(&self.0.key) = None;
        // One without a list opens nothing.
        let _ = self.0.safe.remove(&key_name(id));
    }

    /// Sets, changes, or takes away. Whoever calls it has asked for the old one.
    pub fn set_master(&self, password: Option<&Secret>) -> Result<(), VaultError> {
        let Some(password) = password else {
            let old = self.work(|list| {
                if list.keeping == Keeping::File {
                    return Err(VaultError::NeedsMaster);
                }
                for entry in &list.entries {
                    let name = entry.name();
                    if let Some(bytes) = self.open(list, &name)? {
                        self.0.safe.put(&name, &bytes)?;
                    }
                }
                self.key(list)?;
                Ok(list.master.take())
            })?;
            if let Some(master) = old {
                self.drop_key(master.id);
            }
            return Ok(());
        };
        let mut fresh = None;
        let done = self.work(|list| {
            let (id, key) = match (self.key(list)?, &list.master) {
                (Some(key), Some(master)) => (master.id, key),
                _ => {
                    let (id, key) = new_key()?;
                    self.0.safe.put(&key_name(id), key.as_slice())?;
                    fresh = Some(id);
                    (id, key)
                }
            };
            list.master = Some(Master::new(password, id, &key)?);
            Ok((id, key))
        });
        if let (Err(_), Some(id)) = (&done, fresh) {
            self.drop_key(id);
        }
        let (id, key) = done?;
        *lock(&self.0.key) = Some((id, key));
        self.seal_rest()
    }

    /// Encrypts what Windows still has as it was typed.
    fn seal_rest(&self) -> Result<(), VaultError> {
        self.work(|list| {
            let Some(key) = self.key(list)? else {
                return Ok(());
            };
            if list.keeping == Keeping::File {
                return Ok(());
            }
            for entry in &list.entries {
                let name = entry.name();
                if let Some(bytes) = self.0.safe.get(&name)?
                    && !is_sealed(&bytes)
                {
                    self.0.safe.put(&name, &seal(&key, &bytes, &name)?)?;
                }
            }
            Ok(())
        })
    }

    /// Everything goes to the other place, or nothing does.
    pub fn move_to(&self, keeping: Keeping) -> Result<(), VaultError> {
        let mut names = Vec::new();
        let moved = self.work(|list| {
            if list.keeping == keeping {
                return Ok(());
            }
            if keeping == Keeping::File && list.master.is_none() {
                return Err(VaultError::NeedsMaster);
            }
            let Some(key) = self.key(list)? else {
                return Err(VaultError::NeedsMaster);
            };
            let mut sealed = Vec::new();
            for entry in &list.entries {
                let name = entry.name();
                if let Some(bytes) = self.open(list, &name)? {
                    let bytes = seal(&key, &bytes, &name)?;
                    sealed.push((entry.clone(), name, bytes));
                }
            }
            list.sealed.clear();
            for (_, name, bytes) in &sealed {
                if keeping == Keeping::Windows {
                    names.push(name.clone());
                    self.0.safe.put(name, bytes)?;
                } else {
                    list.sealed.insert(name.clone(), BASE64.encode(bytes));
                }
            }
            if keeping == Keeping::File {
                names = sealed.iter().map(|(_, name, _)| name.clone()).collect();
            }
            list.entries = sealed.into_iter().map(|(entry, ..)| entry).collect();
            list.keeping = keeping;
            Ok(())
        });
        // The old place is given up only now, and a new one that is not used at once.
        if moved.is_ok() == (keeping == Keeping::File) {
            for name in names {
                let _ = self.0.safe.remove(&name);
            }
        }
        moved
    }

    /// Every secret and the master password. The names of the credentials stay.
    pub fn erase(&self) -> Result<(), VaultError> {
        let old = self.work(|list| {
            if list.keeping == Keeping::Windows {
                for entry in &list.entries {
                    self.0.safe.remove(&entry.name())?;
                }
            }
            list.entries.clear();
            list.sealed.clear();
            list.keeping = Keeping::Windows;
            Ok(list.master.take())
        })?;
        if let Some(master) = old {
            self.drop_key(master.id);
        }
        Ok(())
    }
}

/// The library asks for this: Windows may mix up calls about the same entry.
static ONE_BY_ONE: Mutex<()> = Mutex::new(());

impl Safe {
    fn get(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        let found = match self {
            Self::Memory(kept) => lock(kept).get(name).cloned(),
            Self::Windows(prefix) => in_windows(prefix, name, keyring_core::Entry::get_secret)?,
        };
        Ok(found.map(Zeroizing::new))
    }

    fn put(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > MOST {
            let said = format!("Windows keeps secrets of up to {MOST} bytes");
            return Err(io::Error::other(said));
        }
        match self {
            Self::Memory(kept) => {
                lock(kept).insert(name.to_owned(), bytes.to_vec());
            }
            Self::Windows(prefix) => {
                in_windows(prefix, name, |one| one.set_secret(bytes))?;
            }
        }
        Ok(())
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        match self {
            Self::Memory(kept) => {
                lock(kept).remove(name);
            }
            Self::Windows(prefix) => {
                in_windows(prefix, name, keyring_core::Entry::delete_credential)?;
            }
        }
        Ok(())
    }
}

/// `None` when there is no such entry.
fn in_windows<T>(
    prefix: &str,
    name: &str,
    act: impl FnOnce(&keyring_core::Entry) -> keyring_core::Result<T>,
) -> io::Result<Option<T>> {
    let _one = lock(&ONE_BY_ONE);
    let target = format!("{prefix}/{name}");
    // Shown in the Credential Manager, and nothing else.
    let user = name
        .strip_prefix("password/")
        .and_then(|rest| rest.rsplit_once('@'))
        .map_or_else(|| name.split('/').next().unwrap_or(name), |(user, _)| user);
    // Otherwise a domain would copy it to other computers.
    let how = HashMap::from([("target", target.as_str()), ("persistence", "Local")]);
    let done = windows_native_keyring_store::Store::new()
        .and_then(|store| store.build(prefix, user, Some(&how)))
        .and_then(|one| act(&one));
    match done {
        Ok(done) => Ok(Some(done)),
        Err(Error::NoEntry) => Ok(None),
        // The words of the library could show a part of the secret.
        Err(_) => Err(io::Error::other("Windows does not give access to it")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use std::fs;

    use super::*;
    use crate::{Credential, With};

    /// Leaves nothing behind in the Credential Manager, also when the test fails.
    struct Tidy(Vault, [Entry; 2]);

    impl Drop for Tidy {
        fn drop(&mut self) {
            for entry in &self.1 {
                let _ = self.0.forget(entry);
            }
        }
    }

    fn secret(text: &str) -> Secret {
        text.to_owned().into()
    }

    fn password(address: &str) -> Entry {
        Entry::password(&address.parse().unwrap())
    }

    fn says(vault: &Vault, entry: &Entry) -> Option<String> {
        let secret = vault.get(entry).unwrap()?;
        Some(secret.text().to_owned())
    }

    fn all(vault: &Vault) -> Vec<Entry> {
        vault.rules().unwrap().entries().to_vec()
    }

    /// With a real list, and secrets that end with the test.
    fn with_list() -> (tempfile::TempDir, PathBuf, Vault) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("passwords.json");
        (folder, path.clone(), Vault::with_list(path))
    }

    /// What Windows would have.
    fn in_safe(vault: &Vault, entry: &Entry) -> Option<Vec<u8>> {
        vault
            .0
            .safe
            .get(&entry.name())
            .unwrap()
            .map(|it| it.to_vec())
    }

    fn keeps_and_forgets(vault: Vault) -> Tidy {
        let passphrase = Entry::Passphrase {
            file: r"C:\keys\id".into(),
        };
        let tidy = Tidy(vault, [password("me@WEB:2222"), passphrase]);
        let Tidy(vault, [password_of_web, passphrase]) = &tidy;
        assert_eq!(says(vault, password_of_web), None);
        vault.forget(password_of_web).unwrap();
        vault.put(password_of_web, &secret("пароль")).unwrap();
        vault.put(passphrase, &secret("фраза")).unwrap();
        assert_eq!(says(vault, password_of_web).as_deref(), Some("пароль"));
        vault.put(password_of_web, &secret("new")).unwrap();
        assert_eq!(all(vault), tidy.1);
        assert_eq!(
            says(vault, &password("me@web:2222")).as_deref(),
            Some("new")
        );
        assert_eq!(says(vault, &password("me@web")), None);
        vault.forget(password_of_web).unwrap();
        assert_eq!(says(vault, password_of_web), None);
        assert_eq!(all(vault), tidy.1[1..]);
        assert_eq!(says(vault, passphrase).as_deref(), Some("фраза"));
        tidy
    }

    #[test]
    fn the_one_in_memory_keeps_and_forgets() {
        keeps_and_forgets(Vault::in_memory());
    }

    #[test]
    fn the_one_of_windows_keeps_and_forgets() {
        let folder = tempfile::tempdir().unwrap();
        let prefix = format!("RMote-test-{}", std::process::id());
        let list = folder.path().join("passwords.json");
        let tidy = keeps_and_forgets(Vault::windows(prefix, Some(list)));
        let error = tidy.0.put(&tidy.1[0], &secret(&"x".repeat(2561)));
        let error = error.unwrap_err().to_string();
        assert_eq!(error, "Windows keeps secrets of up to 2560 bytes");
        assert_eq!(all(&tidy.0), tidy.1[1..]);
    }

    #[test]
    fn the_list_shows_no_secret() {
        let (_folder, path, vault) = with_list();
        vault.put(&password("me@web"), &secret("hunter2")).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("web") && !text.contains("hunter2"), "{text}");
        vault.set_master(Some(&secret("s3same"))).unwrap();
        vault.move_to(Keeping::File).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("hunter2") && !text.contains("s3same"),
            "{text}"
        );
    }

    #[test]
    fn two_windows_know_what_the_other_keeps() {
        let (_folder, path, vault) = with_list();
        std::thread::scope(|scope| {
            for window in 0..3 {
                let vault = Vault::with_list(path.clone());
                scope.spawn(move || {
                    for port in 1..8 {
                        let entry = password(&format!("me@web-{window}:{port}"));
                        vault.put(&entry, &secret("x")).unwrap();
                    }
                });
            }
        });
        assert_eq!(all(&vault).len(), 21);
    }

    #[test]
    fn a_list_that_cannot_be_used_stays_as_it_is() {
        let (_folder, path, vault) = with_list();
        for text in ["{\"version\": 9}", "damaged"] {
            fs::write(&path, text).unwrap();
            let entry = password("me@web");
            assert!(vault.put(&entry, &secret("x")).is_err());
            assert!(vault.get(&entry).is_err());
            assert!(vault.set_master(Some(&secret("master"))).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            assert_eq!(in_safe(&vault, &entry), None);
        }
    }

    #[test]
    fn older_entries_are_found_once() {
        let (_folder, _, vault) = with_list();
        let (one, none) = (password("me@web"), password("me@mail"));
        vault.0.safe.put(&one.name(), b"old").unwrap();
        vault.adopt(&[one.clone(), none.clone()]).unwrap();
        assert_eq!(all(&vault), std::slice::from_ref(&one));
        assert_eq!(says(&vault, &one).as_deref(), Some("old"));
        // What comes there later is not from an older RMote.
        vault.0.safe.put(&none.name(), b"other").unwrap();
        vault.adopt(&[one.clone(), none]).unwrap();
        assert_eq!(all(&vault), [one]);
    }

    // The master password.

    #[test]
    fn signing_in_never_needs_the_master_password() {
        let safe = || Safe::Memory(Mutex::default());
        let (_folder, path, vault) = with_list();
        let web = password("me@web");
        vault.put(&web, &secret("one")).unwrap();
        vault.set_master(Some(&secret("master"))).unwrap();
        for keeping in [Keeping::Windows, Keeping::File] {
            vault.move_to(keeping).unwrap();
            // As after a new start: only what Windows and the file keep is left.
            let Safe::Memory(kept) = &vault.0.safe else {
                panic!("not in memory")
            };
            let again = Vault::new(safe(), Some(path.clone()));
            if let Safe::Memory(new) = &again.0.safe {
                *lock(new) = lock(kept).clone();
            }
            assert!(!again.is_locked().unwrap());
            assert_eq!(says(&again, &web).as_deref(), Some("one"));
            again.put(&web, &secret("one")).unwrap();
            assert!(!again.unlock(&secret("wrong")).unwrap());
        }
        vault.erase().unwrap();
        if let Safe::Memory(kept) = &vault.0.safe {
            assert!(lock(kept).is_empty(), "something is left in Windows");
        }
    }

    #[test]
    fn a_master_password_locks_everything() {
        let (_folder, path, vault) = with_list();
        let web = password("me@web");
        vault.put(&web, &secret("hunter2")).unwrap();
        assert!(!vault.is_locked().unwrap());
        vault.set_master(Some(&secret("master"))).unwrap();
        let kept = in_safe(&vault, &web).unwrap();
        assert!(!kept.windows(7).any(|part| part == b"hunter2"));
        assert_eq!(says(&vault, &web).as_deref(), Some("hunter2"));
        vault.lock();
        assert!(vault.is_locked().unwrap());
        assert!(matches!(vault.get(&web), Err(VaultError::Locked)));
        let put = vault.put(&password("me@mail"), &secret("x"));
        assert!(matches!(put, Err(VaultError::Locked)));
        assert!(!vault.unlock(&secret("Master")).unwrap());
        assert!(matches!(vault.get(&web), Err(VaultError::Locked)));
        assert!(vault.unlock(&secret("master")).unwrap());
        assert_eq!(says(&vault, &web).as_deref(), Some("hunter2"));
        // Another window has to ask on its own.
        assert!(Vault::with_list(path).is_locked().unwrap());
    }

    #[test]
    fn an_entry_cannot_take_the_place_of_another() {
        let (_folder, _, vault) = with_list();
        let (web, mail) = (password("me@web"), password("me@mail"));
        vault.set_master(Some(&secret("master"))).unwrap();
        vault.put(&web, &secret("one")).unwrap();
        vault.put(&mail, &secret("two")).unwrap();
        let other = in_safe(&vault, &mail).unwrap();
        vault.0.safe.put(&web.name(), &other).unwrap();
        assert!(matches!(vault.get(&web), Err(VaultError::Damaged)));
    }

    #[test]
    fn what_was_not_locked_yet_is_read_and_locked_next_time() {
        let (_folder, _, vault) = with_list();
        let web = password("me@web");
        vault.put(&web, &secret("one")).unwrap();
        vault.set_master(Some(&secret("master"))).unwrap();
        // As if the power had gone in the middle.
        vault.0.safe.put(&web.name(), b"one").unwrap();
        assert_eq!(says(&vault, &web).as_deref(), Some("one"));
        vault.lock();
        assert!(vault.unlock(&secret("master")).unwrap());
        assert_ne!(in_safe(&vault, &web).unwrap(), b"one");
        assert_eq!(says(&vault, &web).as_deref(), Some("one"));
    }

    /// Nobody may replace the list as long as this lives.
    fn hold(path: &std::path::Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt as _;
        let mut options = fs::File::options();
        options.read(true).share_mode(1).open(path).unwrap()
    }

    #[test]
    fn a_failed_change_leaves_the_old_master_password() {
        let (_folder, path, vault) = with_list();
        let web = password("me@web");
        vault.set_master(Some(&secret("old"))).unwrap();
        vault.put(&web, &secret("one")).unwrap();
        let held = hold(&path);
        assert!(vault.set_master(Some(&secret("new"))).is_err());
        drop(held);
        vault.lock();
        assert!(!vault.unlock(&secret("new")).unwrap());
        assert!(vault.unlock(&secret("old")).unwrap());
        vault.set_master(Some(&secret("new"))).unwrap();
        vault.lock();
        assert!(!vault.unlock(&secret("old")).unwrap());
        assert!(vault.unlock(&secret("new")).unwrap());
        assert_eq!(says(&vault, &web).as_deref(), Some("one"));
    }

    #[test]
    fn a_secret_that_the_list_cannot_note_is_not_kept() {
        let (_folder, path, vault) = with_list();
        vault.put(&password("me@web"), &secret("one")).unwrap();
        let held = hold(&path);
        let mail = password("me@mail");
        assert!(vault.put(&mail, &secret("two")).is_err());
        drop(held);
        assert_eq!(in_safe(&vault, &mail), None);
    }

    #[test]
    fn a_key_that_another_window_has_replaced_is_none() {
        let (_folder, path, vault) = with_list();
        let web = password("me@web");
        vault.set_master(Some(&secret("one"))).unwrap();
        let other = Vault::with_list(path);
        assert!(other.unlock(&secret("one")).unwrap());
        other.set_master(None).unwrap();
        other.set_master(Some(&secret("two"))).unwrap();
        assert!(vault.is_locked().unwrap());
        assert!(matches!(
            vault.put(&web, &secret("x")),
            Err(VaultError::Locked)
        ));
        assert!(vault.unlock(&secret("two")).unwrap());
        vault.put(&web, &secret("x")).unwrap();
    }

    #[test]
    fn the_master_password_can_go_again() {
        let (_folder, _, vault) = with_list();
        let web = password("me@web");
        vault.put(&web, &secret("one")).unwrap();
        vault.set_master(Some(&secret("master"))).unwrap();
        vault.lock();
        assert!(matches!(vault.set_master(None), Err(VaultError::Locked)));
        vault.unlock(&secret("master")).unwrap();
        vault.set_master(None).unwrap();
        vault.lock();
        assert_eq!(in_safe(&vault, &web).unwrap(), b"one");
        assert_eq!(says(&vault, &web).as_deref(), Some("one"));
    }

    // Two places.

    #[test]
    fn everything_moves_into_the_file_and_back() {
        let (_folder, path, vault) = with_list();
        let entries = [password("me@web"), password("me@mail")];
        for entry in &entries {
            vault.put(entry, &secret(&entry.name())).unwrap();
        }
        assert!(matches!(
            vault.move_to(Keeping::File),
            Err(VaultError::NeedsMaster)
        ));
        vault.set_master(Some(&secret("master"))).unwrap();
        vault.move_to(Keeping::File).unwrap();
        assert!(matches!(
            vault.set_master(None),
            Err(VaultError::NeedsMaster)
        ));
        for entry in &entries {
            assert_eq!(in_safe(&vault, entry), None);
            assert_eq!(says(&vault, entry), Some(entry.name()));
        }
        // The file is enough on another computer.
        let elsewhere = Vault::with_list(path);
        assert!(elsewhere.unlock(&secret("master")).unwrap());
        assert_eq!(says(&elsewhere, &entries[0]), Some(entries[0].name()));
        vault.forget(&entries[1]).unwrap();
        vault.move_to(Keeping::Windows).unwrap();
        assert!(in_safe(&vault, &entries[0]).is_some());
        assert_eq!(says(&vault, &entries[0]), Some(entries[0].name()));
        assert_eq!(says(&vault, &entries[1]), None);
        assert_eq!(all(&vault), entries[..1]);
    }

    #[test]
    fn a_failed_move_changes_nothing() {
        let (_folder, path, vault) = with_list();
        let (web, key) = (password("me@web"), password("me@key"));
        vault.set_master(Some(&secret("master"))).unwrap();
        vault.put(&web, &secret("one")).unwrap();
        let held = hold(&path);
        assert!(vault.move_to(Keeping::File).is_err());
        drop(held);
        assert_eq!(says(&vault, &web).as_deref(), Some("one"));
        vault.move_to(Keeping::File).unwrap();
        // Windows would not take this one.
        let long = "x".repeat(3000);
        vault.put(&key, &secret(&long)).unwrap();
        assert!(vault.move_to(Keeping::Windows).is_err());
        assert_eq!(in_safe(&vault, &web), None);
        assert_eq!(says(&vault, &web).as_deref(), Some("one"));
        assert_eq!(says(&vault, &key), Some(long));
    }

    #[test]
    fn everything_can_be_erased_without_the_master_password() {
        for keeping in [Keeping::Windows, Keeping::File] {
            let (_folder, _, vault) = with_list();
            let web = password("me@web");
            vault.set_master(Some(&secret("forgotten"))).unwrap();
            vault.move_to(keeping).unwrap();
            vault.put(&web, &secret("one")).unwrap();
            vault.lock();
            vault.erase().unwrap();
            assert!(!vault.is_locked().unwrap());
            assert_eq!(in_safe(&vault, &web), None);
            assert_eq!(all(&vault), []);
            vault.put(&web, &secret("two")).unwrap();
            assert_eq!(says(&vault, &web).as_deref(), Some("two"));
        }
    }

    #[test]
    fn a_credential_goes_with_its_secret() {
        let (_folder, path, vault) = with_list();
        let one = Credential::new("Work".to_owned(), "root".to_owned(), With::Password);
        let entry = Entry::Credential(one.id);
        vault
            .change(|rules| rules.put_credential(one.clone()))
            .unwrap();
        vault.put(&entry, &secret("one")).unwrap();
        let elsewhere = Vault::with_list(path);
        assert_eq!(
            elsewhere.rules().unwrap().credentials(),
            std::slice::from_ref(&one)
        );
        vault.remove_credential(one.id).unwrap();
        assert_eq!(vault.rules().unwrap().credentials(), []);
        assert_eq!(says(&vault, &entry), None);
    }
}
