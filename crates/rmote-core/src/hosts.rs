//! The servers that the user has written down. Nothing secret is in here.

use std::{
    hash::{BuildHasher as _, RandomState},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};

use crate::{Address, Entry, store::Stored};

/// So many servers are remembered as used last.
const RECENT: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub id: u64,
    pub name: String,
    pub address: Address,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub way: Way,
    /// The number of the one that signs in, whatever the address and the way say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<u64>,
}

impl Host {
    pub fn new(name: String, address: Address) -> Self {
        // Another window may add one at the same time, so counting would not do. Every program that
        // reads JSON can hold a number of this size.
        let id = RandomState::new().hash_one(0) >> 12;
        Self {
            id,
            name,
            address,
            folder: None,
            way: Way::default(),
            credential: None,
        }
    }
}

/// How to sign in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// The agent, the usual keys, and then a password.
    #[default]
    Any,
    Key(PathBuf),
    Password,
    Agent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub name: String,
    pub color: Color,
}

/// By name, so that the look can change without the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Color {
    Amber,
    Violet,
    Blue,
    Green,
    Rose,
    Ice,
}

impl Color {
    pub const ALL: [Self; 6] = [
        Self::Amber,
        Self::Violet,
        Self::Blue,
        Self::Green,
        Self::Rose,
        Self::Ice,
    ];
}

/// A server that let the user in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub address: Address,
    #[serde(default)]
    pub host: Option<u64>,
    /// Seconds since 1970.
    pub at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hosts {
    #[serde(default)]
    hosts: Vec<Host>,
    #[serde(default)]
    folders: Vec<Folder>,
    #[serde(default)]
    recent: Vec<Recent>,
}

impl Stored for Hosts {
    const VERSION: u32 = 1;
}

#[derive(Clone, Debug)]
pub enum Change {
    /// Adds a server, or replaces the one with the same id.
    Put(Host),
    Remove(u64),
    RenameFolder(String, String),
    ColorFolder(String, Color),
    /// The servers in it stay, without a folder.
    RemoveFolder(String),
    Used(Recent),
}

impl Hosts {
    /// In the order of their names.
    pub fn hosts(&self) -> &[Host] {
        &self.hosts
    }

    /// In the order of their names. Some may be empty.
    pub fn folders(&self) -> &[Folder] {
        &self.folders
    }

    /// The latest first.
    pub fn recent(&self) -> &[Recent] {
        &self.recent
    }

    pub fn host(&self, id: u64) -> Option<&Host> {
        self.hosts.iter().find(|host| host.id == id)
    }

    pub fn by_address(&self, address: &Address) -> Option<&Host> {
        self.hosts.iter().find(|host| {
            let one = &host.address;
            one.user == address.user
                && one.port == address.port
                && one.host.eq_ignore_ascii_case(&address.host)
        })
    }

    /// Everything that an RMote without a list of passwords may have remembered. `keys` are the usual
    /// ones.
    pub fn may_have_secrets(&self, keys: &[PathBuf]) -> Vec<Entry> {
        let hosts = self.hosts.iter().map(|host| &host.address);
        let addresses = hosts.chain(self.recent.iter().map(|recent| &recent.address));
        let own = self.hosts.iter().filter_map(|host| match &host.way {
            Way::Key(file) => Some(file),
            _ => None,
        });
        let files = own.chain(keys).cloned();
        addresses
            .map(Entry::password)
            .chain(files.map(|file| Entry::Passphrase { file }))
            .collect()
    }

    pub fn color(&self, host: &Host) -> Option<Color> {
        let name = host.folder.as_ref()?;
        let folder = self.folders.iter().find(|folder| folder.name == *name)?;
        Some(folder.color)
    }

    /// Those that have every word somewhere in the name, the address or the folder.
    pub fn find(&self, text: &str) -> Vec<&Host> {
        let text = text.to_lowercase();
        let words: Vec<_> = text.split_whitespace().collect();
        let fits = |host: &&Host| {
            let folder = host.folder.as_deref().unwrap_or_default();
            let all = format!("{}\n{}\n{folder}", host.name, host.address).to_lowercase();
            words.iter().all(|word| all.contains(word))
        };
        self.hosts.iter().filter(fits).collect()
    }

