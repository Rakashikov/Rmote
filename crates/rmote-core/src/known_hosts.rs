//! The keys of servers, in the file that `ssh` uses, too: `~/.ssh/known_hosts`.

use std::{
    fs,
    io::{self, Write as _},
    path::PathBuf,
};

use hmac::{Hmac, KeyInit as _, Mac as _};
use russh::keys::{Algorithm, HashAlg, PublicKey, parse_public_key_base64};
use sha1::Sha1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Known {
    Yes,
    New,
    /// The server had other keys until now. These are their fingerprints.
    Changed {
        before: Vec<String>,
    },
    /// Somebody has declared this key invalid.
    Revoked,
}

#[derive(Clone, Debug)]
pub struct KnownHosts {
    path: PathBuf,
}

impl KnownHosts {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn of_the_user() -> Option<Self> {
        Some(Self::new(
            std::env::home_dir()?.join(".ssh").join("known_hosts"),
        ))
    }

    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> io::Result<Known> {
        let name = name(host, port);
        let text = self.read()?;
        let mut is_known = false;
        let mut before = Vec::new();
        for entry in entries_of(&text, &name) {
            let is_same = entry.key.key_data() == key.key_data();
            match entry.mark {
                Some("@revoked") if is_same => return Ok(Known::Revoked),
                Some(_) => {}
                None if is_same => is_known = true,
                None => before.push(entry.key.fingerprint(HashAlg::Sha256).to_string()),
            }
        }
        Ok(if is_known {
            Known::Yes
        } else if before.is_empty() {
            Known::New
        } else {
            Known::Changed { before }
        })
    }

    /// Which kinds of keys this server is known by. It has to be asked for one of them: it may
    /// have others, and those would look like a changed key.
    pub fn kinds(&self, host: &str, port: u16) -> io::Result<Vec<Algorithm>> {
        let text = self.read()?;
        Ok(entries_of(&text, &name(host, port))
            .filter(|entry| entry.mark.is_none())
            .map(|entry| entry.key.algorithm())
            .collect())
    }

    pub fn remember(&self, host: &str, port: u16, key: &PublicKey) -> io::Result<()> {
        let text = self.read()?;
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut line = Vec::new();
        append(&mut line, &text, &name(host, port), key)?;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(&line)?;
        file.sync_all()
    }

    /// Forgets the keys that this very server had, and nothing else. The file as it was stays
    /// beside it, as `ssh-keygen -R` does it.
    pub fn replace(&self, host: &str, port: u16, key: &PublicKey) -> io::Result<()> {
        let name = name(host, port);
        let text = self.read()?;
        let mut new = Vec::with_capacity(text.len());
        for line in text.split_inclusive(|byte| *byte == b'\n') {
            new.extend(without(line, &name));
        }
        let mut line = Vec::new();
        append(&mut line, &new, &name, key)?;
        new.extend(line);
        // It may be a link to the real file.
        let path = fs::canonicalize(&self.path)?;
        fs::copy(&path, path.with_extension("old"))?;
        let beside = path.with_extension("rmote-new");
        let mut file = fs::File::create(&beside)?;
        file.write_all(&new)?;
        file.sync_all()?;
        drop(file);
        fs::rename(beside, path)
    }

    fn read(&self) -> io::Result<Vec<u8>> {
        match fs::read(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            read => read,
        }
    }
}

/// How the file calls a server.
fn name(host: &str, port: u16) -> String {
    let host = host.to_lowercase();
    if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

fn append(line: &mut Vec<u8>, before: &[u8], name: &str, key: &PublicKey) -> io::Result<()> {
    if before.last().is_some_and(|byte| *byte != b'\n') {
        line.push(b'\n');
    }
    let mut key = key.clone();
    key.set_comment("");
    let key = key.to_openssh().map_err(io::Error::other)?;
    writeln!(line, "{name} {}", key.trim_end())
}

struct Entry<'a> {
    /// `@revoked` or `@cert-authority`.
    mark: Option<&'a str>,
    key: PublicKey,
}

/// The lines about `name` that can be read.
fn entries_of<'a>(text: &'a [u8], name: &'a str) -> impl Iterator<Item = Entry<'a>> {
    text.split(|byte| *byte == b'\n')
        .filter_map(|line| {
            std::str::from_utf8(line)
                .ok()
                .or_else(|| before_comment(line))
        })
        .filter_map(move |line| {
            let mut words = line.split_ascii_whitespace();
            let mut names = words.next().filter(|word| !word.starts_with('#'))?;
            let mark = names.starts_with('@').then_some(names);
            if mark.is_some() {
                names = words.next()?;
            }
            if !is_about(names, name) {
                return None;
            }
            let key = parse_public_key_base64(words.nth(1)?).ok()?;
            Some(Entry { mark, key })
        })
}

