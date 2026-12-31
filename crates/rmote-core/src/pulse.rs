//! How a server works, moment by moment. One script stays there as long as somebody looks, and says
//! what it sees whenever it is asked. It only reads. The kernel counts, and the speeds come from two
//! answers, by the clock that runs there since the start: no other one is as even.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Weak,
    time::Duration,
};

use russh::ChannelMsg;
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

use crate::{
    errand::Errand,
    health::{self, Room, parts},
    session::Server,
};

const SCRIPT: &str = include_str!("pulse.sh");
/// Plain enough for every shell that somebody may have there.
const COMMAND: &str = "exec sh";
/// A slow server is not asked again and again.
const PATIENCE: Duration = Duration::from_secs(10);
/// Thousands of programs fit in.
const SAID: usize = 8 * 1024 * 1024;
/// So often in a row it may fail to answer.
const TRIES: usize = 3;
/// Two answers that are closer say nothing about speed.
const SHORTEST: f64 = 0.2;
const END: &[u8] = b"\n@end\n";

/// What is wanted besides the figures that cost nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Looks {
    /// Disks, and who is signed in.
    pub rooms: bool,
    /// Every program, and how warm it is.
    pub programs: bool,
}

/// Why there are no figures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quiet {
    /// It is no Linux, or runs nothing for this user.
    Unknown,
    /// It did not answer, though it knows how.
    Silent,
    /// It has as many sessions as it allows, and may have room later.
    Full,
    /// There is no connection.
    Lost,
}

/// What the processor does, in percent of all its time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Share {
    pub user: f32,
    pub system: f32,
    /// Nothing to do but to wait for a disk.
    pub waiting: f32,
    /// Another machine on the same hardware had it.
    pub stolen: f32,
}

impl Share {
    pub fn busy(self) -> f32 {
        (self.user + self.system + self.stolen).min(100.)
    }
}

/// In bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub total: u64,
    pub free: u64,
    /// What programs could get now.
    pub available: u64,
    pub programs: u64,
    pub cache: u64,
    pub buffers: u64,
    pub kernel: u64,
    pub shared: u64,
    /// Not on a disk yet.
    pub dirty: u64,
    pub swap: Option<Room>,
}

impl Memory {
    pub fn room(&self) -> Room {
        Room {
            used: self.total.saturating_sub(self.available),
            total: self.total,
        }
    }
}

/// Bytes and packets in a second, where two answers tell them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wire {
    pub name: String,
    pub down: Option<f64>,
    pub up: Option<f64>,
    pub packets_in: Option<f64>,
    pub packets_out: Option<f64>,
    /// Since the server has started.
    pub received: u64,
    pub sent: u64,
    pub errors: u64,
    pub dropped: u64,
    /// There is hardware behind it, and not only other interfaces.
    pub is_card: bool,
}