    pub fn apply(&mut self, change: Change) {
        match change {
            Change::Put(host) => self.put(host),
            Change::Remove(id) => {
                self.hosts.retain(|host| host.id != id);
                self.recent.retain(|recent| recent.host != Some(id));
            }
            Change::RenameFolder(before, now) => self.rename_folder(&before, &now),
            Change::ColorFolder(name, color) => {
                if let Some(folder) = self.folders.iter_mut().find(|folder| folder.name == name) {
                    folder.color = color;
                }
            }
            Change::RemoveFolder(name) => {
                self.folders.retain(|folder| folder.name != name);
                for host in &mut self.hosts {
                    host.folder.take_if(|folder| *folder == name);
                }
            }
            Change::Used(recent) => {
                self.recent.retain(|one| one.address != recent.address);
                self.recent.insert(0, recent);
                self.recent.truncate(RECENT);
            }
        }
        self.hosts.sort_by_cached_key(|host| natural(&host.name));
        self.folders
            .sort_by_cached_key(|folder| natural(&folder.name));
    }

    fn put(&mut self, mut host: Host) {
        host.folder = host.folder.and_then(|name| self.folder(&name));
        for recent in &mut self.recent {
            if recent.host == Some(host.id) {
                recent.address = host.address.clone();
            }
        }
        match self.hosts.iter_mut().find(|one| one.id == host.id) {
            Some(one) => *one = host,
            None => self.hosts.push(host),
        }
    }