/// A comment may be in any encoding. What counts comes before it.
fn before_comment(line: &[u8]) -> Option<&str> {
    let error = std::str::from_utf8(line).err()?;
    std::str::from_utf8(line.get(..error.valid_up_to())?).ok()
}

fn is_about(names: &str, name: &str) -> bool {
    if names.starts_with('|') {
        return is_hash_of(names, name);
    }
    let mut is_about = false;
    for pattern in names.split(',') {
        match pattern.strip_prefix('!') {
            Some(pattern) if fits(pattern, name) => return false,
            Some(_) => {}
            None => is_about |= fits(pattern, name),
        }
    }
    is_about
}

/// `|1|salt|hash`: the name itself cannot be read from the file.
fn is_hash_of(hashed: &str, name: &str) -> bool {
    let read = |text: &str| data_encoding::BASE64.decode(text.as_bytes()).ok();
    let Some((salt, hash)) = hashed
        .strip_prefix("|1|")
        .and_then(|rest| rest.split_once('|'))
        .and_then(|(salt, hash)| Some((read(salt)?, read(hash)?)))
    else {
        return false;
    };
    Hmac::<Sha1>::new_from_slice(&salt).is_ok_and(|mut mac| {
        mac.update(name.as_bytes());
        mac.verify_slice(&hash).is_ok()
    })
}

/// `*` stands for any text, `?` for one letter.
fn fits(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n) = (0, 0);
    // Where to go on when the last star has to stand for one letter more.
    let mut star = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(sign) if *sign == '?' || name.get(n) == Some(sign) => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    p = at + 1;
                    n = from + 1;
                }
                None => return false,
            },
        }
    }
    pattern.iter().skip(p).all(|sign| *sign == '*')
}