impl Wire {
    /// It leads to other computers, and not to a container or to itself.
    fn leads_out(&self) -> bool {
        const INSIDE: [&str; 9] = [
            "lo", "veth", "docker", "br-", "virbr", "cni", "flannel", "cali", "vnet",
        ];
        !INSIDE.iter().any(|name| self.name.starts_with(name))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drive {
    pub name: String,
    /// Bytes in a second.
    pub read: Option<f64>,
    pub written: Option<f64>,
    /// How many in a second.
    pub reads: Option<f64>,
    pub writes: Option<f64>,
    /// How much of the time it had something to do.
    pub busy: Option<f32>,
    /// Milliseconds until one was done.
    pub wait: Option<f32>,
}

impl Drive {
    /// It stands on others, which are counted as well.
    pub fn is_built_on_others(&self) -> bool {
        self.name.starts_with("dm-") || self.name.starts_with("md")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub place: String,
    pub room: Room,
    /// How many files, and how many there may be.
    pub files: Option<Room>,
    /// `ext4`
    pub kind: Option<String>,
    pub device: Option<String>,
    pub is_read_only: bool,
}

/// Somebody who is signed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub terminal: String,
    pub since: String,
    /// `None` when at the server itself.
    pub from: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rooms {
    pub places: Vec<Place>,
    pub people: Vec<Person>,
    pub me: Option<String>,
    pub is_root: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
    /// With everything it was started with.
    pub command: String,
    pub user: String,
    /// `R`, `S`, `D`, `Z`, `T`, `I`
    pub state: char,
    pub nice: i32,
    pub threads: u32,
    /// Of one core, in percent.
    pub cpu: Option<f32>,
    pub memory: u64,
    /// What it has worked altogether.
    pub worked: Duration,
    pub age: Duration,
    /// When, by the clock of the kernel. With the number it is one program and no other.
    pub started: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Programs {
    pub all: Vec<Program>,
    /// Megahertz of every core.
    pub speeds: Vec<f32>,
    /// What is measured, and how many degrees.
    pub heat: Vec<(String, f32)>,
}

/// Everything about one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moment {
    pub up: Duration,
    pub cpu: Option<Share>,
    pub cores: Vec<Option<Share>>,
    pub load: Option<[f32; 3]>,
    /// Those that want to work now, and those that wait for a disk.
    pub running: Option<u64>,
    pub blocked: Option<u64>,
    pub count: Option<u32>,
    /// In a second.
    pub switches: Option<f64>,
    pub interrupts: Option<f64>,
    pub starts: Option<f64>,
    /// How much of the last 10 seconds something waited for the processor, memory, and disks.
    pub pressure: [Option<f32>; 3],
    pub memory: Option<Memory>,
    /// Bytes in a second.
    pub swapped_in: Option<f64>,
    pub swapped_out: Option<f64>,
    /// How often in a second a program had to wait for its memory to be read.
    pub faults: Option<f64>,
    /// How many programs the kernel has ended for want of memory.
    pub killed: Option<u64>,
    pub wires: Vec<Wire>,
    pub connections: Option<u64>,
    /// Of what was sent, in percent.
    pub sent_again: Option<f32>,
    pub drives: Vec<Drive>,
    pub open_files: Option<Room>,
    pub rooms: Option<Rooms>,
    pub programs: Option<Programs>,
}

impl Moment {
    /// What came from other computers and went to them, in a second.
    pub fn traffic(&self) -> Option<[f64; 2]> {
        sum(self.ways_out().map(|wire| Some([wire.down?, wire.up?])))
    }

    /// Those that lead to other computers. What stands on a card, such as a bond, a bridge or a
    /// tunnel, would count every byte once more.
    pub fn ways_out(&self) -> impl Iterator<Item = &Wire> {
        let knows_cards = self.wires.iter().any(|wire| wire.is_card);
        self.wires.iter().filter(move |wire| {
            if knows_cards {
                wire.is_card
            } else {
                wire.leads_out()
            }
        })
    }

    /// Read and written in a second.
    pub fn disk_traffic(&self) -> Option<[f64; 2]> {
        let drives = self.drives.iter();
        let drives = drives.filter(|drive| !drive.is_built_on_others());
        sum(drives.map(|drive| Some([drive.read?, drive.written?])))
    }

    fn between(before: Option<&Reading>, now: &Reading) -> Self {
        let before = before.filter(|before| now.up - before.up >= SHORTEST);
        let passed = before.map_or(0., |before| now.up - before.up);
        let ago = |name: &str| before.and_then(|before| before.counts.get(name).copied());
        let count = |name: &str| now.counts.get(name).copied();
        let more = |name: &str| count(name)?.checked_sub(ago(name)?);
        let speed = |name: &str| more(name).map(|more| real(more) / passed);
        let cpus = |now: &Vec<[u64; 8]>, before: Option<&Vec<[u64; 8]>>| {
            let shares = now.iter().enumerate().map(|(ix, now)| {
                let before = before?.get(ix)?;
                share(*before, *now)
            });
            shares.collect::<Vec<_>>()
        };
        let cores = cpus(&now.cores, before.map(|before| &before.cores));
        let cpu = cpus(&now.cpu, before.map(|before| &before.cpu));
        let wires = now.wires.iter().map(|(name, wire)| {
            let ago = before.and_then(|before| before.wires.get(name));
            let speed = |ix: usize| {
                let more = wire[ix].checked_sub(ago?[ix])?;
                Some(real(more) / passed)
            };
            Wire {
                name: name.clone(),
                down: speed(0),
                up: speed(8),
                packets_in: speed(1),
                packets_out: speed(9),
                received: wire[0],
                sent: wire[8],
                errors: wire[2].saturating_add(wire[10]),
                dropped: wire[3].saturating_add(wire[11]),
                is_card: now.cards.contains(name),
            }
        });
        let drives = now.drives.iter().map(|(name, drive)| {
            let ago = before.and_then(|before| before.drives.get(name));
            let more = |ix: usize| drive[ix].checked_sub(ago?[ix]);
            let speed = |ix: usize| Some(real(more(ix)?) / passed);
            let done = more(0).zip(more(4)).map(|(read, written)| read + written);
            let waited = more(3).zip(more(7)).map(|(read, written)| read + written);
            Drive {
                name: name.clone(),
                // The kernel counts in these, whatever the drive has.
                read: speed(2).map(|sectors| sectors * 512.),
                written: speed(6).map(|sectors| sectors * 512.),
                reads: speed(0),
                writes: speed(4),
                busy: speed(9).map(|busy| short(busy / 10.).min(100.)),
                wait: done
                    .zip(waited)
                    .map(|(done, waited)| short(real(waited) / real(done.max(1)))),
            }
        });
        let programs = now.programs.as_ref().map(|programs| {
            let mut programs = programs.clone();
            for program in &mut programs.all {
                let ago = before.and_then(|before| before.works.get(&program.pid));
                program.cpu = ago
                    .filter(|(started, _)| *started == program.started)
                    .and_then(|(_, worked)| program.worked.checked_sub(*worked))
                    .map(|worked| short(worked.as_secs_f64() / passed * 100.));
            }
            programs
        });
        let sent = more("OutSegs").filter(|sent| *sent > 0);
        Self {
            up: Duration::try_from_secs_f64(now.up).unwrap_or_default(),
            cpu: cpu.first().copied().flatten(),
            cores,
            load: now.load,
            running: count("procs_running"),
            blocked: count("procs_blocked"),
            count: now.count,
            switches: speed("ctxt"),
            interrupts: speed("intr"),
            starts: speed("processes"),
            pressure: now.pressure,
            memory: now.memory,
            swapped_in: speed("pswpin").map(|pages| pages * real(now.page)),
            swapped_out: speed("pswpout").map(|pages| pages * real(now.page)),
            faults: speed("pgmajfault"),
            killed: count("oom_kill"),
            wires: wires.collect(),
            connections: count("CurrEstab"),
            sent_again: more("RetransSegs")
                .zip(sent)
                .map(|(again, sent)| short(real(again) * 100. / real(sent)).min(100.)),
            drives: drives.collect(),
            open_files: now.open_files,
            rooms: now.rooms.clone(),
            programs,
        }
    }
}

fn sum(parts: impl Iterator<Item = Option<[f64; 2]>>) -> Option<[f64; 2]> {
    let known = parts.flatten();
    known.reduce(|all, one| [all[0] + one[0], all[1] + one[1]])
}

#[allow(clippy::cast_precision_loss, reason = "it is only shown")]
fn real(count: u64) -> f64 {
    count as f64
}

#[allow(clippy::cast_possible_truncation, reason = "it is only shown")]
fn short(number: f64) -> f32 {
    number as f32
}

fn share(before: [u64; 8], now: [u64; 8]) -> Option<Share> {
    // The time a core waits for a disk may even go back a little.
    let part = |ix: usize| now[ix].saturating_sub(before[ix]);
    let all: u64 = (0..8).map(part).sum();
    let percent = |part: u64| short(real(part) * 100. / real(all));
    (all > 0).then(|| Share {
        user: percent(part(0) + part(1)),
        system: percent(part(2) + part(5) + part(6)),
        waiting: percent(part(4)),
        stolen: percent(part(7)),
    })
}

/// What stands there, before anything is compared.
#[derive(Clone, Debug, Default)]
struct Reading {
    up: f64,
    /// Bytes in a page of memory.
    page: u64,
    cpu: Vec<[u64; 8]>,
    cores: Vec<[u64; 8]>,
    counts: HashMap<String, u64>,
    load: Option<[f32; 3]>,
    count: Option<u32>,
    memory: Option<Memory>,
    pressure: [Option<f32>; 3],
    wires: BTreeMap<String, [u64; 16]>,
    cards: HashSet<String>,
    drives: BTreeMap<String, [u64; 11]>,
    open_files: Option<Room>,
    rooms: Option<Rooms>,
    programs: Option<Programs>,
    /// When each has started, and what it has worked.
    works: HashMap<u32, (u64, Duration)>,
}

fn numbers<const N: usize>(words: &str) -> Option<[u64; N]> {
    let mut found = [0; N];
    let mut words = words.split_whitespace();
    for place in &mut found {
        *place = words.next()?.parse().ok()?;
    }
    Some(found)
}

fn number_after(line: &str, sign: &str) -> Option<f32> {
    let rest = line.split_once(sign)?.1;
    rest.split_whitespace().next()?.parse().ok()
}

/// `None` when it is no Linux.
fn read(said: &str) -> Option<Reading> {
    let parts = parts(said);
    let lines = |name: &str| parts.get(name).map_or(&[][..], Vec::as_slice);
    let first = |name: &str| lines(name).first().copied();
    let up = first("up")?.split(' ').next()?.parse().ok()?;
    let mut reading = Reading {
        up,
        page: unit(lines("units"), 1, 4096),
        ..Reading::default()
    };
    for line in lines("stat") {
        let Some((name, rest)) = line.split_once(' ') else {
            continue;
        };
        if name == "cpu" {
            reading.cpu.extend(numbers(rest));
        } else if name.starts_with("cpu") {
            reading.cores.extend(numbers(rest));
        } else if let Some([count]) = numbers(rest) {
            reading.counts.insert(name.to_owned(), count);
        }
    }
    if reading.cpu.is_empty() {
        return None;
    }
    for line in lines("swapping") {
        if let Some((name, count)) = line.split_once(' ')
            && let Ok(count) = count.parse()
        {
            reading.counts.insert(name.to_owned(), count);
        }
    }
    if let [names, counts, ..] = lines("tcp") {
        let both = names.split_whitespace().zip(counts.split_whitespace());
        for (name, count) in both {
            if let Ok(count) = count.parse() {
                reading.counts.insert(name.to_owned(), count);
            }
        }
    }
    if let Some(line) = first("load") {
        let mut words = line.split_whitespace();
        let mut next = || words.next()?.parse().ok();
        reading.load = (|| Some([next()?, next()?, next()?]))();
        reading.count = line
            .split(['/', ' '])
            .nth(4)
            .and_then(|count| count.parse().ok());
    }
    reading.memory = memory(lines("memory"));
    for (ix, name) in ["cpu:", "memory:", "io:"].iter().enumerate() {
        let line = lines("pressure").iter().find(|line| line.contains(name));
        reading.pressure[ix] = line.and_then(|line| number_after(line, "avg10="));
    }
    for line in lines("net") {
        // No space has to stand after the colon.
        if let Some((name, rest)) = line.split_once(':')
            && let Some(counts) = numbers(rest)
        {
            reading.wires.insert(name.trim().to_owned(), counts);
        }
    }
    let cards = lines("cards").iter();
    reading.cards = cards.map(|name| (*name).to_owned()).collect();
    let mut drives = Vec::new();
    for line in lines("drives") {
        let mut words = line.split_whitespace();
        let (Some(name), rest) = (words.nth(2), words.collect::<Vec<_>>()) else {
            continue;
        };
        if let Some(counts) = numbers(&rest.join(" ")) {
            drives.push((name, counts));
        }
    }
    for (name, counts) in &drives {
        let is_part = drives.iter().any(|(whole, _)| is_part_of(name, whole));
        // Some stand there and have never done anything.
        if !is_part && counts.iter().any(|count| *count > 0) {
            reading.drives.insert((*name).to_owned(), *counts);
        }
    }
    reading.open_files = first("files").and_then(|line| {
        let [open, unused, most] = numbers(line)?;
        let used = open.saturating_sub(unused);
        // Without a limit there is an endless number.
        (most < u64::from(u32::MAX)).then_some(Room { used, total: most })
    });
    reading.rooms = first("rooms").map(|_| Rooms {
        places: places(lines("disks"), lines("nodes"), lines("mounts")),
        people: lines("who")
            .iter()
            .filter_map(|line| person(line))
            .collect(),
        me: first("me").map(str::to_owned),
        is_root: first("root").is_some(),
    });
    if first("programs").is_some() {
        let all = programs(&lines, up);
        reading.works = all
            .iter()
            .map(|one| (one.pid, (one.started, one.worked)))
            .collect();
        reading.programs = Some(Programs {
            all,
            speeds: lines("speed")
                .iter()
                .filter_map(|line| speed(line))
                .collect(),
            heat: heat(lines("heat")),
        });
    }
    Some(reading)
}

/// `sda1` of `sda`, `nvme0n1p1` of `nvme0n1`.
fn is_part_of(name: &str, whole: &str) -> bool {
    let Some(rest) = name.strip_prefix(whole) else {
        return false;
    };
    let ends_with_number = whole.ends_with(|sign: char| sign.is_ascii_digit());
    let rest = if ends_with_number {
        rest.strip_prefix('p').unwrap_or_default()
    } else {
        rest
    };
    !rest.is_empty() && rest.bytes().all(|sign| sign.is_ascii_digit())
}

fn memory(lines: &[&str]) -> Option<Memory> {
    let known: HashMap<_, _> = lines
        .iter()
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let kilobytes: u64 = rest.split_whitespace().next()?.parse().ok()?;
            Some((name, kilobytes.saturating_mul(1024)))
        })
        .collect();
    let of = |name: &str| known.get(name).copied().unwrap_or_default();
    let total = known.get("MemTotal").copied().filter(|all| *all > 0)?;
    let (free, buffers, shared) = (of("MemFree"), of("Buffers"), of("Shmem"));
    // What programs share stands among the files, but cannot be given back.
    let cache = (of("Cached") + of("SReclaimable")).saturating_sub(shared);
    let kernel = of("SUnreclaim") + of("KernelStack") + of("PageTables");
    let rest = free + buffers + cache + kernel;
    let swap = known.get("SwapTotal").copied().filter(|all| *all > 0);
    Some(Memory {
        total,
        free,
        available: known
            .get("MemAvailable")
            .copied()
            .unwrap_or(free + buffers + cache),
        programs: total.saturating_sub(rest),
        cache,
        buffers,
        kernel,
        shared,
        dirty: of("Dirty"),
        swap: swap.map(|total| Room {
            used: total.saturating_sub(of("SwapFree")),
            total,
        }),
    })
}

fn places(disks: &[&str], nodes: &[&str], mounts: &[&str]) -> Vec<Place> {
    let nodes = health::disks(nodes);
    let mounts: HashMap<_, _> = mounts
        .iter()
        .filter_map(|line| {
            let words: Vec<_> = line.split(' ').collect();
            let [device, place, kind, options] = words[..] else {
                return None;
            };
            Some((place.replace("\\040", " "), (device, kind, options)))
        })
        .collect();
    let disks = health::disks(disks).into_iter();
    disks
        .map(|disk| {
            let mount = mounts.get(&disk.place);
            let files = nodes.iter().find(|one| one.place == disk.place);
            Place {
                // They were taken for kilobytes.
                files: files.map(|files| Room {
                    used: files.room.used / 1024,
                    total: files.room.total / 1024,
                }),
                kind: mount.map(|mount| mount.1.to_owned()),
                device: mount.map(|mount| mount.0.to_owned()),
                is_read_only: mount.is_some_and(|mount| mount.2.split(',').any(|it| it == "ro")),
                place: disk.place,
                room: disk.room,
            }
        })
        .collect()
}

/// Of `who -u`: `me pts/0 2026-12-31 10:43 00:12 4711 (10.0.0.5)`, or `Dec 31 10:43` instead, and of
/// the one in BusyBox:
/// `me pts/0 00:12 Dec 31 10:43:12 10.0.0.5`
fn person(line: &str) -> Option<Person> {
    let words: Vec<_> = line.split_whitespace().collect();
    let is_month = |word: &str| {
        word.len() == 3 && word.starts_with(|letter: char| letter.is_ascii_uppercase())
    };
    if let [name, terminal, _, month, day, time, from @ ..] = &words[..]
        && is_month(month)
    {
        let time = time.get(..5).unwrap_or(time);
        return Some(Person {
            name: (*name).to_owned(),
            terminal: (*terminal).to_owned(),
            since: format!("{month} {day} {time}"),
            from: from.first().map(|from| (*from).to_owned()),
        });
    }
    if words.get(..2) == Some(&["USER", "TTY"]) {
        return None;
    }
    let from = line.rsplit_once('(').map(|(_, from)| from);
    let from = from.and_then(|from| from.strip_suffix(')'));
    let mut words = line.split_whitespace();
    let (name, terminal) = (words.next()?, words.next()?);
    let words: Vec<_> = words.collect();
    let of_date = if words.first().is_some_and(|word| is_month(word)) {
        3
    } else {
        2
    };
    let since: Vec<_> = words.into_iter().take(of_date).collect();
    Some(Person {
        name: name.to_owned(),
        terminal: terminal.to_owned(),
        since: since.join(" "),
        from: from
            .filter(|from| !from.is_empty() && !from.starts_with(':'))
            .map(str::to_owned),
    })
}

/// How the server counts. Without an answer it does as most do.
fn unit(lines: &[&str], ix: usize, usual: u64) -> u64 {
    let unit = lines.get(ix).and_then(|line| line.parse().ok());
    unit.filter(|unit| *unit > 0).unwrap_or(usual)
}

fn programs<'a>(lines: &impl Fn(&str) -> &'a [&'a str], up: f64) -> Vec<Program> {
    let units = lines("units");
    let (ticks, page) = (unit(units, 0, 100), unit(units, 1, 4096));
    let time = |count: u64| {
        let time = Duration::try_from_secs_f64(real(count) / real(ticks));
        time.unwrap_or_default()
    };
    let own: Option<u32> = lines("self").first().and_then(|line| line.parse().ok());
    let commands: HashMap<u32, (&str, &str)> = lines("commands")
        .iter()
        .filter_map(|line| {
            let (pid, rest) = line.split_once(char::is_whitespace)?;
            let (user, command) = rest.trim_start().split_once(char::is_whitespace)?;
            Some((pid.parse().ok()?, (user, command.trim())))
        })
        .collect();
    let up = Duration::try_from_secs_f64(up).unwrap_or_default();
    let states = lines("states").iter();
    states
        .filter_map(|line| {
            let (pid, rest) = line.split_once(" (")?;
            // The name may have brackets of its own.
            let (name, rest) = rest.rsplit_once(") ")?;
            let fields: Vec<_> = rest.split(' ').collect();
            let pid: u32 = pid.parse().ok()?;
            let field = |ix: usize| fields.get(ix).and_then(|field| field.parse::<u64>().ok());
            let parent = u32::try_from(field(1)?).ok()?;
            let is_own = own.is_some_and(|own| own == pid || own == parent);
            let started = field(19)?;
            let worked = time(field(11)?.saturating_add(field(12)?));
            let nice = fields.get(16)?.parse().unwrap_or_default();
            let (user, command) = commands.get(&pid).copied().unwrap_or_default();
            (!is_own).then(|| Program {
                pid,
                parent,
                name: name.to_owned(),
                command: if command.is_empty() { name } else { command }.to_owned(),
                user: user.to_owned(),
                state: fields[0].chars().next().unwrap_or('?'),
                nice,
                threads: field(17).and_then(|it| u32::try_from(it).ok()).unwrap_or(1),
                cpu: None,
                memory: field(21).unwrap_or_default().saturating_mul(page),
                worked,
                age: up.saturating_sub(time(started)),
                started,
            })
        })
        .collect()
}

/// In kilohertz, or what an older kernel says.
fn speed(line: &str) -> Option<f32> {
    match line.strip_prefix("MHz ") {
        Some(speed) => speed.trim().parse().ok(),
        None => line.parse::<f32>().ok().map(|speed| speed / 1000.),
    }
}

fn heat(lines: &[&str]) -> Vec<(String, f32)> {
    let mut heat: Vec<(String, f32)> = Vec::new();
    for line in lines {
        let Some((degrees, name)) = line.split_once(' ') else {
            continue;
        };
        let degrees = degrees.parse::<f32>().map(|degrees| degrees / 1000.);
        // A sensor that is not there says nonsense, and some are told twice.
        if let Ok(degrees) = degrees
            && (1. ..150.).contains(&degrees)
            && !heat.iter().any(|(known, _)| known == name.trim())
        {
            heat.push((name.trim().to_owned(), degrees));
        }
    }
    heat
}

type Answer = oneshot::Sender<Result<Moment, Quiet>>;

/// Somebody there who tells how the server works. He goes when this is dropped.
pub struct Pulse {
    asks: mpsc::UnboundedSender<(Looks, Answer)>,
}

impl Pulse {
    pub(crate) fn begin(server: Weak<Server>) -> Self {
        let (asks, asked) = mpsc::unbounded_channel();
        tokio::spawn(serve(server, asked));
        Self { asks }
    }

