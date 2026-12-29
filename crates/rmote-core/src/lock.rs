//! What the master password locks. A random key encrypts the secrets, and the master password
//! encrypts only that key, so another master password does not touch the secrets.

use std::io;

use aes_gcm::{
    Aes256Gcm,
    aead::{Aead as _, KeyInit as _, Payload},
};
use argon2::{Algorithm, Argon2, Params, Version};
use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::Secret;

/// Begins everything encrypted. No text begins with it.
const MARK: &[u8] = b"\0RM1";
const NONCE: usize = 12;
const SALT: usize = 16;
/// 64 MiB. A guess takes about a tenth of a second.
const MEMORY: u32 = 64 * 1024;
const PASSES: u32 = 3;
/// A file from somewhere must not take all the memory.
const MOST_MEMORY: u32 = 1024 * 1024;
const MOST_PASSES: u32 = 50;
const ABOUT_KEY: &str = "key";

pub(crate) type Key = Zeroizing<[u8; 32]>;

/// What it takes to check a master password, and to get the key with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Master {
    /// Of the key. Another window may have another key by now.
    pub(crate) id: u64,
    memory: u32,
    passes: u32,
    salt: String,
    key: String,
}

fn damaged() -> io::Error {
    io::Error::other("The master password in the file is damaged")
}

fn random<const SIZE: usize>() -> io::Result<[u8; SIZE]> {
    let mut bytes = [0; SIZE];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes)
}

pub(crate) fn new_key() -> io::Result<(u64, Key)> {
    // Every program that reads JSON can hold a number of this size.
    let id = u64::from_le_bytes(random()?) >> 12;
    Ok((id, Zeroizing::new(random()?)))
}

impl Master {
    pub(crate) fn new(password: &Secret, id: u64, key: &Key) -> io::Result<Self> {
        let salt = random::<SALT>()?;
        let own = derive(password, &salt, MEMORY, PASSES)?;
        Ok(Self {
            id,
            memory: MEMORY,
            passes: PASSES,
            salt: BASE64.encode(&salt),
            key: BASE64.encode(&seal(&own, key.as_slice(), ABOUT_KEY)?),
        })
    }

    /// `None` when the password is wrong. Takes its time.
    pub(crate) fn open(&self, password: &Secret) -> io::Result<Option<Key>> {
        if self.memory > MOST_MEMORY || self.passes > MOST_PASSES {
            return Err(damaged());
        }
        let decode = |text: &str| BASE64.decode(text.as_bytes()).map_err(|_| damaged());
        let (salt, sealed) = (decode(&self.salt)?, decode(&self.key)?);
        let own = derive(password, &salt, self.memory, self.passes)?;
        let Some(bytes) = unseal(&own, &sealed, ABOUT_KEY) else {
            return Ok(None);
        };
        let key = <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| damaged())?;
        Ok(Some(Zeroizing::new(key)))
    }
}

fn derive(password: &Secret, salt: &[u8], memory: u32, passes: u32) -> io::Result<Key> {
    let mut key = Zeroizing::new([0; 32]);
    let params = Params::new(memory, passes, 1, None).map_err(|_| damaged())?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.text().as_bytes(), salt, key.as_mut_slice())
        .map_err(|_| damaged())?;
    Ok(key)
}

pub(crate) fn is_sealed(bytes: &[u8]) -> bool {
    bytes.starts_with(MARK)
}

/// It can only be read again as the same thing.
pub(crate) fn seal(key: &Key, bytes: &[u8], about: &str) -> io::Result<Vec<u8>> {
    let failed = |_| io::Error::other("The secret cannot be encrypted");
    let nonce = random::<NONCE>()?;
    let payload = Payload {
        msg: bytes,
        aad: about.as_bytes(),
    };
    let cipher = Aes256Gcm::new((&**key).into());
    let sealed = cipher.encrypt((&nonce).into(), payload).map_err(failed)?;
    Ok([MARK, &nonce, &sealed].concat())
}

pub(crate) fn unseal(key: &Key, bytes: &[u8], about: &str) -> Option<Zeroizing<Vec<u8>>> {
    let (nonce, sealed) = bytes.strip_prefix(MARK)?.split_first_chunk::<NONCE>()?;
    let payload = Payload {
        msg: sealed,
        aad: about.as_bytes(),
    };
    let cipher = Aes256Gcm::new((&**key).into());
    cipher
        .decrypt(nonce.into(), payload)
        .ok()
        .map(Zeroizing::new)
}