    /// The name as it is written in the list. Makes the folder when there is none.
    fn folder(&mut self, name: &str) -> Option<String> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let is_it = |folder: &&Folder| folder.name.to_lowercase() == name.to_lowercase();
        if let Some(folder) = self.folders.iter().find(is_it) {
            return Some(folder.name.clone());
        }
        let is_free = |color: &Color| self.folders.iter().all(|folder| folder.color != *color);
        let next = Color::ALL[self.folders.len() % Color::ALL.len()];
        let color = Color::ALL.into_iter().find(is_free).unwrap_or(next);
        self.folders.push(Folder {
            name: name.to_owned(),
            color,
        });
        Some(name.to_owned())
    }

    fn rename_folder(&mut self, before: &str, now: &str) {
        let Some(ix) = self.folders.iter().position(|folder| folder.name == before) else {
            return;
        };
        if now.trim().is_empty() {
            return;
        }
        let folder = self.folders.remove(ix);
        let count = self.folders.len();
        let Some(name) = self.folder(now) else {
            return;
        };
        // A new one keeps the colour. Otherwise the servers move to the one that was there.
        if self.folders.len() > count
            && let Some(new) = self.folders.last_mut()
        {
            new.color = folder.color;
        }
        for host in &mut self.hosts {
            if host.folder.as_deref() == Some(before) {
                host.folder = Some(name.clone());
            }
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// How many digits, and which.
    Number(usize, String),
    Text(String),
}

/// `web-2` comes before `web-10`.
fn natural(name: &str) -> Vec<Part> {
    let name = name.to_lowercase();
    name.as_bytes()
        .chunk_by(|one, other| one.is_ascii_digit() == other.is_ascii_digit())
        .map(|part| {
            let text = String::from_utf8_lossy(part);
            if part[0].is_ascii_digit() {
                let digits = text.trim_start_matches('0').to_owned();
                Part::Number(digits.len(), digits)
            } else {
                Part::Text(text.into_owned())
            }
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    fn host(name: &str, address: &str, folder: Option<&str>) -> Host {
        Host {
            folder: folder.map(str::to_owned),
            ..Host::new(name.to_owned(), address.parse().unwrap())
        }
    }

    fn with(hosts: impl IntoIterator<Item = Host>) -> Hosts {
        let mut all = Hosts::default();
        for host in hosts {
            all.apply(Change::Put(host));
        }
        all
    }

    fn names(hosts: &Hosts) -> Vec<&str> {
        hosts.hosts().iter().map(|host| &*host.name).collect()
    }

    fn folders(hosts: &Hosts) -> Vec<(&str, Color)> {
        let folders = hosts.folders().iter();
        folders.map(|one| (&*one.name, one.color)).collect()
    }

    #[test]
    fn a_new_folder_comes_with_its_first_server_and_stays() {
        let mut one = host("web", "me@web", Some("Production"));
        let mut hosts = with([one.clone(), host("test", "me@test", Some("staging"))]);
        let both = [("Production", Color::Amber), ("staging", Color::Violet)];
        assert_eq!(folders(&hosts), both);
        one.folder = Some(" Staging ".to_owned());
        hosts.apply(Change::Put(one.clone()));
        assert_eq!(
            hosts.host(one.id).unwrap().folder.as_deref(),
            Some("staging")
        );
        assert_eq!(folders(&hosts), both);
        assert_eq!(hosts.hosts().len(), 2);
    }

    #[test]
    fn a_removed_folder_leaves_its_servers() {
        let mut hosts = with([host("web", "me@web", Some("Production"))]);
        hosts.apply(Change::RemoveFolder("Production".to_owned()));
        assert_eq!(hosts.folders(), []);
        assert_eq!(hosts.hosts()[0].folder, None);
    }

    #[test]
    fn a_folder_with_a_name_that_is_there_joins_it() {
        let mut hosts = with([
            host("a", "me@a", Some("One")),
            host("b", "me@b", Some("Two")),
        ]);
        hosts.apply(Change::RenameFolder("Two".to_owned(), "Three".to_owned()));
        let now = [("One", Color::Amber), ("Three", Color::Violet)];
        assert_eq!(folders(&hosts), now);
        hosts.apply(Change::RenameFolder("Three".to_owned(), "one".to_owned()));
        assert_eq!(folders(&hosts), [("One", Color::Amber)]);
        let is_in = |host: &Host| host.folder.as_deref() == Some("One");
        assert!(hosts.hosts().iter().all(is_in));
        // Only the letters change.
        hosts.apply(Change::RenameFolder("One".to_owned(), "ONE".to_owned()));
        assert_eq!(folders(&hosts), [("ONE", Color::Amber)]);
    }

    #[test]
    fn numbers_are_ordered_as_people_count() {
        let all = ["web-10", "Web-2", "db", "web-2b", "сервер"];
        let hosts = with(all.map(|name| host(name, "me@x", None)));
        assert_eq!(names(&hosts), ["db", "Web-2", "web-2b", "web-10", "сервер"]);
    }

    #[test]
    fn every_word_has_to_be_somewhere() {
        let hosts = with([
            host("web-01", "me@10.0.4.11", Some("Production")),
            host("web-02", "me@10.0.4.12", Some("Production")),
            host("Почта", "me@10.0.9.11", None),
        ]);
        let found = |text| -> Vec<_> {
            let found = hosts.find(text).into_iter();
            found.map(|host| host.name.as_str()).collect()
        };
        assert_eq!(found("prod 11"), ["web-01"]);
        assert_eq!(found("ПОЧ"), ["Почта"]);
        assert_eq!(found("").len(), 3);
        assert_eq!(found("web nothing"), [""; 0]);
    }

    #[test]
    fn the_last_eight_are_remembered_once() {
        let mut hosts = Hosts::default();
        for at in 0..12 {
            let address = format!("me@web-{}", at % 10).parse().unwrap();
            hosts.apply(Change::Used(Recent {
                address,
                host: None,
                at,
            }));
        }
        let ats: Vec<_> = hosts.recent().iter().map(|one| one.at).collect();
        assert_eq!(ats, [11, 10, 9, 8, 7, 6, 5, 4]);
    }

    #[test]
    fn recent_ones_follow_their_server() {
        let mut one = host("web", "me@web", None);
        let mut hosts = with([one.clone()]);
        hosts.apply(Change::Used(Recent {
            address: one.address.clone(),
            host: Some(one.id),
            at: 1,
        }));
        one.address = "me@elsewhere".parse().unwrap();
        hosts.apply(Change::Put(one.clone()));
        assert_eq!(hosts.recent()[0].address, one.address);
        hosts.apply(Change::Remove(one.id));
        assert_eq!(hosts.recent(), []);
    }

    #[test]
    fn it_knows_where_an_older_rmote_kept_secrets() {
        let mut one = host("web", "me@web:2222", None);
        one.way = Way::Key("C:/keys/own".into());
        let mut hosts = with([one]);
        hosts.apply(Change::Used(Recent {
            address: "me@mail".parse().unwrap(),
            host: None,
            at: 1,
        }));
        let passphrase = |file: &str| Entry::Passphrase { file: file.into() };
        assert_eq!(
            hosts.may_have_secrets(&["C:/keys/usual".into()]),
            [
                Entry::password(&"me@web:2222".parse().unwrap()),
                Entry::password(&"me@mail".parse().unwrap()),
                passphrase("C:/keys/own"),
                passphrase("C:/keys/usual"),
            ]
        );
    }

    #[test]
    fn the_file_can_be_read_by_people() {
        let mut one = host("web", "me@web:2222", Some("Production"));
        one.id = 7;
        one.way = Way::Key("C:/keys/id".into());
        let hosts = with([one]);
        let text = serde_json::to_value(&hosts).unwrap();
        let wanted = serde_json::json!({
            "hosts": [{
                "id": 7, "name": "web", "address": "me@web:2222", "folder": "Production",
                "way": {"key": "C:/keys/id"},
            }],
            "folders": [{"name": "Production", "color": "amber"}],
            "recent": [],
        });
        assert_eq!(text, wanted);
        assert_eq!(serde_json::from_value::<Hosts>(text).unwrap(), hosts);
    }
}