    /// The first one knows no speeds.
    pub fn look(&self, looks: Looks) -> impl Future<Output = Result<Moment, Quiet>> + Send + use<> {
        let (answer, answered) = oneshot::channel();
        let _ = self.asks.send((looks, answer));
        async move { answered.await.unwrap_or(Err(Quiet::Lost)) }
    }
}

async fn serve(server: Weak<Server>, mut asks: mpsc::UnboundedReceiver<(Looks, Answer)>) {
    let mut there: Option<There> = None;
    let (mut before, mut older): (Option<Reading>, Option<Reading>) = (None, None);
    let (mut failed, mut knows) = (0, false);
    while let Some((looks, mut answer)) = asks.recv().await {
        let asking = async {
            if there.is_none() {
                there = There::open(&server).await?;
            }
            match &mut there {
                Some(there) => there.ask(looks).await.map(Some),
                None => Ok(None),
            }
        };
        let said = tokio::select! {
            said = timeout(PATIENCE, asking) => said.unwrap_or(Err(Quiet::Silent)),
            // Nobody waits for it any more. What it still says would be taken for the next answer.
            () = answer.closed() => {
                there = None;
                continue;
            }
        };
        let told = match said {
            Ok(Some(said)) => match read(&health::text(&said)) {
                Some(now) => {
                    (failed, knows) = (0, true);
                    // Two that are too close say nothing. The one before them does.
                    let is_close = |before: &Reading| now.up - before.up < SHORTEST;
                    if !before.as_ref().is_some_and(is_close) {
                        older = before.take();
                    }
                    let moment = Moment::between(older.as_ref(), &now);
                    before = Some(now);
                    Ok(moment)
                }
                None if knows => Err(Quiet::Silent),
                None => Err(Quiet::Unknown),
            },
            Ok(None) => Err(Quiet::Unknown),
            Err(why) => Err(why),
        };
        if told.is_err() {
            there = None;
            failed += 1;
        }
        let is_over = failed == TRIES || told.as_ref().is_err_and(|why| *why != Quiet::Silent);
        let _ = answer.send(told);
        if is_over {
            return;
        }
    }
}

struct There {
    errand: Errand,
}

impl There {
    /// `None` when it runs no scripts.
    async fn open(server: &Weak<Server>) -> Result<Option<Self>, Quiet> {
        let server = server.upgrade().ok_or(Quiet::Lost)?;
        let errand = Errand::begin(server, COMMAND).await;
        let mut there = Self {
            errand: errand.map_err(|why| match why {
                russh::Error::ChannelOpenFailure(_) => Quiet::Full,
                _ => Quiet::Lost,
            })?,
        };
        let sent = there.errand.tell(SCRIPT).await;
        sent.map_err(|_| Quiet::Lost)?;
        // A shell reads ahead. What comes before it is ready would be lost.
        let ready = there.hear().await?;
        Ok(ready.is_some().then_some(there))
    }