/// The line without this server. Patterns and marked lines speak about more than one, and stay.
fn without(line: &[u8], name: &str) -> Vec<u8> {
    let start = line
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(line.len());
    let (indent, rest) = line.split_at(start);
    let end = rest
        .iter()
        .position(u8::is_ascii_whitespace)
        .unwrap_or(rest.len());
    let (names, key) = rest.split_at(end);
    let Ok(names) = std::str::from_utf8(names) else {
        return line.to_vec();
    };
    if names.starts_with(['#', '@']) {
        return line.to_vec();
    }
    let is_this = |one: &str| one.to_lowercase() == name || is_hash_of(one, name);
    let others: Vec<_> = names.split(',').filter(|one| !is_this(one)).collect();
    if others.is_empty() {
        return Vec::new();
    }
    [indent, others.join(",").as_bytes(), key].concat()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;
    use std::fs;

    // Made with the ssh-keygen of Windows, for these tests only.
    const ONE: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBXLUWaR0opb5QE81AE8XLEjVfucj6P7bqo5tKV/2ljz";
    const ONE_PRINT: &str = "SHA256:7V9ERPhgJAOhiuFecuos7sSVzM3bGrdmXes/Xmhdno4";
    const TWO: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIF1g7bX1PVQ6dWet4YLZHbJ1+GmyGaI8HmjoLSCACY1X";
    const THREE: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBIPhR0PZG9L0YY/lpzmsh28pnaHeWC42T40ECRG0HkCL441n0dx3AZXL+A9TVcR6s4bqoxEd1coYAz4W1z9OHG0=";
    /// `web.example.com` and `[web.example.com]:2222`.
    const HASHED: &str = "|1|jgwI0JjVk6NZlN3CmsUAegxFTwc=|mSqVEwx10aawJxvQXuJ+hLYx93E=";
    const HASHED_PORT: &str = "|1|k89o5DrD0UP3LRTxqnnJADDkK7Y=|fTH4K2uTDSoD841Y5Qd7qfUjhqE=";

    fn key(text: &str) -> PublicKey {
        PublicKey::from_openssh(text).unwrap()
    }

    struct Folder(tempfile::TempDir);

    impl Folder {
        fn with(text: impl AsRef<[u8]>) -> (Self, KnownHosts) {
            let folder = Self(tempfile::tempdir().unwrap());
            fs::write(folder.file(), text).unwrap();
            let known = KnownHosts::new(folder.file());
            (folder, known)
        }

        fn file(&self) -> PathBuf {
            self.0.path().join("known_hosts")
        }

        fn text(&self) -> String {
            fs::read_to_string(self.file()).unwrap()
        }
    }

    fn check(text: impl AsRef<[u8]>, host: &str, port: u16, offered: &str) -> Known {
        let (_folder, known) = Folder::with(text);
        known.check(host, port, &key(offered)).unwrap()
    }

    #[test]
    fn without_a_file_every_server_is_new() {
        let folder = tempfile::tempdir().unwrap();
        let known = KnownHosts::new(folder.path().join(".ssh").join("known_hosts"));
        assert_eq!(known.check("web", 22, &key(ONE)).unwrap(), Known::New);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_an_empty_one() {
        let folder = tempfile::tempdir().unwrap();
        let known = KnownHosts::new(folder.path().to_owned());
        assert!(known.check("web", 22, &key(ONE)).is_err());
        assert!(known.remember("web", 22, &key(ONE)).is_err());
    }

    #[test]
    fn a_known_server_is_found_however_it_is_written() {
        for (line, host, port) in [
            (format!("web {ONE}"), "web", 22),
            (format!("web {ONE} a comment"), "web", 22),
            (format!("[web]:2222 {ONE}"), "web", 2222),
            (format!("WEB {ONE}"), "web", 22),
            (format!("web {ONE}"), "Web", 22),
            (format!("db,web,10.0.0.1 {ONE}"), "web", 22),
            (format!("  web\t{}  \r", ONE.replace(' ', "  ")), "web", 22),
            (format!("{HASHED} {ONE}"), "web.example.com", 22),
            (format!("{HASHED_PORT} {ONE}"), "web.example.com", 2222),
            (format!("*.example.com {ONE}"), "web.example.com", 22),
            (format!("we? {ONE}"), "web", 22),
        ] {
            assert_eq!(check(&line, host, port, ONE), Known::Yes, "{line}");
        }
    }

    #[test]
    fn other_servers_do_not_count() {
        for line in [
            format!("db {ONE}"),
            format!("[web]:2222 {ONE}"),
            format!("{HASHED} {ONE}"),
            format!("*,!web {ONE}"),
            format!("# web {ONE}"),
            format!("@cert-authority web {ONE}"),
        ] {
            assert_eq!(check(&line, "web", 22, ONE), Known::New, "{line}");
        }
    }

    #[test]
    fn another_key_is_a_changed_one() {
        let before = vec![ONE_PRINT.to_owned()];
        let changed = Known::Changed { before };
        assert_eq!(check(format!("web {ONE}"), "web", 22, TWO), changed);
        assert_eq!(check(format!("web {ONE}"), "web", 22, THREE), changed);
        let both = format!("web {ONE}\nweb {THREE}\n");
        assert_eq!(check(both, "web", 22, THREE), Known::Yes);
    }

    #[test]
    fn a_revoked_key_stays_revoked() {
        let text = format!("web {ONE}\n@revoked * {ONE}\n");
        assert_eq!(check(text, "web", 22, ONE), Known::Revoked);
    }

    #[test]
    fn a_broken_line_does_not_hide_the_others() {
        let mut text =
            b"\xff\xfe\nweb\nweb ssh-ed25519 AAAA!\n|1|x|y ssh-ed25519 AAAA\n\n".to_vec();
        text.extend(format!("web {ONE}").bytes());
        assert_eq!(check(text, "web", 22, ONE), Known::Yes);
    }

    #[test]
    fn the_known_kinds_are_told() {
        let (_folder, known) = Folder::with(format!("web {THREE}\ndb {ONE}\n"));
        assert_eq!(known.kinds("web", 22).unwrap(), [key(THREE).algorithm()]);
    }

    #[test]
    fn a_new_server_gets_its_own_line() {
        let (folder, known) = Folder::with(format!("db {TWO}"));
        known.remember("Web", 2222, &key(ONE)).unwrap();
        assert_eq!(folder.text(), format!("db {TWO}\n[web]:2222 {ONE}\n"));
        assert_eq!(known.check("web", 2222, &key(ONE)).unwrap(), Known::Yes);
    }

    #[test]
    fn the_first_server_makes_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(".ssh").join("known_hosts");
        KnownHosts::new(file.clone())
            .remember("web", 22, &key(ONE))
            .unwrap();
        assert_eq!(fs::read_to_string(file).unwrap(), format!("web {ONE}\n"));
    }

    #[test]
    fn replacing_touches_only_this_server() {
        let text = format!(
            "# mine\r\nweb.example.com,10.0.0.1 {TWO} note\r\n{HASHED} {THREE}\n*.example.com {TWO}\n\
             @cert-authority web.example.com {TWO}\ndb {TWO}\n"
        );
        let (folder, known) = Folder::with(&text);
        known.replace("web.example.com", 22, &key(ONE)).unwrap();
        assert_eq!(
            folder.text(),
            format!(
                "# mine\r\n10.0.0.1 {TWO} note\r\n*.example.com {TWO}\n\
                 @cert-authority web.example.com {TWO}\ndb {TWO}\nweb.example.com {ONE}\n"
            )
        );
        let old = folder.0.path().join("known_hosts.old");
        assert_eq!(fs::read_to_string(old).unwrap(), text);
        assert_eq!(
            known.check("web.example.com", 22, &key(ONE)).unwrap(),
            Known::Yes
        );
    }
}
