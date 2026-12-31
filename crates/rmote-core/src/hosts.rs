//! The servers that the user has written down. Nothing secret is in here.

use std::{
    hash::{BuildHasher as _, RandomState},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Address, AddressError, Encryption, Entry, Hop, Options, Route, Seen, Through, What,
    options::is_usual, store::Stored,
};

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
    #[serde(default, skip_serializing_if = "is_usual")]
    pub what: What,
    #[serde(default, skip_serializing_if = "is_usual")]
    pub options: Options,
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
            what: What::default(),
            options: Options::default(),
        }
    }

    /// As people type it. `ftp://` and `ftps://` are other servers than all the rest.
    pub fn typed(text: &str) -> Result<Self, AddressError> {
        let text = text.trim();
        let kinds = [
            ("ftp://", Encryption::Possible),
            ("ftps://", Encryption::Implicit),
        ];
        for (start, encryption) in kinds {
            let (Some(head), Some(rest)) = (text.get(..start.len()), text.get(start.len()..))
            else {
                continue;
            };
            if head.eq_ignore_ascii_case(start) {
                let place = rest.split('/').next().unwrap_or_default();
                let address = Address::read(place, encryption.port())?;
                return Ok(Self {
                    what: What::Ftp(encryption),
                    ..Self::new(address.host.clone(), address)
                });
            }
        }
        let address: Address = text.parse()?;
        Ok(Self::new(address.host.clone(), address))
    }

    /// Where it is, as somebody could type it.
    pub fn place(&self) -> String {
        self.what.place(&self.address)
    }

    /// Others can be reached through it.
    pub fn is_ssh(&self) -> bool {
        matches!(self.what, What::Ssh | What::Sftp)
    }

    /// It has an address where a server answers.
    pub fn is_server(&self) -> bool {
        !matches!(self.what, What::Wsl(_))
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
    #[serde(default, skip_serializing_if = "is_usual")]
    pub what: What,
    #[serde(default)]
    pub host: Option<u64>,
    /// Seconds since 1970.
    pub at: u64,
    /// How it was then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<Seen>,
}