    /// Until the end of the answer. `None` when it is over instead.
    async fn hear(&mut self) -> Result<Option<Vec<u8>>, Quiet> {
        let mut said = Vec::new();
        loop {
            match self.errand.hear().await {
                Some(ChannelMsg::Data { data }) => {
                    said.extend_from_slice(&data);
                    if said.ends_with(END) {
                        return Ok(Some(said));
                    }
                    if said.len() > SAID {
                        return Err(Quiet::Silent);
                    }
                }
                Some(ChannelMsg::Failure | ChannelMsg::Close) => return Ok(None),
                Some(_) => {}
                None => return Err(Quiet::Lost),
            }
        }
    }

    async fn ask(&mut self, looks: Looks) -> Result<Vec<u8>, Quiet> {
        let mut line = "f".to_owned();
        if looks.rooms {
            line.push('r');
        }
        if looks.programs {
            line.push('p');
        }
        line.push('\n');
        let sent = self.errand.tell(&line).await;
        sent.map_err(|_| Quiet::Lost)?;
        self.hear().await?.ok_or(Quiet::Silent)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    const FIRST: &str = "\
@up\n100.00 700.00\n\
@stat\ncpu  1000 0 500 8000 100 0 0 0 0 0\ncpu0 500 0 250 4000 50 0 0 0 0 0\n\
cpu1 500 0 250 4000 50 0 0 0 0 0\nintr 5000 1 2 3\nctxt 10000\nbtime 1\nprocesses 70\n\
procs_running 2\nprocs_blocked 1\n\
@load\n0.50 0.25 0.10 2/345 999\n\
@memory\nMemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\nBuffers: 50 kB\n\
Cached: 300 kB\nShmem: 40 kB\nSReclaimable: 20 kB\nSUnreclaim: 30 kB\nDirty: 7 kB\n\
SwapTotal: 200 kB\nSwapFree: 150 kB\n\
@swapping\npswpin 10\npswpout 20\npgmajfault 5\noom_kill 1\n\
@net\nInter-| Receive\n face |bytes\n lo: 9 1 0 0 0 0 0 0 9 1 0 0 0 0 0 0\n\
eth0:1000 10 1 2 0 0 0 0 5000 20 3 4 0 0 0 0\n\
@tcp\nTcp: CurrEstab OutSegs RetransSegs\nTcp: 7 1000 10\n\
@drives\n8 0 sda 100 0 2000 50 200 0 4000 150 0 1000 200\n8 1 sda1 1 0 1 1 1 0 1 1 0 1 1\n\
259 0 nvme0n1 1 0 0 0 0 0 0 0 0 0 0\n259 1 nvme0n1p1 1 0 0 0 0 0 0 0 0 0 0\n\
@pressure\n/proc/pressure/cpu:some avg10=1.50 avg60=0 avg300=0 total=1\n\
@files\n1056 0 5000\n";

    const SECOND: &str = "\
@up\n102.00 703.00\n\
@stat\ncpu  1100 0 550 8200 150 0 0 0 0 0\ncpu0 600 0 300 4040 60 0 0 0 0 0\n\
cpu1 500 0 250 4160 90 0 0 0 0 0\nintr 5200 1 2 3\nctxt 12000\nprocesses 80\n\
@swapping\npswpin 12\npswpout 20\n\
@net\nlo: 99 1 0 0 0 0 0 0 99 1 0 0 0 0 0 0\n\
eth0: 3000 30 1 2 0 0 0 0 6000 24 3 4 0 0 0 0\n\
@tcp\nTcp: CurrEstab OutSegs RetransSegs\nTcp: 7 1200 14\n\
@drives\n8 0 sda 110 0 2040 60 230 0 4400 180 0 2000 200\n";

    fn close(one: Option<f64>, other: f64) -> bool {
        one.is_some_and(|one| (one - other).abs() < 0.001)
    }

    fn both(first: &str, second: &str) -> Moment {
        Moment::between(Some(&read(first).unwrap()), &read(second).unwrap())
    }

    #[test]
    fn a_byte_is_counted_once() {
        let net = |count: u64| {
            let mut said = format!("@up\n{count}.0 1\n@stat\ncpu 1 0 0 {count} 0 0 0 0\n@net\n");
            for name in ["bond0", "eth0", "eth1", "br0", "eth0.100", "wg0"] {
                said += &format!("{name}: {0} 1 0 0 0 0 0 0 {0} 1 0 0 0 0 0 0\n", count * 100);
            }
            said
        };
        let cards = "@cards\neth0\neth1\n";
        let [first, second] = [10, 11].map(|count| net(count) + cards);
        assert_eq!(both(&first, &second).traffic(), Some([200., 200.]));
        // A container knows no cards. Then the names have to do.
        let net = |up| {
            format!(
                "@up\n{up}.0 1\n@stat\ncpu 1 0 0 {up} 0 0 0 0\n@net\neth0: {up}0 1 0 0 0 0 0 0 {up}0 1 0 0 0 0 0 0\nlo: {up}0 1 0 0 0 0 0 0 {up}0 1 0 0 0 0 0 0\n"
            )
        };
        assert_eq!(both(&net(10), &net(11)).traffic(), Some([10., 10.]));
    }

    #[test]
    fn the_who_of_a_small_system() {
        let one = person("root   pts/0   00:03   Dec 31 10:43:12  10.0.0.5").unwrap();
        assert_eq!((&*one.name, &*one.since), ("root", "Dec 31 10:43"));
        assert_eq!(one.from.as_deref(), Some("10.0.0.5"));
        assert_eq!(person("root tty1 . Dec 31 10:43:12").unwrap().from, None);
        assert_eq!(person("USER  TTY  IDLE  TIME  HOST"), None);
        // So the usual one says it in the plain language.
        let one = person("me pts/1        Dec 31 12:02   .           353 (10.0.0.5)").unwrap();
        assert_eq!(one.since, "Dec 31 12:02");
        assert_eq!(one.from.as_deref(), Some("10.0.0.5"));
        // The tools there know fewer letters.
        assert!(SCRIPT.contains("df -kP") && SCRIPT.contains("|| who"));
    }

    #[test]
    fn a_name_cannot_play_tricks() {
        let said = format!(
            "{FIRST}@programs\nyes\n@states\n7 (we\u{202e}b\u{1b}) S 1 7 7 0 -1 0 0 0 0 0 1 0 0 0 20 0 3 0 5 0 2 9\n"
        );
        let known = read(&health::text(said.as_bytes()))
            .unwrap()
            .programs
            .unwrap();
        assert_eq!(known.all[0].name, "we\u{fffd}b\u{fffd}");
    }

    #[test]
    fn two_answers_tell_the_speeds() {
        let moment = both(FIRST, SECOND);
        let cpu = moment.cpu.unwrap();
        assert!((cpu.busy() - 37.5).abs() < 0.01, "{cpu:?}");
        assert!((cpu.waiting - 12.5).abs() < 0.01, "{cpu:?}");
        let cores: Vec<_> = moment.cores.iter().map(|core| core.unwrap()).collect();
        assert!((cores[0].busy() - 75.).abs() < 0.01, "{cores:?}");
        assert!(cores[1].busy() < 0.01, "{cores:?}");
        assert!(close(moment.switches, 1000.) && close(moment.interrupts, 100.));
        assert!(close(moment.starts, 5.) && close(moment.swapped_in, 4096.));
        // An ARM server may count in bigger pages.
        let big = |said: &str| format!("{said}@units\n100\n65536\n");
        let of_big = both(&big(FIRST), &big(SECOND));
        assert!(close(of_big.swapped_in, 65536.), "{:?}", of_big.swapped_in);
        // Without what stays inside.
        assert_eq!(moment.traffic(), Some([1000., 500.]));
        assert_eq!(moment.disk_traffic(), Some([10240., 102_400.]));
        let drive = &moment.drives[0];
        assert!((drive.busy.unwrap() - 50.).abs() < 0.01, "{drive:?}");
        assert!((drive.wait.unwrap() - 1.).abs() < 0.01, "{drive:?}");
        assert!((moment.sent_again.unwrap() - 2.).abs() < 0.01);
    }

    #[test]
    fn one_answer_tells_what_is_there() {
        let moment = Moment::between(None, &read(FIRST).unwrap());
        assert_eq!((moment.cpu, moment.traffic()), (None, None));
        assert_eq!(moment.load, Some([0.5, 0.25, 0.1]));
        assert_eq!((moment.count, moment.killed), (Some(345), Some(1)));
        assert_eq!((moment.running, moment.blocked), (Some(2), Some(1)));
        assert_eq!(moment.pressure, [Some(1.5), None, None]);
        assert_eq!(moment.connections, Some(7));
        let names: Vec<_> = moment.drives.iter().map(|drive| &*drive.name).collect();
        assert_eq!(names, ["nvme0n1", "sda"]);
        let memory = moment.memory.unwrap();
        assert_eq!(memory.room().percent(), 60);
        let parts = memory.programs + memory.cache + memory.buffers + memory.kernel + memory.free;
        assert_eq!((parts, memory.cache), (memory.total, 280 * 1024));
        assert_eq!(memory.swap.unwrap().percent(), 25);
    }

    #[test]
    fn a_counter_that_begins_anew_is_no_speed() {
        // It was started again meanwhile.
        let moment = both(SECOND, FIRST);
        assert_eq!((moment.cpu, moment.switches), (None, None));
        assert_eq!(moment.traffic(), None);
        // One card was plugged in again.
        let again = SECOND.replace("eth0: 3000", "eth0: 5");
        assert_eq!(both(FIRST, &again).wires[0].down, None);
        assert_eq!(both(FIRST, FIRST).cpu, None);
    }

    #[test]
    fn it_does_with_what_there_is() {
        for said in [
            "",
            "@up\nx\n",
            "sh: not found",
            "@up\n5.0 1\n@stat\nnothing\n",
        ] {
            assert!(read(said).is_none(), "{said}");
        }
        let little = "@up\n5.0 1\n@stat\ncpu 1 1 1 1 1 1 1 1\n@net\n:::\n@drives\na b\n@load\n1\n";
        let moment = Moment::between(None, &read(little).unwrap());
        assert_eq!((moment.memory, moment.load), (None, None));
        assert!(moment.wires.is_empty() && moment.drives.is_empty());
    }

    #[test]
    fn disks_and_people() {
        let said = format!(
            "{FIRST}@rooms\nyes\n@disks\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
             /dev/sda1 100 60 40 60% /\n/dev/sdb1 100 90 10 90% /my data\ntmpfs 9 1 8 1% /tmp\n\
             @nodes\nFilesystem Inodes\n/dev/sda1 1000 10 990 1% /\n\
             @mounts\n/dev/sda1 / ext4 rw,relatime\n/dev/sdb1 /my\\040data xfs ro,noatime\n\
             @who\nme pts/0 2026-12-31 10:43 . 4711 (10.0.0.5)\n\
             root tty1 2026-12-30 09:00 old 12\n@me\nme\n"
        );
        let rooms = read(&said).unwrap().rooms.unwrap();
        let [root, data] = &rooms.places[..] else {
            panic!("{rooms:?}")
        };
        assert_eq!((&*root.place, root.is_read_only), ("/", false));
        assert_eq!(
            root.files,
            Some(Room {
                used: 10,
                total: 1000
            })
        );
        assert_eq!((&*data.place, data.is_read_only), ("/my data", true));
        assert_eq!((data.kind.as_deref(), data.files), (Some("xfs"), None));
        assert_eq!(rooms.people[0].from.as_deref(), Some("10.0.0.5"));
        assert_eq!(rooms.people[0].since, "2026-12-31 10:43");
        assert_eq!(
            (&*rooms.people[1].name, &rooms.people[1].from),
            ("root", &None)
        );
        assert_eq!((rooms.me.as_deref(), rooms.is_root), (Some("me"), false));
        assert!(read(FIRST).unwrap().rooms.is_none());
    }

    fn with_program(text: &str, work: u64, started: u64) -> String {
        format!(
            "{text}@programs\nyes\n@units\n100\n4096\n@self\n50\n@speed\n2400000\nMHz 3000.5\n\
             @heat\n45000 coretemp Core 0\n0 broken\n@states\n\
             7 (we (b) x) S 1 7 7 0 -1 0 0 0 0 0 {work} 20 0 0 20 -5 3 0 {started} 0 25 9\n\
             50 (sh) S 1 7 7 0 -1 0 0 0 0 0 1 1 0 0 20 0 1 0 1 0 1 9\n\
             51 (ps) R 50 7 7 0 -1 0 0 0 0 0 1 1 0 0 20 0 1 0 1 0 1 9\n\
             60 (short) R\n@commands\n 7 www-data  /usr/bin/web --port 80\n"
        )
    }

    #[test]
    fn programs_and_what_they_take() {
        let first = with_program(FIRST, 100, 5000);
        let second = with_program(SECOND, 200, 5000);
        let programs = both(&first, &second).programs.unwrap();
        let [web] = &programs.all[..] else {
            panic!("{programs:?}")
        };
        assert_eq!(
            (web.pid, &*web.name, &*web.user),
            (7, "we (b) x", "www-data")
        );
        assert_eq!(web.command, "/usr/bin/web --port 80");
        assert_eq!((web.state, web.nice, web.threads), ('S', -5, 3));
        assert_eq!((web.memory, web.age), (25 * 4096, Duration::from_secs(52)));
        assert!((web.cpu.unwrap() - 50.).abs() < 0.01, "{web:?}");
        assert_eq!(programs.speeds, [2400., 3000.5]);
        assert_eq!(programs.heat, [("coretemp Core 0".to_owned(), 45.)]);
        // The number belongs to another one now.
        let other = with_program(SECOND, 200, 10_100);
        assert_eq!(both(&first, &other).programs.unwrap().all[0].cpu, None);
    }
}
