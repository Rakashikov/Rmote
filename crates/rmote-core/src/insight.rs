//! What is asked only while somebody looks at it: services, containers, connections, and what the
//! server is made of. Every question is a script of its own that only reads. The one thing that is
//! done there is to end a program.

use std::{collections::HashMap, time::Duration};

use crate::{
    Raised, Unraised,
    health::{parts, processor},
    session::Session,
};

const PATIENCE: Duration = Duration::from_secs(8);
/// Docker watches for a while before it tells what a container takes.
const LONG_PATIENCE: Duration = Duration::from_secs(20);
/// Of the kernel, for every number of a program.
const STARTED: usize = 20;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Service {
    /// Without `.service`.
    pub name: String,
    pub about: String,
    /// `active`, `inactive`, `failed`, `activating`
    pub state: String,
    /// `running`, `exited`, `dead`
    pub detail: String,
    pub memory: Option<u64>,
    /// How often it was started again by itself.
    pub restarts: u32,
    /// Whether it starts with the server.
    pub starts_itself: Option<bool>,
    pub since: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Services {
    /// Those that failed first, then those that run.
    pub all: Vec<Service>,
    /// The last errors in the journal, the newest first.
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    /// `Up 3 days (healthy)`
    pub status: String,
    pub ports: String,
    /// As the tool says it: `0.15%`, `12MiB / 2GiB`, `1kB / 2kB`
    pub cpu: Option<String>,
    pub memory: Option<String>,
    pub traffic: Option<String>,
}

impl Container {
    pub fn runs(&self) -> bool {
        self.status.starts_with("Up")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Containers {
    /// There is neither Docker nor Podman.
    None,
    /// `docker`, and why it says nothing.
    Refused(String, String),
    /// `docker`, and those that run first.
    All(String, Vec<Container>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    /// `tcp`
    pub protocol: String,
    pub address: String,
    pub port: u16,
    /// Only root sees those of others.
    pub program: Option<String>,
}

impl Listener {
    /// Only the server itself can reach it.
    pub fn is_inside(&self) -> bool {
        self.address.starts_with("127.") || self.address.starts_with("[::1]")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub addresses: Vec<String>,
    /// `up`, `down`, `unknown`
    pub state: String,
    /// Megabits in a second.
    pub speed: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sockets {
    /// `ESTAB`, and how many.
    pub states: Vec<(String, u64)>,
    /// Who is connected, and how often.
    pub peers: Vec<(String, u64)>,
    pub listening: Vec<Listener>,
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub busy: Option<f32>,
    /// Megabytes that are used, and all.
    pub memory: Option<[f32; 2]>,
    pub degrees: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hardware {
    pub name: String,
    pub model: String,
    pub size: u64,
    pub is_turning: bool,
}

/// What it is about, and what is known.
pub type Facts = Vec<(&'static str, String)>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Machine {
    pub system: Facts,
    pub hardware: Facts,
    pub gpus: Vec<Gpu>,
    pub drives: Vec<Hardware>,
    /// The last sign-ins, as `last` says them.
    pub sign_ins: Vec<String>,
    /// Of the last day. Only root may know it.
    pub refused: Option<u32>,
}

/// How a program is asked to end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Force {
    /// It may still save what it has.
    Term,
    /// At once.
    Kill,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    /// It was told to.
    Told,
    /// It is not there any more, whoever has its number now.
    Gone,
    Refused(String),
    /// Nobody became root for it.
    Unraised(Unraised),
    /// The server did not answer.
    Unknown,
}

impl Session {
    /// `None` when there is no answer, and `Some(None)` when there is no systemd. The same goes for
    /// the others.
    pub fn services(&self) -> impl Future<Output = Option<Option<Services>>> + Send + use<> {
        let said = self.run(include_str!("services.sh").to_owned(), PATIENCE);
        async move { Some(services(&said.await?)) }
    }

    pub fn containers(&self) -> impl Future<Output = Option<Option<Containers>>> + Send + use<> {
        let said = self.run(include_str!("containers.sh").to_owned(), LONG_PATIENCE);
        async move { Some(containers(&said.await?)) }
    }

    pub fn sockets(&self) -> impl Future<Output = Option<Option<Sockets>>> + Send + use<> {
        let said = self.run(include_str!("sockets.sh").to_owned(), PATIENCE);
        async move { Some(sockets(&said.await?)) }
    }

    pub fn machine(&self) -> impl Future<Output = Option<Option<Machine>>> + Send + use<> {
        let said = self.run(include_str!("machine.sh").to_owned(), PATIENCE);
        async move { Some(machine(&said.await?)) }
    }

    /// Only the program that began at that moment. Its number may belong to another one by now.
    pub fn end_program(
        &self,
        pid: u32,
        started: u64,
        force: Force,
        raised: Option<&Raised>,
    ) -> impl Future<Output = Ended> + Send + use<> {
        let said = self.run_as(ending(pid, started, force), PATIENCE, raised);
        async move {
            let said = match said.await {
                Ok(said) => said.unwrap_or_default(),
                Err(why) => return Ended::Unraised(why),
            };
            // A shell may greet first.
            match parts(&said).get("ended").and_then(|said| said.last()) {
                None => Ended::Unknown,
                Some(&"gone") => Ended::Gone,
                Some(&"done") => Ended::Told,
                Some(other) => Ended::Refused(why(other)),
            }
        }
    }
}

/// Nothing but numbers goes into it.
fn ending(pid: u32, started: u64, force: Force) -> String {
    let signal = match force {
        Force::Term => "TERM",
        Force::Kill => "KILL",
    };
    format!(
        "export LC_ALL=C\n\
         printf '\\n@ended\\n'\n\
         began=$(sed 's/.*) //' /proc/{pid}/stat 2>/dev/null | cut -d' ' -f{STARTED})\n\
         [ \"$began\" = {started} ] || {{ echo gone; exit; }}\n\
         kill -s {signal} {pid} 2>&1 && echo done\n"
    )
}

/// `sh: 3: kill: Operation not permitted`
fn why(said: &str) -> String {
    let line = said.lines().last().unwrap_or_default();
    line.rsplit(": ").next().unwrap_or(line).to_owned()
}

fn services(said: &str) -> Option<Services> {
    let parts = parts(said);
    let mut all = Vec::new();
    let of_services = parts.get("services")?;
    for block in of_services.split(|line| *line == "--") {
        let known: HashMap<_, _> = block
            .iter()
            .filter_map(|line| line.split_once('='))
            .collect();
        let of = |name: &str| known.get(name).copied().unwrap_or_default();
        if of("Id").is_empty() || of("LoadState") == "not-found" {
            continue;
        }
        all.push(Service {
            name: of("Id").trim_end_matches(".service").to_owned(),
            about: of("Description").to_owned(),
            state: of("ActiveState").to_owned(),
            detail: of("SubState").to_owned(),
            // An endless number stands for none.
            memory: of("MemoryCurrent").parse().ok().filter(|it| *it < u64::MAX),
            restarts: of("NRestarts").parse().unwrap_or_default(),
            starts_itself: match of("UnitFileState") {
                "enabled" => Some(true),
                "disabled" => Some(false),
                _ => None,
            },
            since: Some(of("ActiveEnterTimestamp"))
                .filter(|since| !since.is_empty())
                .map(str::to_owned),
        });
    }
    all.sort_by_key(|one| {
        let rank = match (&*one.state, &*one.detail) {
            ("failed", _) => 0,
            ("active", "running") => 1,
            ("active", _) => 2,
            _ => 3,
        };
        (rank, one.name.clone())
    });
    let errors = parts.get("errors").map_or(&[][..], Vec::as_slice);
    let errors = errors.iter().rev().filter(|line| !line.starts_with("--"));
    (!all.is_empty()).then(|| Services {
        all,
        errors: errors.map(|line| (*line).to_owned()).collect(),
    })
}

fn containers(said: &str) -> Option<Containers> {
    let parts = parts(said);
    if parts.contains_key("none") {
        return Some(Containers::None);
    }
    let tool = (*parts.get("tool")?.first()?).to_owned();
    if let Some(problem) = parts.get("problem") {
        return Some(Containers::Refused(tool, problem.join(" ")));
    }
    let fields = |line: &&str| -> Vec<String> {
        // The line stands beside the tab because an empty field at the end would be lost.
        line.split("\t|")
            .map(|field| field.trim().to_owned())
            .collect()
    };
    let lines = |name: &str| parts.get(name).map_or(&[][..], Vec::as_slice);
    let uses: HashMap<_, _> = lines("use")
        .iter()
        .map(fields)
        .filter(|fields| fields.len() == 4)
        .map(|fields| (fields[0].clone(), fields))
        .collect();
    let all = lines("all").iter().map(fields).filter_map(|fields| {
        let mut fields = fields.into_iter();
        let id = fields.next()?;
        let of_use = |ix: usize| uses.get(&id).map(|all| all[ix].clone());
        let (cpu, memory, traffic) = (of_use(1), of_use(2), of_use(3));
        Some(Container {
            name: fields.next()?,
            image: fields.next()?,
            status: fields.next()?,
            ports: fields.next().unwrap_or_default(),
            id,
            cpu,
            memory,
            traffic,
        })
    });
    let mut all: Vec<_> = all.collect();
    all.sort_by_key(|one| (!one.runs(), one.name.clone()));
    for one in all.iter_mut().filter(|one| !one.runs()) {
        // Some tools tell zeros of those that do not run.
        (one.cpu, one.memory, one.traffic) = (None, None, None);
    }
    Some(Containers::All(tool, all))
}

fn sockets(said: &str) -> Option<Sockets> {
    let parts = parts(said);
    let lines = |name: &str| parts.get(name).map_or(&[][..], Vec::as_slice);
    let mut found = Sockets::default();
    for line in lines("connections") {
        let mut words = line.split_whitespace();
        let (Some(kind), Some(count), Some(name)) = (words.next(), words.next(), words.next())
        else {
            continue;
        };
        let Ok(count) = count.parse() else {
            continue;
        };
        match kind {
            // These are listed one by one.
            "state" if name != "LISTEN" => found.states.push((name.to_owned(), count)),
            "peer" => {
                let name = name.trim_matches(['[', ']']);
                let name = name.strip_prefix("::ffff:").unwrap_or(name);
                found.peers.push((name.to_owned(), count));
            }
            _ => {}
        }
    }
    for line in lines("listening") {
        let words: Vec<_> = line.split_whitespace().collect();
        let Some((address, port)) = words.get(4).and_then(|place| place.rsplit_once(':')) else {
            continue;
        };
        let program = words.get(6..).map(|rest| rest.join(" "));
        let program = program.and_then(|rest| Some(rest.split('"').nth(1)?.to_owned()));
        let Ok(port) = port.parse() else {
            continue;
        };
        found.listening.push(Listener {
            protocol: words[0].to_owned(),
            address: address.to_owned(),
            port,
            program,
        });
    }
    found
        .listening
        .sort_by_key(|one| (one.is_inside(), one.port));
    found.listening.dedup();
    for line in lines("cards") {
        let mut words = line.split_whitespace();
        let (Some(name), Some(state)) = (words.next(), words.next()) else {
            continue;
        };
        let addresses = lines("addresses").iter().filter_map(|line| {
            let (card, address) = line.split_once(' ')?;
            (card == name).then(|| address.to_owned())
        });
        found.cards.push(Card {
            name: name.to_owned(),
            addresses: addresses.collect(),
            state: state.to_owned(),
            speed: words.next().and_then(|speed| speed.parse().ok()),
        });
    }
    (found != Sockets::default()).then_some(found)
}

fn machine(said: &str) -> Option<Machine> {
    let parts = parts(said);
    let lines = |name: &str| parts.get(name).map_or(&[][..], Vec::as_slice);
    let first = |name: &str| lines(name).first().map(|line| (*line).to_owned());
    let after = |part: &str, sign: &str| {
        let line = lines(part).iter().find_map(|line| line.strip_prefix(sign));
        line.map(|rest| rest.trim().to_owned())
    };
    let cpu = |name: &str| after("cpu", name);
    let facts = |all: Vec<(&'static str, Option<String>)>| -> Facts {
        let known = all.into_iter();
        known
            .filter_map(|(name, fact)| Some((name, fact.filter(|fact| !fact.is_empty())?)))
            .collect()
    };
    let updates = lines("updates");
    let updates = updates.iter().filter(|line| line.contains("can be"));
    let system = facts(vec![
        ("Name", first("name")),
        (
            "System",
            first("system").map(|it| it.trim_matches('"').to_owned()),
        ),
        ("Kernel", first("kernel")),
        ("Architecture", first("kind")),
        ("Started", first("began")),
        ("Clock", first("clock")),
        ("Time zone", after("zone", "Timezone=")),
        (
            "Clock is set by the network",
            after("zone", "NTPSynchronized="),
        ),
        ("Packages", first("packages").filter(|count| count != "0")),
        ("Updates", updates.map(|line| (*line).to_owned()).next()),
        (
            "Restart",
            first("restart").map(|_| "Its updates need one".to_owned()),
        ),
    ]);
    let machine = [first("vendor"), first("model")];
    let machine: Vec<_> = machine.into_iter().flatten().collect();
    let hardware = facts(vec![
        ("Machine", Some(machine.join(" "))),
        ("Runs in", first("virtual").filter(|kind| kind != "none")),
        ("Firmware", first("bios")),
        ("Processor", cpu("Model name:").map(|name| processor(&name))),
        ("Cores that programs see", cpu("CPU(s):")),
        ("Cores in a processor", cpu("Core(s) per socket:")),
        ("Processors", cpu("Socket(s):")),
        ("Fastest, MHz", cpu("CPU max MHz:")),
        ("Cache L2", cpu("L2 cache:").or_else(|| cpu("L2:"))),
        ("Cache L3", cpu("L3 cache:").or_else(|| cpu("L3:"))),
        ("Graphics", Some(lines("cards").join(", "))),
    ]);
    let gpus = lines("gpus").iter().filter_map(|line| {
        let fields: Vec<_> = line.split(", ").collect();
        let [name, busy, used, all, degrees] = fields[..] else {
            return None;
        };
        let memory = used.parse().ok().zip(all.parse().ok());
        Some(Gpu {
            name: name.to_owned(),
            busy: busy.parse().ok(),
            memory: memory.map(|(used, all)| [used, all]),
            degrees: degrees.parse().ok(),
        })
    });
    let drives = lines("drives").iter().filter_map(|line| {
        let of = |name: &str| {
            let rest = line.split_once(&format!("{name}=\""))?.1;
            Some(rest.split('"').next()?.trim().to_owned())
        };
        let name = of("NAME").filter(|name| {
            let others = ["loop", "ram", "sr", "zram"];
            !others.iter().any(|other| name.starts_with(other))
        })?;
        Some(Hardware {
            name,
            model: of("MODEL").unwrap_or_default(),
            size: of("SIZE")?.parse().ok().filter(|size| *size > 0)?,
            is_turning: of("ROTA").is_some_and(|it| it == "1"),
        })
    });
    let machine = Machine {
        system,
        hardware,
        gpus: gpus.collect(),
        drives: drives.collect(),
        sign_ins: lines("last")
            .iter()
            .map(|line| (*line).to_owned())
            .collect(),
        refused: first("refused").and_then(|count| count.parse().ok()),
    };
    (machine != Machine::default()).then_some(machine)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    #[test]
    fn services_with_the_failed_first() {
        let said = "@services\nMemoryCurrent=[not set]\nId=zed.service\nDescription=Old\n\
            LoadState=loaded\nActiveState=inactive\nSubState=dead\n--\nMemoryCurrent=454656\n\
            NRestarts=2\nId=cron.service\nDescription=Jobs = work\nLoadState=loaded\n\
            ActiveState=active\nSubState=running\nUnitFileState=enabled\n\
            ActiveEnterTimestamp=Thu 2026-12-31 10:43:01 +05\n--\nId=web.service\n\
            LoadState=loaded\nActiveState=failed\nMemoryCurrent=18446744073709551615\n--\n\
            Id=no.service\nLoadState=not-found\n@errors\none\ntwo\n";
        let services = services(said).unwrap();
        let names: Vec<_> = services.all.iter().map(|one| &*one.name).collect();
        assert_eq!(names, ["web", "cron", "zed"]);
        assert_eq!(services.all[0].memory, None);
        let cron = &services.all[1];
        assert_eq!((cron.memory, cron.restarts), (Some(454_656), 2));
        assert_eq!(
            (&*cron.about, cron.starts_itself),
            ("Jobs = work", Some(true))
        );
        assert_eq!(services.errors, ["two", "one"]);
        assert_eq!(super::services("@services\n@errors\n"), None);
    }

    #[test]
    fn containers_and_what_they_take() {
        let said = "@tool\ndocker\n@all\na1\t|old\t|web:1\t|Exited (0) 2 days ago\t|\n\
            b2\t|shop\t|web:2\t|Up 3 days\t|0.0.0.0:80->80/tcp\n\
            @use\nb2\t|0.15%\t|12MiB / 2GiB\t|1kB / 2kB\na1\t|0.00%\t|0B / 0B\t|0B / 0B\n";
        let Some(Containers::All(tool, all)) = containers(said) else {
            panic!("none")
        };
        assert_eq!((&*tool, all.len()), ("docker", 2));
        assert_eq!(
            (&*all[0].name, all[0].cpu.as_deref()),
            ("shop", Some("0.15%"))
        );
        assert_eq!((&*all[1].name, all[1].cpu.as_deref()), ("old", None));
        assert_eq!(containers("@none\nyes\n"), Some(Containers::None));
        let refused = Containers::Refused("docker".to_owned(), "permission denied".to_owned());
        assert_eq!(
            containers("@tool\ndocker\n@problem\npermission denied\n@use\n"),
            Some(refused)
        );
        assert_eq!(containers(""), None);
    }

    #[test]
    fn who_listens_and_who_is_there() {
        let said = "@listening\n\
            tcp LISTEN 0 4096 127.0.0.53%lo:53 0.0.0.0:*\n\
            tcp LISTEN 0 511 *:80 *:* users:((\"nginx\",pid=7,fd=6),(\"nginx\",pid=8,fd=6))\n\
            tcp LISTEN 0 128 [::]:22 [::]:*\nrubbish\n\
            @connections\npeer 3 10.0.0.5\npeer 1 [::ffff:10.0.0.6]\nstate 4 ESTAB\nstate 3 LISTEN\n\
            @addresses\neth0 10.0.0.2/24\neth0 fe80::1/64\n@cards\neth0 up 1000\nlo unknown\n";
        let sockets = sockets(said).unwrap();
        let ports: Vec<_> = sockets.listening.iter().map(|one| one.port).collect();
        assert_eq!(ports, [22, 80, 53]);
        assert_eq!(sockets.listening[1].program.as_deref(), Some("nginx"));
        assert!(sockets.listening[2].is_inside() && !sockets.listening[0].is_inside());
        assert_eq!(sockets.states, [("ESTAB".to_owned(), 4)]);
        assert_eq!(sockets.peers[1], ("10.0.0.6".to_owned(), 1));
        assert_eq!(sockets.cards[0].addresses.len(), 2);
        assert_eq!(
            (sockets.cards[0].speed, sockets.cards[1].speed),
            (Some(1000), None)
        );
        assert_eq!(super::sockets("@listening\n@cards\n"), None);
    }

    #[test]
    fn what_it_is_made_of() {
        let said = "@name\nweb-1\n@system\n\"Ubuntu 24.04\"\n@zone\nTimezone=UTC\n@virtual\nkvm\n\
            @vendor\nDell\n@model\nR740\n@cpu\nCPU(s): 4\nModel name: Intel(R) Xeon(R) CPU E5\n\
            @gpus\nRTX 4000, 12, 100, 8000, 45\nbroken\n\
            @drives\nNAME=\"sda\" MODEL=\"Disk One\" SIZE=\"1000\" ROTA=\"1\"\n\
            NAME=\"loop0\" MODEL=\"\" SIZE=\"5\" ROTA=\"0\"\n@last\nme pts/0\n@packages\n0\n";
        let machine = machine(said).unwrap();
        let system = [
            ("Name", "web-1".to_owned()),
            ("System", "Ubuntu 24.04".to_owned()),
            ("Time zone", "UTC".to_owned()),
        ];
        assert_eq!(machine.system, system);
        assert_eq!(machine.hardware[0], ("Machine", "Dell R740".to_owned()));
        assert_eq!(
            machine.hardware[2],
            ("Processor", "Intel Xeon E5".to_owned())
        );
        assert_eq!(machine.gpus[0].memory, Some([100., 8000.]));
        assert_eq!((machine.gpus.len(), machine.drives.len()), (1, 1));
        assert_eq!(
            (&*machine.drives[0].model, machine.drives[0].is_turning),
            ("Disk One", true)
        );
        assert_eq!(super::machine("@name\n"), None);
    }

    #[test]
    fn why_a_program_goes_on() {
        assert_eq!(
            why("sh: 4: kill: Operation not permitted\n"),
            "Operation not permitted"
        );
        assert!(ending(7, 99, Force::Kill).contains("kill -s KILL 7 "));
    }
}