impl Recent {
    /// The same once more, for whoever is not in the list.
    pub fn host_again(&self) -> Host {
        Host {
            what: self.what.clone(),
            ..Host::new(self.address.host.clone(), self.address.clone())
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "File", into = "File")]
pub struct Hosts {
    hosts: Vec<Host>,
    /// Written by a newer RMote. They stay in the file as they are.
    strange: Vec<Value>,
    folders: Vec<Folder>,
    recent: Vec<Recent>,
}

#[derive(Serialize, Deserialize)]
struct File {
    #[serde(default)]
    hosts: Vec<Value>,
    #[serde(default)]
    folders: Vec<Folder>,
    #[serde(default)]
    recent: Vec<Recent>,
}

impl From<File> for Hosts {
    fn from(file: File) -> Self {
        let (mut hosts, mut strange) = (Vec::new(), Vec::new());
        for value in file.hosts {
            match Host::deserialize(&value) {
                Ok(host) => hosts.push(host),
                Err(_) => strange.push(value),
            }
        }
        Self {
            hosts,
            strange,
            folders: file.folders,
            recent: file.recent,
        }
    }
}

impl From<Hosts> for File {
    fn from(all: Hosts) -> Self {
        let hosts = all.hosts.iter().map(serde_json::to_value);
        Self {
            hosts: hosts.filter_map(Result::ok).chain(all.strange).collect(),
            folders: all.folders,
            recent: all.recent,
        }
    }
}

impl Stored for Hosts {
    const VERSION: u32 = 1;
}

#[derive(Clone, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "there is one at a time, and nobody keeps it"
)]
pub enum Change {
    /// Adds a server, or replaces the one with the same id.
    Put(Host),
    Remove(u64),
    RenameFolder(String, String),
    ColorFolder(String, Color),
    /// The servers in it stay, without a folder.
    RemoveFolder(String),
    Used(Recent),
    /// How the server of this address is. It was used before.
    Saw(Address, Seen),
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
            host.is_server()
                && one.user == address.user
                && one.port == address.port
                && one.host.eq_ignore_ascii_case(&address.host)
        })
    }

    /// Everything that an RMote without a list of passwords may have remembered. `keys` are the usual
    /// ones.
    pub fn may_have_secrets(&self, keys: &[PathBuf]) -> Vec<Entry> {
        let servers = self.hosts.iter().filter(|host| host.is_server());
        let hosts = servers.map(|host| &host.address);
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

    /// How to get to it from here.
    pub fn route(&self, host: &Host) -> Route {
        let mut route = Route {
            proxy: host.options.network.proxy.clone(),
            ..Route::default()
        };
        let mut seen = vec![host.id];
        let mut through = host.options.network.through.clone();
        while let Some(next) = through.take() {
            let hop = match next {
                Through::Address(address) => Hop {
                    name: address.host.clone(),
                    address,
                    way: Way::Any,
                    credential: None,
                },
                Through::Host(id) => {
                    let next = self.host(id).filter(|next| next.is_ssh());
                    let Some(next) = next else {
                        route.problem =
                            Some("The server in between is not in the list any more".to_owned());
                        break;
                    };
                    if seen.contains(&id) {
                        route.problem = Some(format!("This way leads back to {}", next.name));
                        break;
                    }
                    seen.push(id);
                    // Whoever is nearer knows better how to get out of here.
                    route.proxy = next.options.network.proxy.clone().or(route.proxy);
                    through.clone_from(&next.options.network.through);
                    Hop {
                        name: next.name.clone(),
                        address: next.address.clone(),
                        way: next.way.clone(),
                        credential: next.credential,
                    }
                }
            };
            route.hops.insert(0, hop);
        }
        route
    }

    /// Which servers sign in with this credential.
    pub fn with_credential(&self, id: u64) -> Vec<&Host> {
        let is_it = |host: &&Host| host.credential == Some(id);
        self.hosts.iter().filter(is_it).collect()
    }

    pub fn color(&self, host: &Host) -> Option<Color> {
        if let Some(own) = host.options.bookmark.color {
            return Some(own);
        }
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
            let all = format!("{}\n{}\n{folder}", host.name, host.place()).to_lowercase();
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
            Change::Saw(address, seen) => {
                let mut recent = self.recent.iter_mut();
                if let Some(recent) = recent.find(|recent| recent.address == address) {
                    recent.seen = Some(seen);
                }
            }
            Change::Used(mut recent) => {
                // Until the server says it again.
                let before = self.recent.iter().find(|one| one.address == recent.address);
                let before = before.and_then(|before| before.seen.clone());
                recent.seen = recent.seen.or(before);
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
            if recent.host == Some(host.id) && recent.address != host.address {
                // That may be another machine.
                recent.seen = None;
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
                what: What::Ssh,
                host: None,
                at,
                seen: None,
            }));
        }
        let ats: Vec<_> = hosts.recent().iter().map(|one| one.at).collect();
        assert_eq!(ats, [11, 10, 9, 8, 7, 6, 5, 4]);
    }

    #[test]
    fn how_a_server_was_is_remembered_until_it_is_another_one() {
        let mut one = host("web", "me@web", None);
        let mut hosts = with([one.clone()]);
        let used = |at| {
            Change::Used(Recent {
                address: "me@web".parse().unwrap(),
                what: What::Ssh,
                host: Some(one.id),
                at,
                seen: None,
            })
        };
        let seen = Seen {
            disk: Some(92),
            ..Seen::default()
        };
        hosts.apply(used(1));
        hosts.apply(Change::Saw(one.address.clone(), seen.clone()));
        hosts.apply(used(2));
        assert_eq!(hosts.recent()[0].seen, Some(seen));
        one.address = "me@elsewhere".parse().unwrap();
        hosts.apply(Change::Put(one));
        assert_eq!(hosts.recent()[0].seen, None);
    }

    #[test]
    fn recent_ones_follow_their_server() {
        let mut one = host("web", "me@web", None);
        let mut hosts = with([one.clone()]);
        hosts.apply(Change::Used(Recent {
            address: one.address.clone(),
            what: What::Ssh,
            host: Some(one.id),
            at: 1,
            seen: None,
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
            what: What::Ssh,
            host: None,
            at: 1,
            seen: None,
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
    fn a_list_of_the_step_before_is_read() {
        let text = serde_json::json!({
            "version": 1,
            "hosts": [{"id": 7, "name": "web", "address": "me@web", "folder": null, "way": "any"}],
        });
        let hosts: Hosts = serde_json::from_value(text).unwrap();
        let host = hosts.host(7).unwrap();
        assert_eq!(
            (&host.what, &host.options),
            (&What::Ssh, &Options::default())
        );
        assert!(host.options.ssh.shows_files);
        assert_eq!(host.options.terminal.kind, "xterm-256color");
    }

    #[test]
    fn what_a_newer_rmote_has_written_stays() {
        let strange =
            serde_json::json!({"id": 8, "name": "desk", "address": "me@desk", "what": "rdp"});
        let text = serde_json::json!({
            "hosts": [strange, {"id": 7, "name": "web", "address": "me@web"}],
        });
        let mut hosts: Hosts = serde_json::from_value(text).unwrap();
        assert_eq!(names(&hosts), ["web"]);
        hosts.apply(Change::Remove(7));
        let text = serde_json::to_value(&hosts).unwrap();
        assert_eq!(text["hosts"], serde_json::json!([strange]));
    }

    fn through(host: &mut Host, other: &Host) {
        host.options.network.through = Some(Through::Host(other.id));
    }

    #[test]
    fn the_way_goes_through_all_of_them() {
        let proxy = |host: &str| crate::Proxy {
            kind: crate::ProxyKind::Http,
            address: format!("{host}:8080").parse().unwrap(),
        };
        let mut far = host("far", "me@far", None);
        let mut middle = host("middle", "me@middle", None);
        let mut near = host("near", "me@near", None);
        middle.way = Way::Password;
        through(&mut far, &middle);
        through(&mut middle, &near);
        far.options.network.proxy = Some(proxy("one"));
        near.options.network.proxy = Some(proxy("two"));
        let hosts = with([far.clone(), middle.clone(), near.clone()]);
        let route = hosts.route(&far);
        let hops: Vec<_> = route
            .hops
            .iter()
            .map(|hop| (&*hop.name, &hop.way))
            .collect();
        assert_eq!(hops, [("near", &Way::Any), ("middle", &Way::Password)]);
        assert_eq!((route.proxy, route.problem), (Some(proxy("two")), None));
        assert_eq!(hosts.route(&near).hops, []);
    }

    #[test]
    fn a_way_in_a_circle_is_no_way() {
        let mut one = host("web-01", "me@one", None);
        let mut two = host("web-02", "me@two", None);
        through(&mut one, &two);
        through(&mut two, &one);
        let mut hosts = with([one.clone(), two.clone()]);
        let problem = hosts.route(&one).problem;
        assert_eq!(problem.as_deref(), Some("This way leads back to web-01"));
        hosts.apply(Change::Remove(two.id));
        assert!(
            hosts
                .route(&one)
                .problem
                .unwrap()
                .contains("not in the list")
        );
    }

    #[test]
    fn a_system_on_this_computer_is_no_server() {
        let mut one = host("Ubuntu", "Ubuntu", None);
        one.what = What::Wsl(crate::Wsl::default());
        let hosts = with([one.clone()]);
        assert_eq!(hosts.by_address(&one.address), None);
        assert_eq!(hosts.may_have_secrets(&[]), []);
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

    #[test]
    fn a_link_to_ftp_is_a_server_of_ftp() {
        let read = |text: &str| {
            let host = Host::typed(text).unwrap();
            (host.what.clone(), host.address.to_string(), host.place())
        };
        let ftp = What::Ftp(Encryption::Possible);
        let whole = What::Ftp(Encryption::Implicit);
        let is = |what: &What, address: &str, place: &str| {
            (what.clone(), address.to_owned(), place.to_owned())
        };
        assert_eq!(
            read("ftp://shop@web"),
            is(&ftp, "shop@web:21", "ftp://shop@web")
        );
        assert_eq!(
            read(" FTP://web:2121/pub/x "),
            is(&ftp, "web:2121", "ftp://web:2121")
        );
        assert_eq!(read("ftps://web/"), is(&whole, "web:990", "ftps://web"));
        assert_eq!(
            read("ftp://[fe80::1]"),
            is(&ftp, "[fe80::1]:21", "ftp://fe80::1")
        );
        assert_eq!(read("ftp://web:22"), is(&ftp, "web", "ftp://web:22"));
        assert_eq!(read("me@web"), is(&What::Ssh, "me@web", "me@web"));
        for text in ["ftp://web:22", "ftp://fe80::1", "ftps://me@web:21"] {
            assert_eq!(Host::typed(text).unwrap().place(), text);
        }
        assert_eq!(
            Host::typed("ftp://me:secret@web").unwrap_err(),
            AddressError::Password
        );
        assert!(Host::typed("ftp://").is_err());
    }

    #[test]
    fn a_visit_to_ftp_stays_one() {
        let mut hosts = Hosts::default();
        let ftp = What::Ftp(Encryption::Possible);
        let address: Address = "web:21".parse().unwrap();
        hosts.apply(Change::Used(Recent {
            address: address.clone(),
            what: ftp.clone(),
            host: None,
            at: 1,
            seen: None,
        }));
        let text = serde_json::to_string(&hosts).unwrap();
        let read: Hosts = serde_json::from_str(&text).unwrap();
        assert_eq!(read.recent()[0].host_again().what, ftp);
        // Of an older RMote.
        let old = r#"{"recent":[{"address":"web","at":1}]}"#;
        let read: Hosts = serde_json::from_str(old).unwrap();
        assert_eq!(read.recent()[0].what, What::Ssh);
        assert!(!serde_json::to_string(&read).unwrap().contains("what"));
    }

    #[test]
    fn nobody_goes_through_a_server_of_ftp() {
        let mut hosts = Hosts::default();
        let between = Host::typed("ftp://web").unwrap();
        let mut far = host("far", "me@far", None);
        far.options.network.through = Some(Through::Host(between.id));
        hosts.apply(Change::Put(between));
        assert!(hosts.route(&far).problem.is_some());
        assert_eq!(hosts.find("ftp").len(), 1);
    }
}
